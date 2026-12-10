//! 渲染：lazygit 风格的三栏布局

use crate::app::{App, ItemKind, Tab};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{block::BorderType, Block, Borders, List, ListItem, ListState, Paragraph},
    Frame,
};
use unicode_width::UnicodeWidthStr;

pub fn fmt_size(n: u64) -> String {
    if n < 1024 {
        format!("{n}B")
    } else if n < 1024 * 1024 {
        format!("{:.1}K", n as f64 / 1024.0)
    } else {
        format!("{:.1}M", n as f64 / (1024.0 * 1024.0))
    }
}

const BOT_COLORS: &[(&str, Color)] = &[
    ("green", Color::Green),
    ("red", Color::Red),
    ("blue", Color::Blue),
    ("yellow", Color::Yellow),
    ("cyan", Color::Cyan),
    ("magenta", Color::Magenta),
    ("orange", Color::Rgb(255, 165, 0)),
    ("purple", Color::Rgb(180, 120, 255)),
];

fn bot_color(name: &str) -> Color {
    BOT_COLORS
        .iter()
        .find(|(k, _)| *k == name)
        .map(|(_, c)| *c)
        .unwrap_or(Color::Gray)
}

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();

    if app.show_help {
        draw_help(f, area);
        return;
    }

    // 底部状态栏 + 命令提示
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // 顶部标签
            Constraint::Min(3),    // 主体
            Constraint::Length(1), // 状态行
            Constraint::Length(1), // 键位提示
        ])
        .split(area);

    draw_tabs(f, chunks[0], app);

    if app.tab == Tab::Trash {
        draw_trash(f, chunks[1], app);
        draw_status(f, chunks[2], app);
        draw_hints(f, chunks[3]);
        return;
    }

    // 左边 bot 列表 | 中间文件树 | 右边预览/详情
    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(22),
            Constraint::Min(28),
            Constraint::Percentage(42),
        ])
        .split(chunks[1]);

    draw_bot_list(f, body[0], app);
    draw_tree(f, body[1], app);
    draw_info(f, body[2], app);

    draw_status(f, chunks[2], app);
    // 有确认框时，底部换成确认提示；有重命名时换成输入行
    if let Some(r) = &app.rename {
        draw_rename(f, chunks[3], r);
    } else {
        match &app.confirm {
            Some(c) => draw_confirm(f, chunks[3], c),
            None => draw_hints(f, chunks[3]),
        }
    }
}

fn draw_rename(f: &mut Frame, area: Rect, r: &crate::app::Rename) {
    if let Some(reason) = &r.blocked {
        let style = Style::default()
            .fg(Color::Black)
            .bg(Color::Red)
            .add_modifier(Modifier::BOLD);
        f.render_widget(
            Paragraph::new(Span::styled(
                format!(" 不能重命名 {}：{}  [任意键返回] ", r.original, reason),
                style,
            )),
            area,
        );
        return;
    }

    let style = Style::default()
        .fg(Color::Black)
        .bg(Color::Cyan)
        .add_modifier(Modifier::BOLD);

    let mut text = format!(" 重命名为 {}_  [⏎ 确认  Esc 取消] ", r.typed);
    if let Some(e) = &r.error {
        text = format!(" ⚠ {e}  ·  {}", text.trim());
    }
    f.render_widget(Paragraph::new(Span::styled(text, style)), area);
}

fn draw_confirm(f: &mut Frame, area: Rect, c: &crate::app::Confirm) {
    let blocked = c.blocked.is_some();
    let style = if blocked {
        Style::default().fg(Color::Black).bg(Color::Red).add_modifier(Modifier::BOLD)
    } else if c.permanent {
        Style::default().fg(Color::White).bg(Color::Red).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Black).bg(Color::Yellow).add_modifier(Modifier::BOLD)
    };
    let text = c.prompt().replace('\n', "  ");
    f.render_widget(Paragraph::new(Span::styled(format!(" {text} "), style)), area);
}

fn draw_trash(f: &mut Frame, area: Rect, app: &App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::DarkGray))
        .title(Span::styled(
            format!(" 回收站 · {} 项 ", app.trash_items.len()),
            Style::default().fg(Color::Cyan),
        ));

    if app.trash_items.is_empty() {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "  空。按 d 删除的文件会先放这里。",
                Style::default().fg(Color::DarkGray),
            )))
            .block(block),
            area,
        );
        return;
    }

    let items: Vec<ListItem> = app
        .trash_items
        .iter()
        .map(|m| {
            let line1 = Line::from(vec![
                Span::styled("▪ ", Style::default().fg(Color::Yellow)),
                Span::styled(m.relative.clone(), Style::default().fg(Color::White)),
            ]);
            let line2 = Line::from(Span::styled(
                format!(
                    "   {}  ·  {} 个文件  ·  {}  ·  {}",
                    m.stamp,
                    m.files,
                    fmt_size(m.bytes),
                    m.bot.as_deref().unwrap_or("团队")
                ),
                Style::default().fg(Color::DarkGray),
            ));
            ListItem::new(vec![line1, line2])
        })
        .collect();

    let mut state = ListState::default();
    state.select(Some(app.trash_idx));
    f.render_stateful_widget(List::new(items).block(block), area, &mut state);
}

fn draw_tabs(f: &mut Frame, area: Rect, app: &App) {
    let mk = |name: &str, active: bool, key: &str| {
        if active {
            Span::styled(
                format!(" {key} {name} "),
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(format!(" {key} {name} "), Style::default().fg(Color::DarkGray))
        }
    };
    let line = Line::from(vec![
        Span::styled(" lazymaus ", Style::default().fg(Color::Black).bg(Color::White).add_modifier(Modifier::BOLD)),
        Span::raw("  "),
        mk("Bots", app.tab == Tab::Bots, "1"),
        mk("Team", app.tab == Tab::Team, "2"),
        mk(
            &format!("Trash{}", if app.trash_items.is_empty() { String::new() } else { format!(" {}", app.trash_items.len()) }),
            app.tab == Tab::Trash,
            "3",
        ),
        Span::raw("  "),
        Span::styled(
            app.root.display().to_string(),
            Style::default().fg(Color::DarkGray),
        ),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

fn draw_bot_list(f: &mut Frame, area: Rect, app: &App) {
    let mut items: Vec<ListItem> = Vec::new();
    let mut state = ListState::default();
    state.select(Some(app.bot_idx));

    for (i, bot) in app.snap.bots.iter().enumerate() {
        let selected = i == app.bot_idx && app.tab == Tab::Bots;
        let c = bot_color(&bot.color);
        let n = bot.file_count();

        let name_style = if selected {
            Style::default().fg(Color::Black).bg(c).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(c).add_modifier(Modifier::BOLD)
        };

        let line1 = Line::from(vec![
            Span::styled(format!(" {:11}", truncate(&bot.name, 11)), name_style),
            Span::styled(
                format!(" {n:>3}"),
                if selected {
                    Style::default().fg(Color::Black).bg(c)
                } else {
                    Style::default().fg(Color::DarkGray)
                },
            ),
        ]);
        let line2 = Line::from(Span::styled(
            format!("  {}", truncate(&bot.title, 20)),
            if selected {
                Style::default().fg(Color::Black).bg(Color::Gray)
            } else {
                Style::default().fg(Color::DarkGray)
            },
        ));
        items.push(ListItem::new(vec![line1, line2]));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::DarkGray))
        .title(Span::styled(" Bots ", Style::default().fg(Color::Cyan)));

    let list = List::new(items).block(block);
    f.render_stateful_widget(list, area, &mut state);
}

fn truncate(s: &str, width: usize) -> String {
    let mut out = String::new();
    let mut w = 0;
    for ch in s.chars() {
        let cw = UnicodeWidthStr::width(ch.to_string().as_str());
        if w + cw > width {
            out.push('…');
            break;
        }
        out.push(ch);
        w += cw;
    }
    out
}

fn draw_tree(f: &mut Frame, area: Rect, app: &App) {
    let base_title = match app.tab {
        Tab::Bots => app
            .current_bot()
            .map(|b| format!(" {} · {} ", b.name, b.title))
            .unwrap_or_else(|| " 文件 ".into()),
        Tab::Team => " 团队文件 ".into(),
        Tab::Trash => " 回收站 ".into(),
    };
    // 刚同步过外部改动 → 标题前亮一个小圆点，两秒后消失
    let title = match app.last_sync {
        Some(t) if t.elapsed() < std::time::Duration::from_secs(2) => {
            format!(" ● {}", base_title.trim())
        }
        _ => base_title,
    };

    let mut items: Vec<ListItem> = Vec::new();
    for (i, item) in app.tree.iter().enumerate() {
        let selected = i == app.tree_idx;
        let indent = "  ".repeat(item.depth);

        let base = if selected {
            Style::default().bg(Color::Rgb(40, 60, 80))
        } else {
            Style::default()
        };

        let (icon, color) = match item.kind {
            ItemKind::Section => ("", Color::Blue),
            ItemKind::File if item.tag.as_deref() == Some("MEMORY") => ("◆ ", Color::Yellow),
            ItemKind::File if item.tag.as_deref() == Some("SOUL") => ("★ ", Color::Magenta),
            ItemKind::File => ("· ", Color::White),
            ItemKind::TeamFile => ("▪ ", Color::Cyan),
        };

        let label_color = if item.warn {
            Color::Red
        } else {
            color
        };

        let mut spans = vec![
            Span::styled(indent, base),
            Span::styled(icon, base.fg(label_color)),
            Span::styled(
                item.label.clone(),
                base.fg(label_color).add_modifier(if item.is_dir {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
            ),
        ];

        if !item.detail.is_empty() {
            spans.push(Span::styled(
                format!("  {}", item.detail),
                base.fg(if item.warn { Color::Red } else { Color::DarkGray }),
            ));
        }

        items.push(ListItem::new(Line::from(spans)));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::DarkGray))
        .title(Span::styled(title, Style::default().fg(Color::Yellow)));

    // 手动滚动，保证选中项可见
    let inner_h = area.height.saturating_sub(2) as usize;
    let offset = if app.tree_idx >= inner_h {
        app.tree_idx + 1 - inner_h
    } else {
        0
    };

    let list = List::new(items).block(block);
    let mut state = ListState::default();
    state.select(Some(app.tree_idx.saturating_sub(offset)));
    f.render_stateful_widget(list, area, &mut state);
}

fn draw_preview(f: &mut Frame, area: Rect, app: &App, pv: &crate::preview::Preview) {
    let name = app
        .preview_path
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "预览".into());

    // 标题带滚动位置指示
    let total = pv.lines.len();
    let title = if total > 0 {
        format!(
            " {} · {} {}/{} ",
            name,
            fmt_size(pv.size),
            app.preview_scroll + 1,
            total
        )
    } else {
        format!(" {} · {} ", name, fmt_size(pv.size))
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::DarkGray))
        .title(Span::styled(title, Style::default().fg(Color::Cyan)));

    if pv.lines.is_empty() {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "  （空文件）",
                Style::default().fg(Color::DarkGray),
            )))
            .block(block),
            area,
        );
        return;
    }

    let visible = area.height.saturating_sub(2) as usize;
    let start = app.preview_scroll.min(pv.lines.len().saturating_sub(1));

    let mut out: Vec<Line> = Vec::new();
    for i in start..pv.lines.len().min(start + visible) {
        let raw = &pv.lines[i];
        // 简单的 Markdown 观感：标题加粗着色
        let style = if raw.starts_with('#') {
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
        } else if raw.trim_start().starts_with("- ")
            || raw.trim_start().starts_with("* ")
            || raw.trim_start().starts_with("· ")
        {
            Style::default().fg(Color::Gray)
        } else {
            Style::default().fg(Color::White)
        };
        out.push(Line::from(Span::styled(raw.clone(), style)));
    }

    // 底部提示还有多少行
    let rest = pv.lines.len().saturating_sub(start + visible);
    if rest > 0 {
        out.push(Line::from(Span::styled(
            format!("  ⋯ 还有 {rest} 行（] 下翻  [ 上翻）"),
            Style::default().fg(Color::DarkGray),
        )));
    } else if pv.truncated {
        out.push(Line::from(Span::styled(
            "  ⋯ 文件更长，仅预览开头",
            Style::default().fg(Color::DarkGray),
        )));
    }

    f.render_widget(Paragraph::new(out).block(block), area);
}

fn draw_info(f: &mut Frame, area: Rect, app: &App) {
    // 光标停在文件上 → 右侧变成预览
    if let Some(pv) = &app.preview {
        draw_preview(f, area, app, pv);
        return;
    }
    draw_info_orig(f, area, app);
}

fn draw_info_orig(f: &mut Frame, area: Rect, app: &App) {
    let mut lines: Vec<Line> = Vec::new();

    match app.tab {
        Tab::Bots => {
            if let Some(bot) = app.current_bot() {
                lines.push(Line::from(Span::styled(
                    &bot.name,
                    Style::default()
                        .fg(bot_color(&bot.color))
                        .add_modifier(Modifier::BOLD),
                )));
                lines.push(Line::from(Span::styled(
                    &bot.title,
                    Style::default().fg(Color::Gray),
                )));
                lines.push(Line::from(""));
                lines.push(Line::from(vec![
                    Span::styled("id  ", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        format!("{}…", &bot.id[..8.min(bot.id.len())]),
                        Style::default().fg(Color::DarkGray),
                    ),
                ]));
                lines.push(Line::from(vec![
                    Span::styled("文件 ", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        bot.file_count().to_string(),
                        Style::default().fg(Color::White),
                    ),
                ]));
                if let Some(m) = &bot.memory {
                    lines.push(Line::from(vec![
                        Span::styled("memory ", Style::default().fg(Color::DarkGray)),
                        Span::styled(
                            m.file_count().to_string(),
                            Style::default().fg(Color::White),
                        ),
                    ]));
                }
                if let Some(t) = &bot.tools {
                    lines.push(Line::from(vec![
                        Span::styled("tools  ", Style::default().fg(Color::DarkGray)),
                        Span::styled(
                            t.file_count().to_string(),
                            Style::default().fg(Color::White),
                        ),
                    ]));
                }
                lines.push(Line::from(""));
                // 预算进度
                if let Some(f) = &bot.memory_file {
                    let used = f.lines.unwrap_or(0);
                    let pct = (used as f64 / crate::scan::MEMORY_MAX_LINES as f64 * 100.0) as u32;
                    lines.push(Line::from(Span::styled(
                        "MEMORY.md",
                        Style::default().fg(Color::Yellow),
                    )));
                    lines.push(progress_line(
                        used,
                        crate::scan::MEMORY_MAX_LINES,
                        pct,
                        used > crate::scan::MEMORY_MAX_LINES,
                    ));
                    lines.push(Line::from(""));
                }
                if let Some(f) = &bot.soul_file {
                    let pct = (f.size as f64 / crate::scan::SOUL_MAX_BYTES as f64 * 100.0) as u32;
                    lines.push(Line::from(Span::styled(
                        "SOUL.md",
                        Style::default().fg(Color::Magenta),
                    )));
                    lines.push(progress_line(
                        f.size as usize,
                        crate::scan::SOUL_MAX_BYTES as usize,
                        pct,
                        f.size > crate::scan::SOUL_MAX_BYTES,
                    ));
                }
            }
        }
        Tab::Team => {
            lines.push(Line::from(Span::styled(
                "团队级文件",
                Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(""));
            for t in &app.snap.team {
                lines.push(Line::from(vec![
                    Span::styled("▪ ", Style::default().fg(Color::Cyan)),
                    Span::styled(&t.node.name, Style::default().fg(Color::White)),
                ]));
                lines.push(Line::from(Span::styled(
                    format!("   {}", t.desc),
                    Style::default().fg(Color::DarkGray),
                )));
            }
        }
        Tab::Trash => {
            lines.push(Line::from(Span::styled(
                "回收站",
                Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!("{} 项", app.trash_items.len()),
                Style::default().fg(Color::White),
            )));
            let total: u64 = app.trash_items.iter().map(|m| m.bytes).sum();
            lines.push(Line::from(Span::styled(
                fmt_size(total),
                Style::default().fg(Color::DarkGray),
            )));
        }
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::DarkGray))
        .title(Span::styled(" 详情 ", Style::default().fg(Color::Cyan)));

    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn progress_line(used: usize, max: usize, pct: u32, over: bool) -> Line<'static> {
    let width = 16usize;
    let filled = ((used.min(max) as f64 / max as f64) * width as f64) as usize;
    let color = if over {
        Color::Red
    } else if pct > 80 {
        Color::Yellow
    } else {
        Color::Green
    };
    Line::from(vec![
        Span::styled("█".repeat(filled), Style::default().fg(color)),
        Span::styled(
            "░".repeat(width - filled),
            Style::default().fg(Color::Rgb(50, 50, 50)),
        ),
        Span::styled(format!(" {pct}%"), Style::default().fg(color)),
    ])
}

fn draw_status(f: &mut Frame, area: Rect, app: &App) {
    let sel = app.tree.get(app.tree_idx);
    let path = sel
        .map(|i| {
            i.path
                .strip_prefix(&app.root)
                .unwrap_or(&i.path)
                .display()
                .to_string()
        })
        .unwrap_or_default();

    let line = Line::from(vec![
        Span::styled(" ", Style::default()),
        Span::styled(app.status.clone(), Style::default().fg(Color::DarkGray)),
        Span::raw("  "),
        Span::styled(path, Style::default().fg(Color::Gray)),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

fn draw_hints(f: &mut Frame, area: Rect) {
    let hints = [
        ("↑↓/jk", "移动"),
        ("⏎", "打开"),
        ("d", "删除"),
        ("u", "撤销"),
        ("tab", "折叠"),
        ("J/K", "换 bot"),
        ("1/2/3", "页"),
        ("?", "帮助"),
        ("q", "退出"),
    ];
    let mut spans = vec![Span::raw(" ")];
    for (k, v) in hints {
        spans.push(Span::styled(
            k.to_string(),
            Style::default()
                .fg(Color::Black)
                .bg(Color::Rgb(120, 120, 120))
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(" {v}  "),
            Style::default().fg(Color::DarkGray),
        ));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_help(f: &mut Frame, area: Rect) {
    let text = vec![
        Line::from(Span::styled(
            "lazymaus — MausBot 可编辑文件浏览器",
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::styled("导航", Style::default().fg(Color::Yellow))),
        Line::from("  j/↓   k/↑     上下移动"),
        Line::from("  g     G       跳到首/尾"),
        Line::from("  J     K       下一个/上一个 bot"),
        Line::from(""),
        Line::from(Span::styled("操作", Style::default().fg(Color::Yellow))),
        Line::from("  ⏎ / o         打开选中文件（退出后用 $EDITOR 打开）"),
        Line::from("  tab / 空格    展开或折叠目录"),
        Line::from("  [ / ]         预览上翻 / 下翻一行"),
        Line::from("  Ctrl+u/Ctrl+d 预览上翻 / 下翻十行"),
        Line::from("  h / l         折叠 / 展开"),
        Line::from("  d             删除到回收站（可撤销）"),
        Line::from("  R             重命名（⏎ 确认  Esc 取消）"),
        Line::from("  D             永久删除（不走回收站）"),
        Line::from("  u             撤销上一次删除"),
        Line::from("  r             重新扫描磁盘"),
        Line::from(""),
        Line::from(Span::styled("回收站（3 键）", Style::default().fg(Color::Yellow))),
        Line::from("  ⏎ / r         恢复选中项"),
        Line::from("  x / Del       彻底删除选中项"),
        Line::from("  X             清空回收站（连按两次）"),
        Line::from(""),
        Line::from(Span::styled("视图", Style::default().fg(Color::Yellow))),
        Line::from("  1             机器人文件页"),
        Line::from("  2             团队文件页"),
        Line::from("  3             回收站"),
        Line::from("  ?             本帮助"),
        Line::from("  q / Ctrl-C    退出"),
        Line::from(""),
        Line::from(Span::styled(
            "删除前会确认；目录含 5 个以上文件时要求输入目录名。",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            "bots.json / team-memory.json / default-bot.json 受保护，不允许在界面里删除。",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "只显示 workspaces/<id>/memory|tools、MEMORY.md、bots/<id>/SOUL.md 和团队级配置文件。",
            Style::default().fg(Color::DarkGray),
        )),
    ];
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(Span::styled(" 帮助 ", Style::default().fg(Color::Cyan)));
    f.render_widget(Paragraph::new(text).block(block), area);
}
