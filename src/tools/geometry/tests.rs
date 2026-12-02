//! 随领域实现迁移的原有回归测试，保留原始断言。

use super::*;
use crate::config::{Config};
use crate::workflow::{Workflow};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool};
use std::sync::{Arc};
use crate::tools::{execute, ToolEv, DIR_GEOMETRY, ToolCtx};

/// 0 字节文件与空目录都不算有效几何产物
#[test]
fn geometry_artifact_ignores_empty_files() {
    let dir = std::env::temp_dir().join(format!("qfa-geo-art-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    assert!(geometry_artifact(&dir).is_none());
    std::fs::write(dir.join("part.step"), b"").unwrap();
    assert!(geometry_artifact(&dir).is_none(), "0 字节不能算产物");
    std::fs::write(dir.join("part.step"), b"ISO-10303-21;").unwrap();
    let got = geometry_artifact(&dir).unwrap();
    assert_eq!(got.0, "part.step");
    assert!(got.1 > 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 脚本退出码 0 但没有几何产物：不能标记几何完成
#[test]
fn run_geometry_without_artifact_is_failure() {
    // 独立工作区，避免与其他用例共享 qfa-tools-<pid> 目录
    let dir = std::env::temp_dir().join(format!("qfa-geo-none-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = Config::default();
    cfg.workspace = dir.to_string_lossy().to_string();
    let mut wf = Workflow::default();
    wf.reset(dir.to_string_lossy().to_string());
    let cancel = Arc::new(AtomicBool::new(false));
    let exe =
        std::env::var("COMSPEC").unwrap_or_else(|_| "C:\\Windows\\System32\\cmd.exe".into());
    if !Path::new(&exe).exists() {
        return; // 非 Windows 环境跳过
    }
    cfg.geometry.exe = exe;
    cfg.geometry.args_template = "\"{exe}\" /c exit 0".into();
    let root = if wf.case_dir.trim().is_empty() {
        PathBuf::from(cfg.workspace.trim())
    } else {
        PathBuf::from(wf.case_dir.trim())
    };
    std::fs::create_dir_all(root.join(DIR_GEOMETRY)).unwrap();
    std::fs::write(root.join(DIR_GEOMETRY).join("geo.py"), b"# mock").unwrap();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute(
        "run_geometry",
        r#"{"script":"01_geometry/geo.py"}"#,
        &mut ctx,
    );
    assert!(!out.ok);
    assert!(
        out.content.contains("本次未生成"),
        "应说明缺少产物，实际：{}",
        out.content
    );
    assert!(!ctx.wf.geometry_done, "无产物时不能标记几何完成");
}

/// 仅有旧 STEP，脚本不生成新文件时不能完成几何。
#[test]
fn run_geometry_rejects_stale_step() {
    let dir = std::env::temp_dir().join(format!("qfa-geo-step-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = Config::default();
    cfg.workspace = dir.to_string_lossy().to_string();
    let mut wf = Workflow::default();
    wf.reset(dir.to_string_lossy().to_string());
    let cancel = Arc::new(AtomicBool::new(false));
    let exe =
        std::env::var("COMSPEC").unwrap_or_else(|_| "C:\\Windows\\System32\\cmd.exe".into());
    if !Path::new(&exe).exists() {
        return;
    }
    cfg.geometry.exe = exe;
    cfg.geometry.args_template = "\"{exe}\" /c exit 0".into();
    let root = if wf.case_dir.trim().is_empty() {
        PathBuf::from(cfg.workspace.trim())
    } else {
        PathBuf::from(wf.case_dir.trim())
    };
    std::fs::create_dir_all(root.join(DIR_GEOMETRY)).unwrap();
    std::fs::write(root.join(DIR_GEOMETRY).join("geo.py"), b"# mock").unwrap();
    std::fs::write(root.join(DIR_GEOMETRY).join("part.step"), b"ISO-10303-21;").unwrap();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute(
        "run_geometry",
        r#"{"script":"01_geometry/geo.py"}"#,
        &mut ctx,
    );
    assert!(!out.ok, "实际：{}", out.content);
    assert!(out.content.contains("本次未生成"), "实际：{}", out.content);
    assert!(!ctx.wf.geometry_done);
}
