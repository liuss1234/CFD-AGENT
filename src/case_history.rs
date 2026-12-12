//! 历史案例归档与删除：归档仅更新工作目录索引，删除仅允许已识别的直接子案例。
use crate::store::{HistoryItem, DIR_AGENT};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
};

const INDEX_FILE: &str = ".agent-history.json";
const LOCK_FILE: &str = ".agent-history.lock";

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Action {
    Archive,
    Restore,
    Delete,
}

pub(crate) struct Reply {
    pub result: Result<(), String>,
    pub detached: bool,
}

pub(crate) fn apply(target: &Target, action: Action) -> Result<()> {
    match action {
        Action::Archive => archive(target, true),
        Action::Restore => archive(target, false),
        Action::Delete => delete(target),
    }
}

#[cfg(test)]
#[path = "case_history_tests.rs"]
mod tests;

#[derive(Clone, Serialize, Deserialize)]
struct ArchivedCase {
    identity: String,
    archived_at: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct PendingDelete {
    identity: String,
    item: HistoryItem,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Catalog {
    archived: BTreeMap<String, ArchivedCase>,
    pending_delete: BTreeMap<String, PendingDelete>,
}

/// 选择时固定工作目录、案例路径及目录身份，确认期间被替换的目录不能继续删除。
#[derive(Clone)]
pub(crate) struct Target {
    workspace: PathBuf,
    pub item: HistoryItem,
    key: String,
    identity: String,
}

/// Windows 联接目录和符号链接均不作为可管理的案例入口。
pub(crate) fn plain_directory(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    true
}

fn identity(path: &Path) -> Result<String> {
    #[cfg(windows)]
    {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        };
        let file = OpenOptions::new()
            .read(true)
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        if info.dwFileAttributes & 0x400 != 0 {
            bail!("目录已变为重解析点，操作已停止");
        }
        // 文件 ID 避免 NTFS 同名目录重建时沿用创建时间导致误判为原案例。
        Ok(format!(
            "windows:{}:{}:{}:{}:{}",
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
            info.ftCreationTime.dwHighDateTime,
            info.ftCreationTime.dwLowDateTime
        ))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(path)?;
        Ok(format!("unix:{}:{}", meta.dev(), meta.ino()))
    }
}

fn key(path: &Path) -> Result<String> {
    Ok(path
        .file_name()
        .and_then(|name| name.to_str())
        .context("案例目录名无法表示为文本")?
        .into())
}

fn normal_index(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
        Ok(meta) => {
            if !meta.is_file() || meta.file_type().is_symlink() {
                bail!("历史索引不是普通文件：{}", path.display());
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    bail!("历史索引不能是链接或重解析点");
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn load(workspace: &Path) -> Result<Catalog> {
    let path = workspace.join(INDEX_FILE);
    normal_index(&path)?;
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .context("历史归档索引损坏，已停止案例管理，请保留索引后检查"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Catalog::default()),
        Err(error) => Err(error.into()),
    }
}

impl Catalog {
    pub fn is_archived(&self, path: &Path) -> bool {
        key(path)
            .ok()
            .and_then(|key| self.archived.get(&key))
            .is_some_and(|record| identity(path).ok().as_ref() == Some(&record.identity))
    }

    /// 删除被占用文件等错误打断时，保留残留案例的列表入口，重启后仍可重试。
    pub fn pending_item(&self, path: &Path) -> Option<HistoryItem> {
        let record = self.pending_delete.get(&key(path).ok()?)?;
        if identity(path).ok().as_ref() != Some(&record.identity) {
            return None;
        }
        let mut item = record.item.clone();
        item.dir = path.into();
        item.stage = "删除未完成".into();
        item.first_user = "清理尚未完成；原路径保留残留文件，可重试删除。".into();
        Some(item)
    }
}

fn checked_case(root: &Path, selected: &Path, catalog: &Catalog) -> Result<PathBuf> {
    if !plain_directory(selected) {
        bail!("案例不是普通目录，或属于链接/联接目录，不能执行归档或删除");
    }
    let selected = selected
        .canonicalize()
        .context("案例目录不存在或无法访问")?;
    // 递归删除前固定绝对目标：必须恰好是指定工作目录的直接子目录，拒绝根目录、祖先和外部目录。
    if selected.parent() != Some(root) || !selected.starts_with(root) {
        bail!("只能管理当前工作目录的直接子案例，不能操作工作目录本身或外部目录");
    }
    if !plain_directory(&selected.join(DIR_AGENT)) && catalog.pending_item(&selected).is_none() {
        bail!("该目录没有有效的 00_agent 记录，不能当作历史案例删除");
    }
    Ok(selected)
}

impl Target {
    pub fn capture(workspace: &str, item: &HistoryItem) -> Result<Self> {
        if workspace.trim().is_empty() {
            bail!("工作目录为空，不能管理案例");
        }
        let root = Path::new(workspace.trim())
            .canonicalize()
            .context("工作目录不可访问")?;
        let catalog = load(&root)?;
        let path = checked_case(&root, &item.dir, &catalog)?;
        let mut item = item.clone();
        item.dir = path.clone();
        Ok(Self {
            workspace: root,
            key: key(&path)?,
            identity: identity(&path)?,
            item,
        })
    }

    fn validate(&self, catalog: &Catalog) -> Result<PathBuf> {
        if self.workspace.canonicalize()? != self.workspace {
            bail!("工作目录已改变，操作已取消");
        }
        let path = checked_case(&self.workspace, &self.item.dir, catalog)?;
        if identity(&path)? != self.identity {
            bail!("确认期间案例目录已被替换，请刷新后重新选择");
        }
        Ok(path)
    }
}

/// 操作系统级锁随文件句柄关闭而释放，进程异常退出不会留下永久锁死的标记。
fn catalog_lock(root: &Path) -> Result<File> {
    exclusive_lock(&root.join(LOCK_FILE))
}

pub(crate) fn exclusive_lock(path: &Path) -> Result<File> {
    normal_index(path)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options
        .open(path)
        .context("其他程序正在管理该工作目录，或目录不可写，请稍后重试")?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            bail!("其他程序正在管理该工作目录，请稍后重试");
        }
    }
    Ok(file)
}

fn save(root: &Path, catalog: &Catalog) -> Result<()> {
    let path = root.join(INDEX_FILE);
    normal_index(&path)?;
    crate::run_store::write_json(&path, &serde_json::to_value(catalog)?)
}

/// 仅改工作目录索引，案例内的原始文件、目录位置和会话记录均保留。
pub(crate) fn archive(target: &Target, archived: bool) -> Result<()> {
    let _lock = catalog_lock(&target.workspace)?;
    let mut catalog = load(&target.workspace)?;
    target.validate(&catalog)?;
    if archived {
        catalog.archived.insert(
            target.key.clone(),
            ArchivedCase {
                identity: target.identity.clone(),
                archived_at: crate::store::now_text(),
            },
        );
    } else {
        catalog.archived.remove(&target.key);
    }
    save(&target.workspace, &catalog)
}

/// 永久删除整个已确认案例；标准库不跟随内部符号链接，仅清理链接本身。
pub(crate) fn delete(target: &Target) -> Result<()> {
    let _lock = catalog_lock(&target.workspace)?;
    let mut catalog = load(&target.workspace)?;
    let path = target.validate(&catalog)?;
    catalog.pending_delete.insert(
        target.key.clone(),
        PendingDelete {
            identity: target.identity.clone(),
            item: target.item.clone(),
        },
    );
    save(&target.workspace, &catalog).context("无法记录删除状态，未删除案例文件")?;
    // path 已解析并验证为当前 workspace 下的直接子案例，不拼接 shell 删除命令。
    std::fs::remove_dir_all(&path).with_context(|| {
        format!(
            "删除未完成：{}。部分文件可能已删除；残留目录保留原路径，请关闭占用程序后重试。",
            path.display()
        )
    })?;
    catalog.pending_delete.remove(&target.key);
    catalog.archived.remove(&target.key);
    save(&target.workspace, &catalog).context("案例目录已删除，但历史索引更新失败，请刷新后检查")
}

pub(crate) fn same_case(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => {
            #[cfg(windows)]
            {
                a.to_string_lossy()
                    .trim_start_matches(r"\\?\")
                    .eq_ignore_ascii_case(b.to_string_lossy().trim_start_matches(r"\\?\"))
            }
            #[cfg(not(windows))]
            {
                a == b
            }
        }
    }
}

/// 仅用于确认窗口显示；实际文件操作仍使用经过校验的 canonical 路径。
pub(crate) fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}");
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return rest.into();
        }
    }
    text.into()
}
