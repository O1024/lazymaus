//! 应用状态与事件循环

use crate::scan::{self, Node, Snapshot};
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
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tab {
    Bots,
    Team,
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
        self.build_tree();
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
        }
        if self.tree_idx >= self.tree.len() {
            self.tree_idx = self.tree.len().saturating_sub(1);
        }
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
        }
    }

    fn move_up(&mut self) {
        self.tree_idx = self.tree_idx.saturating_sub(1);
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
        if self.show_help {
            self.show_help = false;
            return;
        }
        match k.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') | KeyCode::F(1) => self.show_help = true,
            KeyCode::Char('j') | KeyCode::Down => self.move_down(),
            KeyCode::Char('k') | KeyCode::Up => self.move_up(),
            KeyCode::Char('g') => self.tree_idx = 0,
            KeyCode::Char('G') => self.tree_idx = self.tree.len().saturating_sub(1),
            KeyCode::Tab => self.toggle(),
            KeyCode::Char(' ') => self.toggle(),
            KeyCode::Enter | KeyCode::Char('o') => self.open_current(),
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
            KeyCode::Char('r') => {
                self.reload();
                self.status = "已重扫".into();
            }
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
        if event::poll(std::time::Duration::from_millis(200))? {
            if let Event::Key(k) = event::read()? {
                app.handle_key(k);
            }
        }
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
