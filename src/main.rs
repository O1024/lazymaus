//! 主入口：lazygit 风格的三栏 TUI

mod app;
mod preview;
mod scan;
mod trash;
mod ui;

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // 支持：lazymaus [root]  /  lazymaus --list  /  lazymaus --path <关键字>
    let mut root = std::env::var("MAUSBOT_ROOT").unwrap_or_else(|_| "/root/.openmausbot".into());
    let mut list = false;
    let mut dump = false;
    let mut print_path: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--list" | "-l" => list = true,
            "--dump" | "-d" => dump = true,
            "--path" | "-p" => {
                i += 1;
                print_path = args.get(i).cloned();
            }
            "--help" | "-h" => {
                println!(
                    "lazymaus — MausBot 可编辑文件浏览器

用法
  lazymaus                打开界面
  lazymaus --list         列出全部可编辑文件
  lazymaus --path <kw>    打印匹配的第一个文件路径
  lazymaus --dump         打印每个 bot 的目录树
  lazymaus <root>         指定数据目录（默认 /root/.openmausbot）

按键
  j/k 或 ↑↓   移动        ⏎/o      打开文件
  tab/空格    展开折叠    J/K      换 bot
  d/D         删除        R        重命名
  u           撤销        [ / ]    预览滚动
  1/2/3       页          r        重扫
  ?           帮助        q        退出"
                );
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("未知选项: {other}");
                return ExitCode::FAILURE;
            }
            other => root = other.to_string(),
        }
        i += 1;
    }

    let root = PathBuf::from(root);
    if !root.is_dir() {
        eprintln!("目录不存在: {}", root.display());
        return ExitCode::FAILURE;
    }

    if list || print_path.is_some() {
        let snap = scan::scan(&root);
        let files = scan::all_files(&snap);
        if let Some(kw) = print_path {
            let kw = kw.to_lowercase();
            // 先按路径匹配
            if let Some(f) = files
                .iter()
                .find(|f| f.to_string_lossy().to_lowercase().contains(&kw))
            {
                println!("{}", f.display());
                return ExitCode::SUCCESS;
            }
            // 再按 bot 名字解析：lazymaus --path hazel
            if let Some(bot) = snap
                .bots
                .iter()
                .find(|b| b.name.to_lowercase().starts_with(&kw))
            {
                if let Some(f) = &bot.soul_file {
                    println!("{}", f.path.display());
                    return ExitCode::SUCCESS;
                }
            }
            return ExitCode::FAILURE;
        }
        for f in files {
            println!("{}", f.display());
        }
        return ExitCode::SUCCESS;
    }

    // 诊断：打印每个 bot 的目录树与折叠判定
    if dump {
        let snap = scan::scan(&root);
        for bot in &snap.bots {
            println!("=== {} ({}) ===", bot.name, bot.title);
            fn show(node: &scan::Node, depth: usize, prefix: &str) {
                if let scan::Node::Dir(d) = node {
                    println!(
                        "{}{}{}/  ({} 文件)",
                        "  ".repeat(depth),
                        prefix,
                        d.name,
                        node.file_count()
                    );
                    for c in &d.children {
                        show(c, depth + 1, "");
                    }
                }
            }
            if let Some(m) = &bot.memory {
                show(m, 0, "");
            }
        }
        return ExitCode::SUCCESS;
    }

    match app::run(root) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("错误: {e}");
            ExitCode::FAILURE
        }
    }
}
