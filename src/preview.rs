//! 读文件开头几行做预览，别把整个大文件读进内存。

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

/// 预览最多读这么多行
pub const PREVIEW_MAX_LINES: usize = 200;
/// 单行最长显示这么多字符，超了截断（防止一行巨长的 JSON 把界面撑爆）
pub const PREVIEW_MAX_COLS: usize = 400;
/// 文件超过这么大就不读内容了，只显示提示
pub const PREVIEW_MAX_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone)]
pub struct Preview {
    pub lines: Vec<String>,
    /// 还有更多行没读
    pub truncated: bool,
    /// 文件总大小
    pub size: u64,
}

/// 读文件开头。读不了就返回 None（比如是二进制或没权限）。
pub fn read(path: &Path) -> Option<Preview> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    if meta.len() > PREVIEW_MAX_BYTES {
        return Some(Preview {
            lines: vec![format!(
                "（文件较大，{}，不预览。按 ⏎ 用编辑器打开）",
                crate::ui::fmt_size(meta.len())
            )],
            truncated: false,
            size: meta.len(),
        });
    }

    let file = File::open(path).ok()?;
    let reader = BufReader::new(file);
    let mut lines = Vec::new();
    let mut truncated = false;

    for line in reader.lines() {
        let Ok(line) = line else {
            // 非 UTF-8 就按二进制处理，别显示乱码
            return Some(Preview {
                lines: vec!["（二进制文件，不预览）".into()],
                truncated: false,
                size: meta.len(),
            });
        };
        if lines.len() >= PREVIEW_MAX_LINES {
            truncated = true;
            break;
        }
        // 制表符展开成空格，控制字符去掉
        let cleaned: String = line
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
            .map(|c| if c == '\t' { ' ' } else { c })
            .take(PREVIEW_MAX_COLS)
            .collect();
        lines.push(cleaned);
    }

    Some(Preview {
        lines,
        truncated,
        size: meta.len(),
    })
}
