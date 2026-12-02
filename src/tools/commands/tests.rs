//! 随领域实现迁移的原有回归测试，保留原始断言。

use super::*;
use crate::config::{Config, ExecScope};
use crate::workflow::Workflow;
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use crate::tools::{execute, ToolEv, ToolCtx};
use crate::tools::context::ctx_setup;

/// 执行目录范围：全局固定在案例根目录，工作目录跟随当前案例
#[test]
fn exec_scope_switches_between_workspace_and_case() {
    let root = std::env::temp_dir().join(format!("qfa-exec-{}", std::process::id()));
    let case = root.join("case-a");
    std::fs::create_dir_all(&case).unwrap();
    let mut cfg = Config::default();
    cfg.workspace = root.to_string_lossy().to_string();
    let mut wf = Workflow::default();
    wf.reset(case.to_string_lossy().to_string());
    let cancel = Arc::new(AtomicBool::new(false));
    let mut emit = |_event: ToolEv| {};
    let ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };

    ctx.cfg.exec_scope = ExecScope::Case;
    assert_eq!(exec_root(&ctx), case);
    ctx.cfg.exec_scope = ExecScope::Global;
    assert_eq!(exec_root(&ctx), root);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn qflux_live_cancelled_external_command_does_not_start() {
    let (mut cfg,mut wf,cancel) = ctx_setup();
    let marker = PathBuf::from(&cfg.workspace).join(format!("must-not-run-{}", crate::run_store::unique_id()));
    cancel.store(true, Ordering::SeqCst);
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx { cfg:&mut cfg,wf:&mut wf,cancel:&cancel,emit:&mut emit };
    let command = json!({"program":"python","args":["-c",format!("from pathlib import Path; Path({:?}).write_text('unexpected')",marker.to_string_lossy())]});
    let out = execute("run_command", &command.to_string(), &mut ctx);
    assert!(!out.ok && out.content.contains("取消"));
    assert!(!marker.exists());
}

#[test]
fn qflux_live_guard_blocks_background_routes_and_preserves_mesh_scripts() {
    let mut cfg = Config::default();
    let root = std::env::temp_dir().join(format!("qflux-live-routing-{}", crate::run_store::unique_id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("api_helper.py"), "from qfxPyApi import qxcmd\n").unwrap();
    std::fs::write(root.join("wrapper.py"), "import api_helper\n").unwrap();
    std::fs::write(root.join("mesh.py"), "import gmsh\nprint('mesh export')\n").unwrap();
    assert!(guard_live_qflux_command("pyQFlux.exe", &[], Some(&root), &cfg).is_err());
    assert!(guard_live_qflux_command("python", &["-c".into(), "from qfxPyApi import qxapp".into()], Some(&root), &cfg).is_err());
    assert!(guard_live_qflux_command("python", &["wrapper.py".into()], Some(&root), &cfg).is_err());
    assert!(guard_live_qflux_command("python", &["mesh.py".into()], Some(&root), &cfg).is_ok());
    cfg.qflux.live_gui = false;
    assert!(guard_live_qflux_command("pyQFlux.exe", &["wrapper.py".into()], Some(&root), &cfg).is_ok());
    for file in ["api_helper.py", "wrapper.py", "mesh.py"] { std::fs::remove_file(root.join(file)).unwrap(); }
    std::fs::remove_dir(root).unwrap();
}

/// 程序名归一化：取最后一段、去引号、去 .exe、转小写
#[test]
fn program_basename_normalizes_paths() {
    assert_eq!(
        program_basename(r"D:\Program Files\FreeCAD 1.1\bin\gmsh.exe"),
        "gmsh"
    );
    assert_eq!(program_basename("GMSH.EXE"), "gmsh");
    assert_eq!(program_basename("\"C:\\tools\\freecadcmd\""), "freecadcmd");
    assert_eq!(program_basename("python3"), "python3");
}

/// 白名单：放行配置工具与解释器，拒绝 shell 与未声明程序
#[test]
fn whitelist_allows_configured_tools_and_denies_shell() {
    let (cfg, _wf, _cancel) = ctx_setup();
    assert!(is_allowed_program("gmsh", &cfg));
    assert!(is_allowed_program("FreeCADCmd", &cfg));
    assert!(is_allowed_program("python", &cfg));
    assert!(!is_allowed_program("cmd", &cfg));
    assert!(!is_allowed_program("powershell", &cfg));
    assert!(!is_allowed_program("regedit", &cfg));
    assert!(!is_allowed_program("notepad", &cfg));
}

/// extra_programs 可显式放行第三方工具
#[test]
fn whitelist_honors_extra_programs() {
    let (mut cfg, _wf, _cancel) = ctx_setup();
    cfg.extra_programs.push("my_tool".into());
    assert!(is_allowed_program("my_tool", &cfg));
    assert!(is_allowed_program("MY_TOOL.exe", &cfg));
}

/// run_command 对未列入白名单的程序返回可读拒绝，而不是执行
#[test]
fn run_command_blocks_unlisted_program() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute(
        "run_command",
        r#"{"program":"cmd","args":["/c","dir /s /b C:\\"]}"#,
        &mut ctx,
    );
    assert!(!out.ok);
    assert!(
        out.content.contains("不在允许清单"),
        "拒绝信息应说明原因，实际：{}",
        out.content
    );
}
