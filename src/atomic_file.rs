use anyhow::{Context, Result};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("文件没有父目录")?;
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".qagent-{}.tmp", crate::run_store::unique_id()));
    // create_new 失败时该名字可能属于另一个写入者，不能进入本次清理逻辑。
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .with_context(|| format!("无法在 {} 创建临时文件", parent.display()))?;
    let result = (|| -> Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        replace_file(&temporary, path).with_context(|| format!("无法替换 {}", path.display()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// std::fs 会自动处理超长路径，直接调用 MoveFileExW 时也必须对两端分别处理。
/// 先规范化普通相对路径中的斜杠和 `..`，不要求目标已存在，也不解析符号链接。
#[cfg(windows)]
fn move_path(path: &Path) -> std::io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};

    let absolute = std::path::absolute(path)?;
    let mut wide: Vec<_> = absolute.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    if wide.len() >= 260 {
        if let Some(Component::Prefix(prefix)) = absolute.components().next() {
            match prefix.kind() {
                Prefix::Disk(_) => {
                    wide.splice(..0, r"\\?\".encode_utf16());
                }
                Prefix::UNC(..) => {
                    wide.splice(..2, r"\\?\UNC\".encode_utf16());
                }
                // 已有扩展前缀或设备命名空间不能重复加前缀。
                _ => {}
            }
        }
    }
    wide.push(0);
    Ok(wide)
}

#[cfg(windows)]
fn replace_file(source: &Path, target: &Path) -> Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    let source = move_path(source)?;
    let target = move_path(target)?;
    // SAFETY: 两个 UTF-16 路径均以唯一的 NUL 结尾，缓冲区在调用返回前有效。
    if unsafe {
        MoveFileExW(
            source.as_ptr(),
            target.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(not(windows))]
fn replace_file(source: &Path, target: &Path) -> Result<()> {
    Ok(fs::rename(source, target)?)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{os::windows::ffi::OsStrExt, path::PathBuf};

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scratch() -> Scratch {
        let root = std::env::temp_dir().join(crate::run_store::unique_id());
        fs::create_dir(&root).unwrap();
        Scratch(root)
    }

    #[test]
    fn long_unicode_path_creates_and_replaces_without_leaving_temporary_files() {
        let root = scratch();
        let mut dir = root.0.clone();
        while dir.as_os_str().encode_wide().count() < 300 {
            dir.push("中文工程 残差监测与方案对比");
        }
        let file = dir.join("历史记录.json");
        atomic_write(&file, b"first").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"first");
        atomic_write(&file, b"second").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"second");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    }

    #[test]
    fn temporary_path_can_be_longer_than_the_short_destination() {
        let root = scratch();
        let n = root.0.as_os_str().encode_wide().count();
        let dir = root.0.join("a".repeat(231usize.saturating_sub(n)));
        let file = dir.join("a");
        atomic_write(&file, b"saved").unwrap();
        assert_eq!(fs::read(file).unwrap(), b"saved");
    }

    #[test]
    fn move_path_qualifies_unc_once_and_rejects_internal_nul() {
        let tail = "目录\\".repeat(100);
        let unc = format!(r"\\server\share\{tail}a.json");
        let verbatim = format!(r"\\?\UNC\server\share\{tail}a.json");
        let expected: Vec<_> = verbatim.encode_utf16().chain([0]).collect();
        assert_eq!(move_path(Path::new(&unc)).unwrap(), expected);
        assert_eq!(move_path(Path::new(&verbatim)).unwrap(), expected);
        assert!(move_path(Path::new("saved\0other")).is_err());
    }

    #[test]
    fn failed_replacement_preserves_destination_and_removes_own_temp() {
        let root = scratch();
        let dir = root.0.join("keep");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("marker"), b"unchanged").unwrap();
        assert!(atomic_write(&dir, b"not a directory").is_err());
        assert_eq!(fs::read(dir.join("marker")).unwrap(), b"unchanged");
        assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
    }
}
