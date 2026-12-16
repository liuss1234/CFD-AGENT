//! 共享路径边界及真实路径解析；私有辅助函数留在路径领域。

use crate::config::{Config};
use anyhow::{bail, Result};
use std::path::{Component, Path, PathBuf};
use crate::tools::{ToolCtx};

pub(crate) fn case_root(ctx: &ToolCtx) -> PathBuf {
    if !ctx.wf.case_dir.trim().is_empty() {
        PathBuf::from(ctx.wf.case_dir.trim())
    } else if !ctx.cfg.workspace.trim().is_empty() {
        PathBuf::from(ctx.cfg.workspace.trim())
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }
}

/// 解析并校验路径。
///
/// - 受限模式（默认）：只允许案例目录与软件安装目录内；
/// - 全局模式：完全访问所有目录。
///
/// 校验前先解析真实路径，覆盖符号链接与 Windows junction 造成的越界。
pub(crate) fn resolve_path(ctx: &ToolCtx, p: &str) -> Result<PathBuf> {
    let raw = PathBuf::from(p);
    let base = case_root(ctx);
    let joined = if raw.is_absolute() {
        raw
    } else {
        base.join(raw)
    };
    let norm = real_path(&joined);
    // 全局模式：用户显式选择完全访问，不再限制目录
    if ctx.cfg.exec_scope.unrestricted() {
        return Ok(norm);
    }
    let mut allowed: Vec<PathBuf> = Vec::new();
    if !ctx.cfg.workspace.trim().is_empty() {
        allowed.push(real_path(Path::new(ctx.cfg.workspace.trim())));
    }
    if !ctx.wf.case_dir.trim().is_empty() {
        allowed.push(real_path(Path::new(ctx.wf.case_dir.trim())));
    }
    // 软件安装目录：允许读取 QFLUX、几何/网格工具与技能目录
    allowed.extend(installed_dirs(ctx.cfg));
    if allowed.is_empty() {
        bail!(
            "没有可用的允许目录（工作区与案例目录均为空），已拒绝路径访问：{}",
            norm.display()
        );
    }
    if within_allowed(&allowed, &norm) {
        Ok(norm)
    } else {
        bail!(
            "路径超出允许范围（仅限案例目录与软件安装目录）：{}",
            norm.display()
        )
    }
}

/// 白名单判定：空清单一律拒绝，避免 fail-open 静默失去沙箱。
fn within_allowed(allowed: &[PathBuf], path: &Path) -> bool {
    !allowed.is_empty() && allowed.iter().any(|root| path.starts_with(root))
}

/// 写路径：在 [`resolve_path`] 基础上排除「模型只读」的目录。
///
/// 技能正文会进入系统提示词，软件安装目录承载外部可执行文件；
/// 允许模型写入这两类目录，等于允许它改写自身行为准则或替换被调度的程序。
pub(crate) fn resolve_write_path(ctx: &ToolCtx, p: &str) -> Result<PathBuf> {
    let path = resolve_path(ctx, p)?;
    // 人工重跑申请是端内控制状态：只允许界面写，任何权限模式都不接受模型写入。
    if path.starts_with(crate::diagnosis::control_dir())
        || path.file_name().is_some_and(|name| name == "rerun-request.json")
    {
        bail!("重跑申请只能由界面「预检与证据」卡片写入，模型不能修改或伪造");
    }
    // 全局模式是用户显式选择的完全访问，保持原语义。
    if ctx.cfg.exec_scope.unrestricted() {
        return Ok(path);
    }
    // 工作区/案例目录优先：用户可能把工作区设在安装目录内部，此时仍允许写入。
    for dir in [ctx.cfg.workspace.trim(), ctx.wf.case_dir.trim()] {
        if !dir.is_empty() && path.starts_with(real_path(Path::new(dir))) {
            return Ok(path);
        }
    }
    if installed_dirs(ctx.cfg).iter().any(|dir| path.starts_with(dir)) {
        bail!(
            "该目录只允许读取，不能写入：{}。写脚本请放到案例目录（01_geometry/、02_mesh/ 等）。",
            path.display()
        );
    }
    Ok(path)
}

/// 解析案例内路径并强制包含关系：用于必须留在案例内的控制输入（如扫描基准设置）。
pub(crate) fn resolve_case_path(root: &Path, p: &str) -> Result<PathBuf> {
    let raw = PathBuf::from(p);
    let joined = if raw.is_absolute() { raw } else { root.join(raw) };
    let norm = real_path(&joined);
    let base = real_path(root);
    if !norm.starts_with(&base) {
        bail!("路径越界：只允许案例目录内文件：{}", norm.display());
    }
    Ok(norm)
}

/// 解析真实路径：存在的路径直接规范化（解开符号链接/junction），
/// 不存在的路径则规范化最近的已存在父目录后再拼接剩余部分。
pub(crate) fn real_path(p: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(p) {
        return strip_verbatim(real);
    }
    let mut cur = p.to_path_buf();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    loop {
        let Some(parent) = cur.parent() else {
            return normalize(p);
        };
        if let Some(name) = cur.file_name() {
            rest.push(name.to_os_string());
        }
        if let Ok(real) = std::fs::canonicalize(parent) {
            let mut out = strip_verbatim(real);
            for n in rest.iter().rev() {
                out.push(n);
            }
            return normalize(&out);
        }
        if parent.as_os_str().is_empty() {
            return normalize(p);
        }
        cur = parent.to_path_buf();
    }
}

/// Windows canonicalize 会返回 `\\?\C:\...` 形式的 UNC 前缀，比较前需要去掉
fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p
    }
}

/// 软件安装目录清单（QFLUX 根目录、几何/网格程序所在目录、技能目录）
pub(in crate::tools) fn installed_dirs(cfg: &Config) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push_dir = |p: &str| {
        let t = p.trim();
        if t.is_empty() {
            return;
        }
        let pb = PathBuf::from(t);
        // 只填了程序名（走 PATH 查找）时没有安装目录可放行
        if !pb.is_absolute() {
            return;
        }
        let dir = if pb.is_dir() {
            pb
        } else {
            match pb.parent() {
                Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
                _ => return,
            }
        };
        out.push(real_path(&dir));
    };
    push_dir(&cfg.qflux.root);
    push_dir(&cfg.geometry.exe);
    push_dir(&cfg.mesh.exe);
    push_dir(&crate::skill::skills_root().to_string_lossy());
    out
}

/// 词法归一化：处理 . 与 ..，不要求路径已存在
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests;
