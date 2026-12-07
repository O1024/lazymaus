//! 扫描 .openmausbot，只挑出人需要手动维护的文件

use std::fs;
use std::path::{Path, PathBuf};

pub const MEMORY_MAX_LINES: usize = 200;
pub const MEMORY_MAX_BYTES: u64 = 24_000;
pub const SOUL_MAX_BYTES: u64 = 24_000;

#[derive(Debug, Clone)]
pub struct FileNode {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub lines: Option<usize>,
}

impl FileNode {
    fn new(path: PathBuf) -> Option<Self> {
        let meta = fs::metadata(&path).ok()?;
        if !meta.is_file() {
            return None;
        }
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let lines = if name.ends_with(".md") {
            fs::read_to_string(&path).ok().map(|s| s.lines().count())
        } else {
            None
        };
        Some(Self {
            name,
            size: meta.len(),
            path,
            lines,
        })
    }
}

#[derive(Debug, Clone)]
pub struct DirNode {
    pub name: String,
    pub path: PathBuf,
    pub children: Vec<Node>,
}

#[derive(Debug, Clone)]
pub enum Node {
    Dir(DirNode),
    File(FileNode),
}

impl Node {
    pub fn name(&self) -> &str {
        match self {
            Node::Dir(d) => &d.name,
            Node::File(f) => &f.name,
        }
    }
    pub fn is_dir(&self) -> bool {
        matches!(self, Node::Dir(_))
    }
    /// 递归统计文件数
    pub fn file_count(&self) -> usize {
        match self {
            Node::File(_) => 1,
            Node::Dir(d) => d.children.iter().map(|c| c.file_count()).sum(),
        }
    }
}

fn walk(dir: &Path, label: &str) -> Option<Node> {
    let entries = fs::read_dir(dir).ok()?;
    let mut children = Vec::new();

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            if let Some(n) = walk(&path, &name) {
                children.push(n);
            }
        } else if meta.is_file() {
            if let Some(f) = FileNode::new(path) {
                children.push(Node::File(f));
            }
        }
    }

    // 目录在前，同类按名字排
    children.sort_by(|a, b| match (a.is_dir(), b.is_dir()) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name().to_lowercase().cmp(&b.name().to_lowercase()),
    });

    Some(Node::Dir(DirNode {
        name: label.to_string(),
        path: dir.to_path_buf(),
        children,
    }))
}

#[derive(Debug, Clone)]
pub struct Bot {
    pub id: String,
    pub name: String,
    pub title: String,
    pub color: String,
    pub memory: Option<Node>,
    pub tools: Option<Node>,
    pub memory_file: Option<FileNode>,
    pub soul_file: Option<FileNode>,
}

impl Bot {
    pub fn file_count(&self) -> usize {
        let mut n = 0;
        if let Some(m) = &self.memory {
            n += m.file_count();
        }
        if let Some(t) = &self.tools {
            n += t.file_count();
        }
        if self.memory_file.is_some() {
            n += 1;
        }
        if self.soul_file.is_some() {
            n += 1;
        }
        n
    }
}

#[derive(Debug, Clone)]
pub struct TeamFile {
    pub node: FileNode,
    pub desc: &'static str,
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub team: Vec<TeamFile>,
    pub bots: Vec<Bot>,
}

impl Snapshot {
    pub fn total_files(&self) -> usize {
        self.team.len() + self.bots.iter().map(|b| b.file_count()).sum::<usize>()
    }
}

/// 读 bots.json，拿每个 bot 的 id / 名字 / 头衔 / 颜色
fn read_bot_defs(root: &Path) -> Vec<(String, String, String, String)> {
    let Ok(text) = fs::read_to_string(root.join("bots.json")) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|b| {
            let id = b.get("id")?.as_str()?.to_string();
            let name = b
                .get("name")
                .and_then(|x| x.as_str())
                .unwrap_or(&id[..8.min(id.len())])
                .to_string();
            let title = b
                .get("title")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let color = b
                .get("color")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            Some((id, name, title, color))
        })
        .collect()
}

pub fn scan(root: &Path) -> Snapshot {
    let mut team = Vec::new();
    for (name, desc) in [
        ("team-memory.json", "团队共享记忆"),
        ("bots.json", "bot 定义"),
        ("default-bot.json", "默认协调 bot"),
    ] {
        if let Some(f) = FileNode::new(root.join(name)) {
            team.push(TeamFile { node: f, desc });
        }
    }

    let mut bots = Vec::new();
    for (id, name, title, color) in read_bot_defs(root) {
        let ws = root.join("workspaces").join(&id);
        bots.push(Bot {
            memory: walk(&ws.join("memory"), "memory"),
            tools: walk(&ws.join("tools"), "tools"),
            memory_file: FileNode::new(ws.join("MEMORY.md")),
            soul_file: FileNode::new(root.join("bots").join(&id).join("SOUL.md")),
            id,
            name,
            title,
            color,
        });
    }

    Snapshot { team, bots }
}

/// 所有可编辑文件的路径（给 grep / 外部工具用）
pub fn all_files(snap: &Snapshot) -> Vec<PathBuf> {
    fn collect(node: &Node, out: &mut Vec<PathBuf>) {
        match node {
            Node::File(f) => out.push(f.path.clone()),
            Node::Dir(d) => {
                for c in &d.children {
                    collect(c, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    for t in &snap.team {
        out.push(t.node.path.clone());
    }
    for b in &snap.bots {
        if let Some(m) = &b.memory {
            collect(m, &mut out);
        }
        if let Some(t) = &b.tools {
            collect(t, &mut out);
        }
        if let Some(f) = &b.memory_file {
            out.push(f.path.clone());
        }
        if let Some(f) = &b.soul_file {
            out.push(f.path.clone());
        }
    }
    out
}
