//! 共享路径边界及真实路径解析；私有辅助函数留在路径领域。

use crate::config::{Config};
use anyhow::{bail, Result};
use std::path::{Component, Path, PathBuf};
use crate::tools::{ToolCtx};

pub(in crate::tools) fn case_root(ctx: &ToolCtx) -> PathBuf {
    if !ctx.wf.case_dir.trim().is_empty() {
        PathBuf::from(ctx.wf.case_dir.trim())
    } else if !ctx.cfg.workspace.trim().is_empty() {
        PathBuf::from(ctx.cfg.workspace.trim())
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }
}

/// 解析并校验路径，只允许工作目录/案例目录/软件安装目录内。
/// 校验前先解析真实路径，覆盖符号链接与 Windows junction 造成的越界。
pub(in crate::tools) fn resolve_path(ctx: &ToolCtx, p: &str) -> Result<PathBuf> {
    let raw = PathBuf::from(p);
    let base = case_root(ctx);
    let joined = if raw.is_absolute() {
        raw
    } else {
        base.join(raw)
    };
    let norm = real_path(&joined);
    let mut allowed: Vec<PathBuf> = Vec::new();
    if !ctx.cfg.workspace.trim().is_empty() {
        allowed.push(real_path(Path::new(ctx.cfg.workspace.trim())));
    }
    if !ctx.wf.case_dir.trim().is_empty() {
        allowed.push(real_path(Path::new(ctx.wf.case_dir.trim())));
    }
    // 软件安装目录：允许读取 QFLUX、几何/网格工具与技能目录
    allowed.extend(installed_dirs(ctx.cfg));
    if allowed.is_empty() || allowed.iter().any(|r| norm.starts_with(r)) {
        Ok(norm)
    } else {
        bail!(
            "路径超出允许范围（仅限案例目录与软件安装目录）：{}",
            norm.display()
        )
    }
}

/// 解析真实路径：存在的路径直接规范化（解开符号链接/junction），
/// 不存在的路径则规范化最近的已存在父目录后再拼接剩余部分。
pub(in crate::tools) fn real_path(p: &Path) -> PathBuf {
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
