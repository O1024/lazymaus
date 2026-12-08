//! 回收站：删除前留副本，支持恢复与清空
//!
//! 布局：
//!   <root>/.lazymaus-trash/<时间戳>/<原相对路径>
//!   <root>/.lazymaus-trash/<时间戳>/.meta.json
//!
//! 放数据目录内是因为与源文件同设备，移动只需 rename（快且原子）。
//! 跨设备时自动降级为 copy + unlink。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const TRASH_DIR: &str = ".lazymaus-trash";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meta {
    /// 删除时的时间戳目录名
    pub stamp: String,
    /// 原始绝对路径
    pub original: String,
    /// 相对数据根目录的路径（恢复时用这个定位）
    pub relative: String,
    pub is_dir: bool,
    /// 文件数（目录时大于 1）
    pub files: usize,
    pub bytes: u64,
    /// 属于哪个 bot（能从路径推出来就填）
    pub bot: Option<String>,
    pub deleted_at: String,
}

/// 回收站根目录
pub fn trash_root(root: &Path) -> PathBuf {
    root.join(TRASH_DIR)
}

/// 统计一个路径下的文件数与总字节
pub fn measure(path: &Path) -> (usize, u64) {
    fn walk(p: &Path, files: &mut usize, bytes: &mut u64) {
        let Ok(meta) = fs::symlink_metadata(p) else {
            return;
        };
        if meta.is_dir() {
            if let Ok(rd) = fs::read_dir(p) {
                for e in rd.flatten() {
                    walk(&e.path(), files, bytes);
                }
            }
        } else {
            *files += 1;
            *bytes += meta.len();
        }
    }
    let mut files = 0;
    let mut bytes = 0;
    walk(path, &mut files, &mut bytes);
    (files, bytes)
}

fn now_stamp() -> String {
    // 20261208-143022
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // 本地时间用 libc 太重，这里手算 UTC 够用（时间戳只作目录名）
    let days = secs / 86400;
    let rem = secs % 86400;
    let (y, m, d) = civil_from_days(days as i64);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// 从 Unix 天数换算年月日（Howard Hinnant 的算法）
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 从路径里认出所属 bot（workspaces/<id>/...）
pub fn bot_of(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let mut it = rel.components();
    if it.next()?.as_os_str() != "workspaces" {
        return None;
    }
    Some(it.next()?.as_os_str().to_string_lossy().to_string())
}

/// 把文件或目录移进回收站。返回 Meta。
pub fn move_to_trash(root: &Path, path: &Path) -> std::io::Result<Meta> {
    let trash = trash_root(root);
    fs::create_dir_all(&trash)?;

    let relative = path
        .strip_prefix(root)
        .map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("{} 不在 {} 之下", path.display(), root.display()),
            )
        })?
        .to_string_lossy()
        .to_string();

    // 同一秒内多次删除要避免撞名
    let base = now_stamp();
    let mut stamp = base.clone();
    let mut n = 1;
    while trash.join(&stamp).exists() {
        stamp = format!("{base}-{n}");
        n += 1;
    }

    let dest_dir = trash.join(&stamp);
    fs::create_dir_all(&dest_dir)?;

    let (files, bytes) = measure(path);
    let is_dir = fs::symlink_metadata(path).map(|m| m.is_dir()).unwrap_or(false);

    let meta = Meta {
        stamp: stamp.clone(),
        original: path.display().to_string(),
        relative: relative.clone(),
        is_dir,
        files,
        bytes,
        bot: bot_of(root, path),
        deleted_at: stamp.clone(),
    };

    // 目标路径保留原目录结构，方便人工翻
    let dest = dest_dir.join(&relative);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }

    // 同设备用 rename（快）；跨设备退化为 copy + remove
    if fs::rename(path, &dest).is_err() {
        copy_recursive(path, &dest)?;
        remove_recursive(path)?;
    }

    // 写元数据
    let meta_path = dest_dir.join(".meta.json");
    if let Ok(json) = serde_json::to_string_pretty(&meta) {
        fs::write(meta_path, json)?;
    }

    Ok(meta)
}

fn copy_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.is_dir() {
        fs::create_dir_all(dst)?;
        for e in fs::read_dir(src)?.flatten() {
            copy_recursive(&e.path(), &dst.join(e.file_name()))?;
        }
    } else {
        fs::copy(src, dst)?;
    }
    Ok(())
}

fn remove_recursive(path: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// 列出回收站里的条目，按时间倒序
pub fn list(root: &Path) -> Vec<Meta> {
    let trash = trash_root(root);
    let Ok(rd) = fs::read_dir(&trash) else {
        return Vec::new();
    };
    let mut out: Vec<Meta> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let f = e.path().join(".meta.json");
            let text = fs::read_to_string(f).ok()?;
            serde_json::from_str::<Meta>(&text).ok()
        })
        .collect();
    out.sort_by(|a, b| b.stamp.cmp(&a.stamp));
    out
}

/// 从回收站恢复。目标位置已存在时不覆盖，报错。
pub fn restore(root: &Path, meta: &Meta) -> std::io::Result<PathBuf> {
    let src = trash_root(root).join(&meta.stamp).join(&meta.relative);
    if !src.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("回收站里没有 {}", src.display()),
        ));
    }
    let dst = root.join(&meta.relative);
    if dst.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{} 已存在，避免覆盖", dst.display()),
        ));
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::rename(&src, &dst).is_err() {
        copy_recursive(&src, &dst)?;
        remove_recursive(&src)?;
    }
    // 清掉这一条的时间戳目录（如果空了）
    let dir = trash_root(root).join(&meta.stamp);
    let _ = fs::remove_dir(&dir); // 只剩空目录时才成功
    Ok(dst)
}

/// 彻底清空单条
pub fn purge(root: &Path, meta: &Meta) -> std::io::Result<()> {
    let dir = trash_root(root).join(&meta.stamp);
    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}

/// 清空整个回收站
pub fn purge_all(root: &Path) -> std::io::Result<usize> {
    let items = list(root);
    let n = items.len();
    let trash = trash_root(root);
    if trash.exists() {
        fs::remove_dir_all(&trash)?;
    }
    Ok(n)
}

/// 永久删除（跳过回收站）
pub fn delete_permanent(path: &Path) -> std::io::Result<()> {
    remove_recursive(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmpdir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("lazymaus-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn trash_and_restore_file() {
        let root = tmpdir("file");
        let f = root.join("a.md");
        fs::write(&f, "hello").unwrap();

        let meta = move_to_trash(&root, &f).unwrap();
        assert!(!f.exists(), "原文件应已删除");
        assert_eq!(meta.files, 1);
        assert_eq!(meta.bytes, 5);
        assert!(trash_root(&root).join(&meta.stamp).exists());

        let back = restore(&root, &meta).unwrap();
        assert_eq!(fs::read_to_string(&back).unwrap(), "hello");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn trash_and_restore_dir() {
        let root = tmpdir("dir");
        let d = root.join("memory");
        fs::create_dir_all(d.join("log")).unwrap();
        fs::write(d.join("a.md"), "1").unwrap();
        fs::write(d.join("log/b.md"), "22").unwrap();

        let meta = move_to_trash(&root, &d).unwrap();
        assert!(!d.exists());
        assert_eq!(meta.files, 2);
        assert_eq!(meta.bytes, 3);
        assert!(meta.is_dir);

        restore(&root, &meta).unwrap();
        assert_eq!(fs::read_to_string(d.join("a.md")).unwrap(), "1");
        assert_eq!(fs::read_to_string(d.join("log/b.md")).unwrap(), "22");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn list_and_purge() {
        let root = tmpdir("list");
        for i in 0..3 {
            let f = root.join(format!("f{i}.md"));
            fs::write(&f, "x").unwrap();
            move_to_trash(&root, &f).unwrap();
        }
        assert_eq!(list(&root).len(), 3);
        assert_eq!(purge_all(&root).unwrap(), 3);
        assert_eq!(list(&root).len(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_refuses_to_overwrite() {
        let root = tmpdir("overwrite");
        let f = root.join("a.md");
        fs::write(&f, "orig").unwrap();
        let meta = move_to_trash(&root, &f).unwrap();
        fs::write(&f, "new").unwrap(); // 删除后又建了同名文件
        assert!(restore(&root, &meta).is_err());
        assert_eq!(fs::read_to_string(&f).unwrap(), "new", "不能覆盖现存文件");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bot_detection() {
        let root = Path::new("/root/.openmausbot");
        let p = root.join("workspaces/abc-123/memory/x.md");
        assert_eq!(bot_of(root, &p).as_deref(), Some("abc-123"));
        let t = root.join("team-memory.json");
        assert_eq!(bot_of(root, &t), None);
    }
}
