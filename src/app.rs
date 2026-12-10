//! 应用状态与事件循环

use crate::scan::{self, Node, Snapshot};
use crate::trash;
use crate::ui;
use crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct App {
    pub root: PathBuf,
    pub snap: Snapshot,
    pub tab: Tab,
    pub collapsed: HashSet<PathBuf>,
    pub bot_idx: usize,
    pub tree: Vec<TreeItem>,
    pub tree_idx: usize,
    pub status: String,
    pub quit: bool,
    pub show_help: bool,
    pub pending_open: Option<PathBuf>,
    /// 等待用户确认的删除操作
    pub confirm: Option<Confirm>,
    /// 最近一次进回收站的条目，供 u 撤销
    pub last_trash: Option<trash::Meta>,
    /// 回收站条目（Tab::Trash 用）
    pub trash_items: Vec<trash::Meta>,
    pub trash_idx: usize,
    /// 按了一次 X，等第二次确认清空
    pub purge_armed: bool,
    /// 上次看到的磁盘指纹，变了就自动重扫
    pub fp: String,
    /// 自动重扫的间隔节流
    pub last_auto_check: std::time::Instant,
    /// 自动重扫次数（状态栏可提示）
    pub auto_refreshed: u32,
    /// 最近一次自动同步的时刻，用于闪烁指示
    pub last_sync: Option<std::time::Instant>,
    /// 当前预览的是哪个文件（避免每帧重复读盘）
    pub preview_path: Option<PathBuf>,
    /// 预览内容
    pub preview: Option<crate::preview::Preview>,
    /// 预览滚动位置
    pub preview_scroll: usize,
    /// 正在重命名的输入状态
    pub rename: Option<Rename>,
}

/// 重命名输入状态
#[derive(Debug, Clone)]
pub struct Rename {
    /// 要改的文件的完整路径
    pub path: PathBuf,
    /// 原文件名
    pub original: String,
    /// 用户当前输入的新名字
    pub typed: String,
    /// 受保护，不允许改
    pub blocked: Option<String>,
    /// 上一次尝试的错误提示
    pub error: Option<String>,
}

impl Rename {
    /// 完整路径（原目录 + 新名字）
    pub fn target(&self) -> PathBuf {
        match self.path.parent() {
            Some(dir) => dir.join(&self.typed),
            None => PathBuf::from(&self.typed),
        }
    }
}

/// 删除前的确认状态
#[derive(Debug, Clone)]
pub struct Confirm {
    pub path: PathBuf,
    pub label: String,
    pub files: usize,
    pub bytes: u64,
    pub is_dir: bool,
    /// 目录含 5 个以上文件时要打目录名
    pub needs_typing: Option<String>,
    /// 用户已输入的内容
    pub typed: String,
    /// true = 永久删除（不走回收站）
    pub permanent: bool,
    /// 这是受保护的文件
    pub blocked: Option<String>,
}

impl Confirm {
    pub fn prompt(&self) -> String {
        if let Some(reason) = &self.blocked {
            return format!("不能删除 {}：{}  [任意键返回]", self.label, reason);
        }
        let verb = if self.permanent { "永久删除" } else { "移到回收站" };
        let size = crate::ui::fmt_size(self.bytes);
        let what = if self.is_dir {
            format!("{} 整个目录（{} 个文件，{}）", self.label, self.files, size)
        } else {
            format!("{}（{}）", self.label, size)
        };
        match &self.needs_typing {
            Some(name) => format!(
                "{verb} {what}？\n输入目录名确认：{}",
                if self.typed.is_empty() {
                    name.clone()
                } else {
                    format!("{}_", self.typed)
                }
            ),
            None => format!("{verb} {what}？[y/N]"),
        }
    }

    /// 回车/输入后的判定
    pub fn ready(&self) -> bool {
        match &self.needs_typing {
            Some(name) => self.typed == *name,
            None => self.typed.eq_ignore_ascii_case("y"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tab {
    Bots,
    Team,
    Trash,
}

/// 树里的一行
#[derive(Debug, Clone)]
pub struct TreeItem {
    pub depth: usize,
    pub label: String,
    pub kind: ItemKind,
    pub tag: Option<String>,
    pub path: PathBuf,
    pub is_dir: bool,
    pub detail: String,
    pub warn: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ItemKind {
    Section,
    File,
    TeamFile,
}

type Tui = Terminal<CrosstermBackend<io::Stdout>>;

pub fn run(root: PathBuf) -> io::Result<()> {
    let mut app = App::new(root);

    // 终端只建一次。进出编辑器时用 suspend/resume 就地切换，
    // 不要重建 Terminal —— 那样 crossterm 的事件流不会恢复。
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, cursor::Hide)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;

    loop {
        let res = event_loop(&mut terminal, &mut app);

        // 有文件要编辑：挂起界面 → 开编辑器 → 回到界面，继续循环
        if let Some(path) = app.pending_open.take() {
            suspend(&mut terminal)?;
            open_in_editor(&path);
            resume(&mut terminal)?;

            app.reload();
            app.quit = false;
            app.focus_path(&path);
            app.status = format!("已编辑 {}", short_path(&path));
            continue;
        }

        // 没有挂起编辑 → 用户主动退出
        restore(&mut terminal)?;
        return res;
    }
}

fn suspend(terminal: &mut Tui) -> io::Result<()> {
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen, cursor::Show)?;
    Ok(())
}

fn resume(terminal: &mut Tui) -> io::Result<()> {
    enable_raw_mode()?;
    execute!(terminal.backend_mut(), EnterAlternateScreen, cursor::Hide)?;
    terminal.clear()?;
    Ok(())
}

fn restore(terminal: &mut Tui) -> io::Result<()> {
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen, cursor::Show)?;
    terminal.show_cursor()?;
    Ok(())
}

/// 状态栏显示用：相对数据根目录的路径
fn short_path(path: &Path) -> String {
    path.display()
        .to_string()
        .replace("/root/.openmausbot/", "")
}

/// 平台自动写的流水目录（memory/log 之类），默认折叠
const AUTO_DIRS: &[&str] = &["log"];

/// 遍历快照里所有 bot 的目录树，收集需要默认折叠的路径
fn default_collapsed(snap: &scan::Snapshot) -> HashSet<PathBuf> {
    fn walk(node: &scan::Node, out: &mut HashSet<PathBuf>) {
        if let scan::Node::Dir(d) = node {
            if AUTO_DIRS.contains(&d.name.as_str()) {
                out.insert(d.path.clone());
            }
            for c in &d.children {
                walk(c, out);
            }
        }
    }
    let mut out = HashSet::new();
    for bot in &snap.bots {
        if let Some(m) = &bot.memory {
            walk(m, &mut out);
        }
        if let Some(t) = &bot.tools {
            walk(t, &mut out);
        }
    }
    out
}

impl App {
    fn new(root: PathBuf) -> Self {
        let snap = scan::scan(&root);
        let fp = scan::fingerprint(&root);
        let mut app = Self {
            root,
            collapsed: default_collapsed(&snap),
            snap,
            tab: Tab::Bots,
            bot_idx: 0,
            tree: Vec::new(),
            tree_idx: 0,
            status: String::new(),
            quit: false,
            show_help: false,
            pending_open: None,
            confirm: None,
            last_trash: None,
            trash_items: Vec::new(),
            trash_idx: 0,
            purge_armed: false,
            fp,
            last_auto_check: std::time::Instant::now(),
            auto_refreshed: 0,
            last_sync: None,
            preview_path: None,
            preview: None,
            preview_scroll: 0,
            rename: None,
        };
        app.build_tree();
        app.status = format!(
            "{} 个 bot · {} 个文件",
            app.snap.bots.len(),
            app.snap.total_files()
        );
        app
    }

    fn reload(&mut self) {
        self.snap = scan::scan(&self.root);
        if self.bot_idx >= self.snap.bots.len() {
            self.bot_idx = 0;
        }
        self.fp = scan::fingerprint(&self.root);
        self.build_tree();
    }

    /// 外部改动了磁盘上的文件时自动重扫。
    ///
    /// 只在「指纹变了」且不在删确认中时动，避免打断用户输入；
    /// 光标尽量留在原来那个文件上，别让界面跳走。
    pub fn check_external_changes(&mut self) {
        // 200ms 一次 stat 成本可以接受，但没必要更密
        if self.last_auto_check.elapsed() < std::time::Duration::from_millis(500) {
            return;
        }
        self.last_auto_check = std::time::Instant::now();

        // 正在输入删除确认时别刷新，否则列表一变光标就错位
        if self.confirm.is_some() {
            return;
        }

        let now = scan::fingerprint(&self.root);
        if now == self.fp {
            return;
        }
        self.fp = now;

        // 记住当前选中的路径，重扫后回到原处
        let anchor = self.tree.get(self.tree_idx).map(|it| it.path.clone());
        let old_defaults = default_collapsed(&self.snap);
        let old_files = self.snap.total_files();
        let old_bots = self.snap.bots.len();

        self.snap = scan::scan(&self.root);
        if self.bot_idx >= self.snap.bots.len() {
            self.bot_idx = 0;
        }
        self.build_tree();

        // 只折叠「这次才出现」的自动目录；用户手动展开过的保持展开
        for p in default_collapsed(&self.snap) {
            if !old_defaults.contains(&p) {
                self.collapsed.insert(p);
            }
        }
        // 清掉已经不存在的路径，别让集合无限长
        self.collapsed.retain(|p| p.exists());

        if let Some(a) = anchor {
            if let Some(i) = self.tree.iter().position(|it| it.path == a) {
                self.tree_idx = i;
            }
        }
        if self.tab == Tab::Trash {
            self.refresh_trash();
        }
        self.auto_refreshed = self.auto_refreshed.saturating_add(1);
        self.last_sync = Some(std::time::Instant::now());

        // 只在文件数/ bot 数真的变了才写状态栏，否则每半分钟就被
        // bot 的日志写入冲掉一次用户自己刚设的提示。
        let new_files = self.snap.total_files();
        let new_bots = self.snap.bots.len();
        if new_files != old_files || new_bots != old_bots {
            self.status = format!("已同步外部改动（{new_bots} 个 bot · {new_files} 个文件）");
        }
    }

    /// 把光标移到指定路径所在的行（编辑完回来时用）
    fn focus_path(&mut self, path: &Path) {
        if let Some(i) = self.tree.iter().position(|it| it.path == path) {
            self.tree_idx = i;
        }
    }

    pub fn current_bot(&self) -> Option<&scan::Bot> {
        self.snap.bots.get(self.bot_idx)
    }

    fn build_tree(&mut self) {
        self.tree.clear();
        match self.tab {
            Tab::Bots => self.build_bot_tree(),
            Tab::Team => self.build_team_tree(),
            Tab::Trash => {} // 回收站页不用树
        }
        if self.tree_idx >= self.tree.len() {
            self.tree_idx = self.tree.len().saturating_sub(1);
        }
        // 树重建后光标下的文件可能变了
        if self.preview_path.is_some() {
            self.preview_path = None;
        }
        self.refresh_preview();
    }

    fn build_bot_tree(&mut self) {
        // 先把要渲染的节点拷出来，避免与 self 的可变借用冲突
        let Some(bot) = self.snap.bots.get(self.bot_idx) else {
            return;
        };
        let memory = bot.memory.clone();
        let tools = bot.tools.clone();
        let memory_file = bot.memory_file.clone();
        let soul_file = bot.soul_file.clone();

        if let Some(m) = &memory {
            self.push_node(m, 0);
        }
        if let Some(t) = &tools {
            self.push_node(t, 0);
        }
        if let Some(f) = &memory_file {
            let over = f.size > scan::MEMORY_MAX_BYTES
                || f.lines.map(|l| l > scan::MEMORY_MAX_LINES).unwrap_or(false);
            self.tree.push(TreeItem {
                depth: 0,
                label: f.name.clone(),
                kind: ItemKind::File,
                tag: Some("MEMORY".into()),
                path: f.path.clone(),
                is_dir: false,
                detail: format!(
                    "{} · {}/{} 行",
                    crate::ui::fmt_size(f.size),
                    f.lines.unwrap_or(0),
                    scan::MEMORY_MAX_LINES
                ),
                warn: over,
            });
        }
        if let Some(f) = &soul_file {
            let pct = (f.size as f64 / scan::SOUL_MAX_BYTES as f64 * 100.0) as u32;
            self.tree.push(TreeItem {
                depth: 0,
                label: f.name.clone(),
                kind: ItemKind::File,
                tag: Some("SOUL".into()),
                path: f.path.clone(),
                is_dir: false,
                detail: format!("{} · {}% / 24K", crate::ui::fmt_size(f.size), pct),
                warn: f.size > scan::SOUL_MAX_BYTES,
            });
        }
    }

    fn build_team_tree(&mut self) {
        for t in &self.snap.team {
            self.tree.push(TreeItem {
                depth: 0,
                label: t.node.name.clone(),
                kind: ItemKind::TeamFile,
                tag: None,
                path: t.node.path.clone(),
                is_dir: false,
                detail: format!("{} · {}", crate::ui::fmt_size(t.node.size), t.desc),
                warn: false,
            });
        }
    }

    // ── 删除 ────────────────────────────────────────────────────────

    /// 受保护文件：删了会让服务异常或 bot 失去身份
    fn protection(path: &Path) -> Option<&'static str> {
        let name = path.file_name()?.to_string_lossy();
        match name.as_ref() {
            "bots.json" => Some("服务运行时状态源，请用服务 API 修改"),
            "team-memory.json" => Some("团队共享记忆，请用服务 API 修改"),
            "default-bot.json" => Some("服务配置，请用服务 API 修改"),
            _ => None,
        }
    }

    /// 按 d / D 时先构造确认
    fn ask_delete(&mut self, permanent: bool) {
        let Some(item) = self.tree.get(self.tree_idx).cloned() else {
            return;
        };
        let (files, bytes) = trash::measure(&item.path);
        let is_dir = item.is_dir;

        // 目录含 5 个以上文件要打目录名
        let needs_typing = if is_dir && files >= 5 {
            item.path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
        } else {
            None
        };

        self.confirm = Some(Confirm {
            label: short_path(&item.path),
            path: item.path.clone(),
            files,
            bytes,
            is_dir,
            needs_typing,
            typed: String::new(),
            permanent,
            blocked: Self::protection(&item.path).map(|s| s.to_string()),
        });
    }

    /// 确认框里的按键
    fn handle_confirm_key(&mut self, k: KeyEvent) {
        let Some(c) = self.confirm.clone() else {
            return;
        };

        // 受保护的：任意键关掉
        if c.blocked.is_some() {
            self.confirm = None;
            return;
        }

        match k.code {
            KeyCode::Esc => {
                self.confirm = None;
                self.status = "已取消".into();
            }
            KeyCode::Enter => {
                if c.ready() {
                    self.do_delete(&c);
                } else {
                    self.status = "确认不匹配，已取消".into();
                    self.confirm = None;
                }
            }
            KeyCode::Backspace => {
                if let Some(c) = self.confirm.as_mut() {
                    c.typed.pop();
                }
            }
            KeyCode::Char(ch) => {
                // 单选 y/N 模式：只认 y
                if c.needs_typing.is_none() {
                    if ch.eq_ignore_ascii_case(&'y') {
                        self.do_delete(&c);
                    } else {
                        self.confirm = None;
                        self.status = "已取消".into();
                    }
                } else if let Some(c) = self.confirm.as_mut() {
                    c.typed.push(ch);
                }
            }
            _ => {}
        }
    }

    fn do_delete(&mut self, c: &Confirm) {
        self.confirm = None;
        let result = if c.permanent {
            trash::delete_permanent(&c.path).map(|_| None)
        } else {
            trash::move_to_trash(&self.root, &c.path).map(Some)
        };

        match result {
            Ok(meta) => {
                self.status = if c.permanent {
                    format!("已永久删除 {}", c.label)
                } else {
                    format!("已移到回收站 {}  ·  按 u 撤销", c.label)
                };
                self.last_trash = meta;
                self.refresh_trash();
                self.reload();
            }
            Err(e) => {
                self.status = format!("删除失败：{e}");
            }
        }
    }

    // ── 重命名 ──────────────────────────────────────────────────────

    /// R：开始重命名光标所在项
    fn ask_rename(&mut self) {
        let Some(item) = self.tree.get(self.tree_idx).cloned() else {
            return;
        };
        let name = match item.path.file_name() {
            Some(n) => n.to_string_lossy().to_string(),
            None => return,
        };
        self.rename = Some(Rename {
            original: name.clone(),
            typed: name,
            blocked: Self::rename_protection(&item.path)
                .or_else(|| {
                    if item.is_dir {
                        Self::rename_dir_protection(&item.path)
                    } else {
                        None
                    }
                })
                .map(|s| s.to_string()),
            path: item.path.clone(),
            error: None,
        });
    }

    /// 这些文件改名会让服务找不到它们
    fn rename_protection(path: &Path) -> Option<&'static str> {
        let name = path.file_name()?.to_string_lossy();
        match name.as_ref() {
            "bots.json" => Some("服务按这个名字读 bot 定义，改名会让服务读不到"),
            "team-memory.json" => Some("服务按这个名字读团队记忆，改名会让服务读不到"),
            "default-bot.json" => Some("服务按这个名字读默认 bot，改名会让服务读不到"),
            _ => None,
        }
    }

    /// 受管目录改名后 lazymaus 就扫不到了，等于把它从视野里弄丢。
    fn rename_dir_protection(path: &Path) -> Option<&'static str> {
        let name = path.file_name()?.to_string_lossy();
        match name.as_ref() {
            "memory" => Some("服务按 memory/ 这个名字找记忆目录，改名后它就不在管理范围里了"),
            "tools" => Some("服务按 tools/ 这个名字找工具目录，改名后它就不在管理范围里了"),
            _ => None,
        }
    }

    /// 重命名输入框里的按键
    fn handle_rename_key(&mut self, k: KeyEvent) {
        let Some(r) = self.rename.clone() else {
            return;
        };

        // 受保护的：任意键关掉
        if r.blocked.is_some() {
            self.rename = None;
            self.status = format!("不能重命名 {}", r.original);
            return;
        }

        match k.code {
            KeyCode::Esc => {
                self.rename = None;
                self.status = "已取消重命名".into();
            }
            KeyCode::Enter => self.do_rename(&r),
            KeyCode::Backspace => {
                if let Some(r) = self.rename.as_mut() {
                    r.typed.pop();
                    r.error = None;
                }
            }
            KeyCode::Char(ch) => {
                // 路径分隔符和空字符会让改名变成移动，直接拒绝
                if ch != '/' && ch != '\\' && ch != '\0' {
                    if let Some(r) = self.rename.as_mut() {
                        r.typed.push(ch);
                        r.error = None;
                    }
                }
            }
            _ => {}
        }
    }

    fn do_rename(&mut self, r: &Rename) {
        let new = r.typed.trim().to_string();

        if new.is_empty() {
            if let Some(r) = self.rename.as_mut() {
                r.error = Some("名字不能为空".into());
            }
            return;
        }
        if new == r.original {
            self.rename = None;
            self.status = "名字没变".into();
            return;
        }
        if new.starts_with('.') {
            if let Some(r) = self.rename.as_mut() {
                r.error = Some("不能改成隐藏文件".into());
            }
            return;
        }

        let target = r.target();
        if target.exists() {
            if let Some(r) = self.rename.as_mut() {
                r.error = Some("同名文件已存在".into());
            }
            return;
        }

        match std::fs::rename(&r.path, &target) {
            Ok(()) => {
                let label = short_path(&r.path);
                self.rename = None;
                self.reload();
                self.focus_path(&target);
                self.status = format!("已重命名 {label} → {new}");
            }
            Err(e) => {
                if let Some(r) = self.rename.as_mut() {
                    r.error = Some(format!("{e}"));
                }
            }
        }
    }

    /// u：撤销最近一次删除
    fn undo_delete(&mut self) {
        let Some(meta) = self.last_trash.clone() else {
            self.status = "没有可撤销的删除".into();
            return;
        };
        match trash::restore(&self.root, &meta) {
            Ok(p) => {
                self.status = format!("已恢复 {}", short_path(&p));
                self.last_trash = None;
                self.refresh_trash();
                self.reload();
                self.focus_path(&p);
            }
            Err(e) => {
                self.status = format!("恢复失败：{e}");
            }
        }
    }

    fn refresh_trash(&mut self) {
        self.trash_items = trash::list(&self.root);
        if self.trash_idx >= self.trash_items.len() {
            self.trash_idx = self.trash_items.len().saturating_sub(1);
        }
    }

    /// 回收站页的按键
    fn handle_trash_key(&mut self, k: KeyEvent) {
        // 除了 X 之外的任何键都解除清空待确认状态
        if !matches!(k.code, KeyCode::Char('X')) {
            self.purge_armed = false;
        }
        match k.code {
            KeyCode::Char('j') | KeyCode::Down => {
                if self.trash_idx + 1 < self.trash_items.len() {
                    self.trash_idx += 1;
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.trash_idx = self.trash_idx.saturating_sub(1);
            }
            KeyCode::Enter | KeyCode::Char('r') => {
                let Some(meta) = self.trash_items.get(self.trash_idx).cloned() else {
                    return;
                };
                match trash::restore(&self.root, &meta) {
                    Ok(p) => {
                        self.status = format!("已恢复 {}", short_path(&p));
                        self.refresh_trash();
                        self.reload();
                        self.focus_path(&p);
                    }
                    Err(e) => self.status = format!("恢复失败：{e}"),
                }
            }
            KeyCode::Char('x') | KeyCode::Delete => {
                let Some(meta) = self.trash_items.get(self.trash_idx).cloned() else {
                    return;
                };
                match trash::purge(&self.root, &meta) {
                    Ok(()) => {
                        self.status = format!("已彻底删除 {}", meta.relative);
                        self.refresh_trash();
                    }
                    Err(e) => self.status = format!("清理失败：{e}"),
                }
            }
            KeyCode::Char('X') => {
                // 清空整个回收站：要按两次，第一次只提示
                if self.purge_armed {
                    match trash::purge_all(&self.root) {
                        Ok(n) => {
                            self.status = format!("已清空回收站（{n} 项）");
                            self.purge_armed = false;
                            self.refresh_trash();
                        }
                        Err(e) => self.status = format!("清空失败：{e}"),
                    }
                } else {
                    self.purge_armed = true;
                    self.status = format!(
                        "清空全部 {} 项？再按一次 X 确认，其他键取消",
                        self.trash_items.len()
                    );
                }
            }
            _ => {}
        }
    }

    fn push_node(&mut self, node: &Node, depth: usize) {
        let Node::Dir(d) = node else {
            if let Node::File(f) = node {
                self.tree.push(TreeItem {
                    depth,
                    label: f.name.clone(),
                    kind: ItemKind::File,
                    tag: None,
                    path: f.path.clone(),
                    is_dir: false,
                    detail: crate::ui::fmt_size(f.size),
                    warn: false,
                });
            }
            return;
        };

        let has_children = !d.children.is_empty();
        let collapsed = self.collapsed.contains(&d.path);
        let arrow = if has_children {
            if collapsed { "▸" } else { "▾" }
        } else {
            " "
        };
        self.tree.push(TreeItem {
            depth,
            label: format!("{arrow} {}/", d.name),
            kind: ItemKind::Section,
            tag: None,
            path: d.path.clone(),
            is_dir: true,
            detail: format!("({})", node.file_count()),
            warn: false,
        });

        if collapsed {
            return;
        }
        for c in &d.children {
            self.push_node(c, depth + 1);
        }
    }

    fn move_down(&mut self) {
        if self.tree_idx + 1 < self.tree.len() {
            self.tree_idx += 1;
            self.refresh_preview();
        }
    }

    fn move_up(&mut self) {
        let before = self.tree_idx;
        self.tree_idx = self.tree_idx.saturating_sub(1);
        if before != self.tree_idx {
            self.refresh_preview();
        }
    }

    /// 光标换到别的文件时重读预览；同一文件不重复读盘
    pub fn refresh_preview(&mut self) {
        self.preview_scroll = 0;
        let Some(item) = self.tree.get(self.tree_idx) else {
            self.preview_path = None;
            self.preview = None;
            return;
        };
        if item.is_dir {
            self.preview_path = None;
            self.preview = None;
            return;
        }
        if self.preview_path.as_deref() == Some(item.path.as_path()) {
            return;
        }
        self.preview_path = Some(item.path.clone());
        self.preview = crate::preview::read(&item.path);
    }

    /// 预览上下滚动
    pub fn scroll_preview(&mut self, delta: isize) {
        let total = self.preview.as_ref().map(|p| p.lines.len()).unwrap_or(0);
        if total == 0 {
            return;
        }
        let cur = self.preview_scroll as isize + delta;
        self.preview_scroll = cur.clamp(0, total.saturating_sub(1) as isize) as usize;
    }

    fn toggle(&mut self) {
        let Some(item) = self.tree.get(self.tree_idx) else {
            return;
        };
        if !item.is_dir {
            return;
        }
        let path = item.path.clone();
        if !self.collapsed.remove(&path) {
            self.collapsed.insert(path);
        }
        self.build_tree();
    }

    fn open_current(&mut self) {
        let Some(item) = self.tree.get(self.tree_idx).cloned() else {
            return;
        };
        if item.is_dir {
            self.toggle();
            return;
        }
        // 不退出程序，只挂起界面去编辑
        self.pending_open = Some(item.path.clone());
        self.quit = true;
    }

    fn next_bot(&mut self, delta: isize) {
        if self.snap.bots.is_empty() {
            return;
        }
        let n = self.snap.bots.len() as isize;
        let mut i = self.bot_idx as isize + delta;
        if i < 0 {
            i = n - 1;
        }
        if i >= n {
            i = 0;
        }
        self.bot_idx = i as usize;
        self.tree_idx = 0;
        self.build_tree();
    }

    fn handle_key(&mut self, k: KeyEvent) {
        if k.kind != KeyEventKind::Press {
            return;
        }
        // 确认框优先吃掉所有按键
        if self.confirm.is_some() {
            self.handle_confirm_key(k);
            return;
        }
        // 重命名输入框同理
        if self.rename.is_some() {
            self.handle_rename_key(k);
            return;
        }
        if self.show_help {
            self.show_help = false;
            return;
        }
        // 回收站页有自己的键位
        if self.tab == Tab::Trash {
            match k.code {
                KeyCode::Char('q') => self.quit = true,
                KeyCode::Char('1') => {
                    self.tab = Tab::Bots;
                    self.tree_idx = 0;
                    self.build_tree();
                }
                KeyCode::Char('2') => {
                    self.tab = Tab::Team;
                    self.tree_idx = 0;
                    self.build_tree();
                }
                KeyCode::Char('3') => self.refresh_trash(),
                KeyCode::Char('?') | KeyCode::F(1) => self.show_help = true,
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.quit = true
                }
                _ => self.handle_trash_key(k),
            }
            return;
        }
        match k.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') | KeyCode::F(1) => self.show_help = true,
            KeyCode::Char('j') | KeyCode::Down => self.move_down(),
            KeyCode::Char('k') | KeyCode::Up => self.move_up(),
            KeyCode::Char('g') => {
                self.tree_idx = 0;
                self.refresh_preview();
            }
            KeyCode::Char('G') => {
                self.tree_idx = self.tree.len().saturating_sub(1);
                self.refresh_preview();
            }
            KeyCode::Tab => self.toggle(),
            KeyCode::Char(' ') => self.toggle(),
            KeyCode::Enter | KeyCode::Char('o') => self.open_current(),
            KeyCode::Char('d') if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                self.ask_delete(false)
            }
            KeyCode::Char('D') => self.ask_delete(true),
            KeyCode::Char('R') => self.ask_rename(),
            KeyCode::Char('u') if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                self.undo_delete()
            }
            KeyCode::Char('l') | KeyCode::Right => {
                if let Some(item) = self.tree.get(self.tree_idx) {
                    if item.is_dir && self.collapsed.contains(&item.path) {
                        self.toggle();
                    }
                }
            }
            KeyCode::Char('h') | KeyCode::Left => {
                if let Some(item) = self.tree.get(self.tree_idx) {
                    if item.is_dir && !self.collapsed.contains(&item.path) {
                        self.toggle();
                    }
                }
            }
            KeyCode::Char('J') => self.next_bot(1),
            KeyCode::Char('K') => self.next_bot(-1),
            KeyCode::Char('1') => {
                self.tab = Tab::Bots;
                self.tree_idx = 0;
                self.build_tree();
            }
            KeyCode::Char('2') => {
                self.tab = Tab::Team;
                self.tree_idx = 0;
                self.build_tree();
            }
            KeyCode::Char('3') => {
                self.tab = Tab::Trash;
                self.refresh_trash();
            }
            KeyCode::Char('r') => {
                self.reload();
                self.refresh_trash();
                self.status = "已重扫".into();
            }
            // 预览滚动
            KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                self.scroll_preview(-10)
            }
            KeyCode::Char('d') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                self.scroll_preview(10)
            }
            KeyCode::Char('[') => self.scroll_preview(-1),
            KeyCode::Char(']') => self.scroll_preview(1),
            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => self.quit = true,
            _ => {}
        }
    }
}

fn event_loop(terminal: &mut Tui, app: &mut App) -> io::Result<()> {
    loop {
        terminal.draw(|f| ui::draw(f, app))?;
        if app.quit {
            return Ok(());
        }
        // 等按键，同时把「外部文件改动」也当作一种事件
        if event::poll(std::time::Duration::from_millis(200))? {
            if let Event::Key(k) = event::read()? {
                app.handle_key(k);
            }
        }
        app.check_external_changes();
    }
}

fn open_in_editor(path: &Path) {
    let editor = std::env::var("EDITOR").unwrap_or_else(|_| "nvim".into());
    let mut parts = editor.split_whitespace();
    let Some(program) = parts.next() else { return };
    let mut cmd = Command::new(program);
    for p in parts {
        cmd.arg(p);
    }
    cmd.arg(path);
    let _ = cmd.status();
}
