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
fn markdown_is_not_a_python_entry_point() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    cfg.exec_scope = ExecScope::Case;
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    let out = execute("run_command", r#"{"program":"python","args":["guide.MD"]}"#, &mut ctx);
    assert!(!out.ok && out.content.contains("read_file"), "{}", out.content);
    assert!(ctx.wf.steps.is_empty());
}

#[test]
fn qflux_live_cancelled_external_command_does_not_start() {
    let (mut cfg,mut wf,cancel) = ctx_setup();
    let marker = PathBuf::from(&cfg.workspace).join(format!("must-not-run-{}", crate::run_store::unique_id()));
    // 受限模式禁止解释器内联代码（-c / -m），这里改用磁盘脚本保持原测试意图：
    // 取消信号必须在子进程启动前生效。
    let script = PathBuf::from(&cfg.workspace).join("must_not_run.py");
    std::fs::write(
        &script,
        format!(
            "from pathlib import Path\nPath({:?}).write_text('unexpected')\n",
            marker.to_string_lossy()
        ),
    )
    .unwrap();
    cancel.store(true, Ordering::SeqCst);
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx { cfg:&mut cfg,wf:&mut wf,cancel:&cancel,emit:&mut emit };
    let command = json!({"program":"python","args":[script.to_string_lossy()]});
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

/// 守卫需覆盖 TenFong 实际发布的 TF-QFLUX.exe；注释、字符串与路径里的
/// 接口名不得再造成误拦，真实内联调用仍必须拦截。
#[test]
fn qflux_live_guard_matches_renamed_host_and_ignores_notes_and_paths() {
    let cfg = Config::default();
    let root = std::env::temp_dir().join(format!("qflux-live-noise-{}", crate::run_store::unique_id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("notes.py"),
        "# 这里只是说明 pyqflux 的用法\nprint('pyqflux')\nimport gmsh\n",
    )
    .unwrap();
    // 改名后的宿主程序必须拦截
    assert!(guard_live_qflux_command("TF-QFLUX.exe", &[], Some(&root), &cfg).is_err());
    // 注释、字符串与含 pyqflux 的路径/文件名不再误拦
    assert!(guard_live_qflux_command("python", &["notes.py".into()], Some(&root), &cfg).is_ok());
    assert!(guard_live_qflux_command(
        "python",
        &[root.join("pyqflux_file.bat").to_string_lossy().into()],
        Some(&root),
        &cfg,
    )
    .is_ok());
    // 真实内联调用仍要拦截
    assert!(guard_live_qflux_command(
        "python",
        &["-c".into(), "from pyqflux import qxapp".into()],
        Some(&root),
        &cfg,
    )
    .is_err());
    std::fs::remove_file(root.join("notes.py")).unwrap();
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

/// 全局完全访问模式放行 PowerShell / cmd 等命令解释器；受限模式仍拒绝
#[test]
fn whitelist_allows_shells_only_in_global_scope() {
    let (mut cfg, _wf, _cancel) = ctx_setup();
    cfg.exec_scope = ExecScope::Case;
    assert!(!is_allowed_program("powershell", &cfg));
    assert!(!is_allowed_program("pwsh", &cfg));
    assert!(!is_allowed_program("cmd", &cfg));

    cfg.exec_scope = ExecScope::Global;
    assert!(is_allowed_program("powershell", &cfg));
    assert!(is_allowed_program("pwsh", &cfg));
    assert!(is_allowed_program("cmd", &cfg));
    // 绝对路径同样放行（Windows 自带 PowerShell）
    assert!(is_allowed_program(
        "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
        &cfg
    ));
    // 命令解释器之外的系统工具在全局模式下仍拒绝
    assert!(!is_allowed_program("regedit", &cfg));
    assert!(!is_allowed_program("notepad", &cfg));
}

/// 放行 shell 的同时，破坏性 PowerShell 命令仍被危险命令拦截
#[test]
fn shell_dangerous_commands_still_blocked() {
    let (mut cfg, _wf, _cancel) = ctx_setup();
    cfg.exec_scope = ExecScope::Global;
    assert!(is_dangerous(
        "powershell",
        &json!(["-Command", "Stop-Computer"])
    ));
    assert!(is_dangerous(
        "powershell",
        &json!(["-Command", "Format-Volume -DriveLetter D"])
    ));
    assert!(!is_dangerous(
        "powershell",
        &json!(["-Command", "Get-ChildItem"])
    ));
}

/// 求解入口识别：配置的 qcore、QSolver、mpiexec 包裹的求解器与 qflux_runs 脚本都算求解。
/// 这些命令在 run_command 中必须先过统一预检闸门，不能被白名单绕过。
#[test]
fn solver_entry_detection_covers_configured_and_wrapped_solvers() {
    let (mut cfg, _wf, _cancel) = ctx_setup();
    cfg.qflux.qcore = "qcore.exe".into();
    assert!(looks_like_solver("qcore.exe", &[], &cfg));
    assert!(looks_like_solver("QSolver.exe", &[], &cfg));
    assert!(looks_like_solver(
        "mpiexec",
        &["-n".into(), "4".into(), "qcore.exe".into()],
        &cfg
    ));
    assert!(looks_like_solver(
        "python",
        &["03_project/qflux_runs/run.py".into()],
        &cfg
    ));
    assert!(!looks_like_solver("python", &["02_mesh/mesh.py".into()], &cfg));
    assert!(!looks_like_solver("gmsh", &["02_mesh/mesh.geo".into()], &cfg));
}

/// PowerShell 的 -EncodedCommand 及 -enc/-ec/-e/-en/-enco 缩写都按 UTF-16LE 解码后再识别。
#[test]
fn powershell_encoded_command_variants_are_decoded() {
    let (cfg, _wf, _cancel) = ctx_setup();
    // base64(UTF-16LE("qcore -p"))
    let payload = "cQBjAG8AcgBlACAALQBwAA==";
    for flag in ["-EncodedCommand", "-enc", "-enco", "-en", "-ec", "-e"] {
        assert!(
            looks_like_solver("powershell", &[flag.into(), payload.into()], &cfg),
            "缩写 {flag} 未解码"
        );
    }
}

/// S2-01：UTF-16LE/BE 脚本（含/不含 BOM）也要识别求解入口，UTF-8 正常脚本不误报。
#[test]
fn utf16_solver_scripts_are_detected() {
    let (cfg, _wf, _cancel) = ctx_setup();
    let dir = std::env::temp_dir().join(format!("qfa-solver-u16-{}", crate::run_store::unique_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = "from qfxPyApi import qxcmd\nqxcmd.ICmdRun()\n";
    for (name, little, bom) in [
        ("le-bom.py", true, true),
        ("be-bom.py", false, true),
        ("le.py", true, false),
        ("be.py", false, false),
    ] {
        let mut bytes = Vec::new();
        if bom {
            bytes.extend_from_slice(if little { &[0xFF, 0xFE] } else { &[0xFE, 0xFF] });
        }
        for unit in source.encode_utf16() {
            bytes.extend_from_slice(&if little { unit.to_le_bytes() } else { unit.to_be_bytes() });
        }
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        assert!(
            looks_like_solver("python", &[path.to_string_lossy().to_string()], &cfg),
            "{name} 未识别"
        );
    }
    // 普通 UTF-8 网格脚本不得误判为求解入口。
    let mesh = dir.join("mesh.py");
    std::fs::write(&mesh, "import gmsh\ngmsh.initialize()\n").unwrap();
    assert!(!looks_like_solver("python", &[mesh.to_string_lossy().to_string()], &cfg));
    // 10/10 UTF-8 常见样本不得误报。
    let samples = [
        "import gmsh\ngmsh.initialize()\n",
        "import FreeCAD\nFreeCAD.newDocument()\n",
        "print('postprocess residual curve')\n",
        "mesh_file = 'mesh.msh'\n",
        "run_geometry.py --input step\n",
        "import numpy as np\nnp.zeros(3)\n",
        "QFLUX 使用说明：后处理在 GUI 中完成\n",
        "batch = ['case-a', 'case-b']\n",
        "def solve_placeholder():\n    return None\n",
        "# qflux 前处理脚本（非求解入口）\nprint('ok')\n",
    ];
    for (index, content) in samples.iter().enumerate() {
        let path = dir.join(format!("plain-{index}.py"));
        std::fs::write(&path, content).unwrap();
        assert!(
            !looks_like_solver("python", &[path.to_string_lossy().to_string()], &cfg),
            "UTF-8 正常脚本误报：{content}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// 离线/全局目录下的脚本与 shell 包裹也不能绕过：按脚本正文与内联命令识别。
#[test]
fn solver_entry_detection_covers_offline_scripts_and_shell_wrappers() {
    let dir = std::env::temp_dir().join(format!("qfa-solver-detect-{}", crate::run_store::unique_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let solve = dir.join("custom_solve.py");
    std::fs::write(&solve, "from qfxPyApi import qxcmd\nqxcmd.ICmdRun()\n").unwrap();
    let mesh = dir.join("mesh_only.py");
    std::fs::write(&mesh, "import gmsh\ngmsh.initialize()\n").unwrap();
    let (mut cfg, _wf, _cancel) = ctx_setup();
    cfg.exec_scope = ExecScope::Global;
    cfg.workspace = dir.to_string_lossy().to_string();
    assert!(looks_like_solver("python", &[solve.to_string_lossy().into()], &cfg));
    assert!(!looks_like_solver("python", &[mesh.to_string_lossy().into()], &cfg));
    assert!(looks_like_solver(
        "bash",
        &["-c".into(), "mpiexec -n 4 /opt/qflux/bin/qcore case.qfx".into()],
        &cfg
    ));
    assert!(looks_like_solver(
        "python",
        &["-c".into(), "from qfxPyApi import qxcmd".into()],
        &cfg
    ));
    let _ = std::fs::remove_dir_all(dir);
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
    // 策略拒绝不是执行失败：阶段标签保持原样，不能显示「已失败」
    assert_ne!(
        wf.stage,
        crate::workflow::Stage::Failed,
        "策略拒绝不应把工作流阶段置为已失败"
    );
}

/// 实时模式拦截独立 QFLUX：标记为策略拒绝，且不污染阶段与「最近失败」
#[test]
fn live_mode_reject_is_policy_and_keeps_stage() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    cfg.qflux.live_gui = true;
    let error = guard_live_qflux_command(
        "TF-QFLUX.exe",
        &["--lc".to_string()],
        None,
        &cfg,
    )
    .unwrap_err();
    assert!(
        is_policy_reject(&error),
        "实时模式拦截应标记为策略拒绝：{error:#}"
    );

    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute(
        "run_command",
        r#"{"program":"TF-QFLUX.exe","args":["--lc"]}"#,
        &mut ctx,
    );
    assert!(!out.ok);
    // 白名单在实时路由之前，测试环境没有真实安装目录，这里只验证「策略拒绝」的共性行为
    assert!(out.content.contains("执行失败"), "{}", out.content);
    assert_ne!(
        wf.stage,
        crate::workflow::Stage::Failed,
        "策略拒绝不应把工作流阶段置为已失败"
    );
    assert!(
        wf.failed_stage.is_none(),
        "策略拒绝不应写入失败阶段：{:?}",
        wf.failed_stage
    );
}

/// 受限模式禁止解释器内联代码，堵住 `python -c` 同时绕过白名单与路径沙箱的路径
#[test]
fn restricted_mode_rejects_inline_interpreter_code() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    for args in [
        json!(["-c", "print(1)"]),
        json!(["-cprint(1)"]),
        json!(["-m", "pip"]),
    ] {
        let command = json!({"program":"python","args":args});
        let out = execute("run_command", &command.to_string(), &mut ctx);
        assert!(!out.ok, "应拒绝：{}", out.content);
        assert!(
            out.content.contains("内联代码"),
            "拒绝信息应说明原因，实际：{}",
            out.content
        );
    }
    // 全局模式是用户显式选择的完全访问，保留原语义（不因内联代码被拦）
    ctx.cfg.exec_scope = ExecScope::Global;
    let command = json!({"program":"python","args":["-c","print(1)"]});
    let out = execute("run_command", &command.to_string(), &mut ctx);
    assert!(
        !out.content.contains("内联代码"),
        "全局模式不应触发内联代码拦截：{}",
        out.content
    );
}

/// r4：相对路径脚本按 cwd 解析；PowerShell -EncodedCommand 也要还原后识别求解器。
#[test]
fn solver_detection_resolves_relative_cwd_and_encoded_powershell() {
    let dir = std::env::temp_dir().join(format!("qfa-solver-cwd-{}", crate::run_store::unique_id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("wrap.py"), "from qfxPyApi import qxcmd\nqxcmd.ICmdRun()\n").unwrap();
    let (cfg, _wf, _cancel) = ctx_setup();
    assert!(looks_like_solver_in("python", &["wrap.py".into()], &cfg, Some(&dir)));
    assert!(!looks_like_solver_in("python", &["wrap.py".into()], &cfg, None));
    let encoded = "bQBwAGkAZQB4AGUAYwAgAC0AbgAgADQAIABxAGMAbwByAGUAIABjAGEAcwBlAC4AcQBmAHgA";
    assert!(looks_like_solver_in(
        "powershell",
        &["-EncodedCommand".into(), encoded.into()],
        &cfg,
        None
    ));
    let _ = std::fs::remove_dir_all(dir);
}

/// 按真实设置脚本的特征检查路由：准备和回读不启动计算；混合脚本不能借准备步骤漏检。
#[test]
fn offline_setup_is_not_solve_but_launch_still_requires_precheck() {
    let (mut cfg, _wf, _cancel) = ctx_setup();
    let dir = std::env::temp_dir().join(format!("qfa setup {}", crate::run_store::unique_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("duct setup.py");
    let prep = "from qfxPyApi import qxcmd\nqxcmd.ICmdOpenCase(op)\nqxcmd.ICmdSaveCase(save)\n";
    std::fs::write(&script, prep).unwrap();
    let args = ["duct setup.py".to_owned()];
    assert!(!looks_like_solver_in("python", &args, &cfg, Some(&dir)));
    assert!(!looks_like_solver("python", &["-c".into(), prep.into()], &cfg));
    cfg.qflux.live_gui = true;
    assert!(guard_live_qflux_command("python", &args, Some(&dir), &cfg).is_err());
    for api in ["ICmdRun", "ICmdStartQSolver", "ICmdStartSolver"] {
        let mixed = format!("{prep}qxcmd.{api}()\n");
        std::fs::write(&script, &mixed).unwrap();
        assert!(looks_like_solver_in("python", &args, &cfg, Some(&dir)), "{api}");
        assert!(looks_like_solver("python", &["-c".into(), mixed], &cfg), "{api}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// 圆管实测：读取安装目录的网格依赖时不应要求已有求解设置。
#[test]
fn mesh_dependency_probe_is_not_a_solver_submission() {
    let probe = r#"root = r"C:\Program Files\TenFong\TF-QFLUX"
print(glob.glob(root + "/*cgns*"))"#.to_ascii_lowercase();
    assert!(!requests_solve(&probe));
    assert!(!requests_solve("directory = 'c:/apps/tf-qflux/core'"));
    assert!(requests_solve("launch(\"c:/apps/tf-qflux\")"));
    for cmd in ["tf-qflux", "tf-qflux.exe", "qcore", "qsolver", "qxcmd.icmdstartsolver(true, 1)", "import qfxpyapi"] {
        assert!(requests_solve(&format!("{probe}\n{cmd}")), "{cmd}");
    }
}

/// 内置导出器只做 MSH → CGNS；不能误触发求解预检或独立 QFLUX API 限制。
#[test]
fn packaged_hex_export_is_preprocessing_in_live_mode() {
    let mut cfg = Config::default();
    cfg.qflux.live_gui = true;
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let script = root.join("assets/skills/freecad-gmsh-qflux/scripts/export_hex_cgns.py");
    assert!(script.is_file());
    let args = vec![
        script.to_string_lossy().to_string(), "02_mesh/pipe.msh".into(),
        "--units".into(), "m".into(), "--freecad-bin".into(), "FreeCAD 1.1/bin".into(),
    ];
    guard_live_qflux_command("python", &args, Some(root), &cfg).unwrap();
    assert!(!looks_like_solver_in("python", &args, &cfg, Some(root)));
}

#[test]
fn model_cannot_submit_star_even_if_a_program_is_whitelisted() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    cfg.extra_programs.push("starccm+".into());
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    for args in [json!({"program":"starccm+","args":["-version"]}),
                 json!({"program":"missing-cli","args":["--STAR-RUN"]}),
                 json!({"program":"missing-cli","args":["--star-fan-run"]}),
                 json!({"program":"missing-cli","args":["--flow","run"]})] {
        let err = tool_run_command(&args, &mut ctx).unwrap_err();
        assert!(err.to_string().contains("工作台确认"));
    }
}
