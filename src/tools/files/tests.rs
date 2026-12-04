//! 随领域实现迁移的原有回归测试，保留原始断言。

use super::*;
use std::path::PathBuf;
use crate::tools::{execute, ToolEv, DIR_GEOMETRY, DIR_MESH, DIR_PROJECT, DIR_RESULTS, CASE_SUBDIRS, ToolCtx};
use crate::tools::context::ctx_setup;

#[test]
fn write_and_read_within_workspace() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute(
        "write_file",
        r#"{"path":"geo.py","content":"print(1)"}"#,
        &mut ctx,
    );
    assert!(out.ok, "{}", out.content);
    let out = execute("read_file", r#"{"path":"geo.py"}"#, &mut ctx);
    assert!(out.ok);
    assert!(out.content.contains("print(1)"));
}

#[test]
fn rejects_escape_paths() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute(
        "write_file",
        r#"{"path":"../../evil.txt","content":"x"}"#,
        &mut ctx,
    );
    assert!(!out.ok);
}

#[test]
fn configure_skills_rejects_missing_entries_before_other_changes() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let before = cfg.qflux.root.clone();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx { cfg:&mut cfg,wf:&mut wf,cancel:&cancel,emit:&mut emit };
    let out = execute("configure", r#"{"enabled_skills":["missing-skill-qflux-preflight-test"],"qflux_path":"invalid-change"}"#, &mut ctx);
    assert!(!out.ok && out.content.contains("技能尚未安装"));
    assert_eq!(cfg.qflux.root, before);
    cfg.enabled_skills = vec!["previous-enabled".into()];
    let mut ctx = ToolCtx { cfg:&mut cfg,wf:&mut wf,cancel:&cancel,emit:&mut emit };
    assert!(execute("configure", r#"{"enabled_skills":[]}"#, &mut ctx).ok);
    assert!(cfg.enabled_skills.is_empty());
}

#[test]
fn configure_updates_fields() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute(
        "configure",
        r#"{"qflux_path":"D:/QFLUX","cores":128,"mesh_exe":"gmsh","qflux_data_time":2.5,"qflux_residual_tolerance":0.0002}"#,
        &mut ctx,
    );
    assert!(out.ok, "{}", out.content);
    assert_eq!(ctx.cfg.qflux.root, "D:/QFLUX");
    assert_eq!(ctx.cfg.qflux.cores, 128);
    assert_eq!(ctx.cfg.qflux.data_time, 2.5);
    assert_eq!(ctx.cfg.qflux.residual_tolerance, 2e-4);
}

#[test]
fn configure_new_endpoint_does_not_inherit_the_previous_key() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    cfg.llm.api_key = "synthetic-old-endpoint-value".into();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute(
        "configure",
        r#"{"llm_base_url":"https://another.invalid/v1"}"#,
        &mut ctx,
    );
    assert!(out.ok && ctx.cfg.llm.api_key.is_empty());
    let out = execute(
        "configure",
        r#"{"llm_api_key":"synthetic-explicit-new-value"}"#,
        &mut ctx,
    );
    assert!(out.ok && ctx.cfg.llm.api_key == "synthetic-explicit-new-value");
}

#[test]
fn configure_rejects_invalid_residual_tolerance() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute("configure", r#"{"qflux_residual_tolerance":0}"#, &mut ctx);
    assert!(!out.ok, "阈值为 0 时应拒绝配置");
    assert_eq!(ctx.cfg.qflux.residual_tolerance, 1e-4);
}

/// 附件按后缀归入对应交付子目录（STEP→01_geometry、msh→02_mesh、qfx→03_project、dat→04_results）
#[test]
fn attachment_lands_in_delivery_subdir() {
    let src_dir = std::env::temp_dir().join(format!("qfa-attach-src-{}", std::process::id()));
    std::fs::create_dir_all(&src_dir).unwrap();
    let root = std::env::temp_dir().join(format!("qfa-attach-case-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let cases = [
        ("wing.step", DIR_GEOMETRY),
        ("fluid.msh", DIR_MESH),
        ("case.qfx", DIR_PROJECT),
        ("residual.dat", DIR_RESULTS),
    ];
    for (name, want) in cases {
        let src = src_dir.join(name);
        std::fs::write(&src, b"demo").unwrap();
        let dest = import_attachment(&root, &src).unwrap();
        assert!(
            dest.starts_with(root.join(want)),
            "{name} 应归入 {want}，实际 {}",
            dest.display()
        );
        assert!(dest.is_file());
    }

    // 同名文件重复导入时自动加序号，不覆盖
    let src = src_dir.join("wing.step");
    let first = import_attachment(&root, &src).unwrap();
    let second = import_attachment(&root, &src).unwrap();
    assert_ne!(first, second);
    assert!(first
        .file_name()
        .unwrap()
        .to_string_lossy()
        .contains("wing-2"));
    assert!(second
        .file_name()
        .unwrap()
        .to_string_lossy()
        .contains("wing-3"));

    let _ = std::fs::remove_dir_all(&src_dir);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn create_case_creates_subdirs_and_sets_workflow() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    let out = execute("create_case", r#"{"name":"airfoil-01"}"#, &mut ctx);
    assert!(out.ok, "{}", out.content);
    assert!(out.content.contains("案例已创建"));
    // 工作流已切换到新案例目录
    let case_dir = PathBuf::from(&ctx.wf.case_dir);
    assert!(case_dir.is_dir());
    // 标准子目录均已创建
    for sub in CASE_SUBDIRS {
        assert!(case_dir.join(sub).is_dir(), "缺少子目录 {sub}");
    }
    // 案例目录名含显示名
    let name = case_dir.file_name().unwrap().to_string_lossy();
    assert!(name.contains("airfoil-01"), "案例名不在目录名中：{name}");
    let _ = std::fs::remove_dir_all(PathBuf::from(&cfg.workspace));
}

#[test]
fn create_case_reuses_existing_case_dir() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    // 先创建一次
    {
        let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
        let out = execute("create_case", r#"{"name":"naca0012"}"#, &mut ctx);
        assert!(out.ok, "{}", out.content);
    }
    let first_dir = wf.case_dir.clone();
    // 再创建同名，应复用
    {
        let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
        let out = execute("create_case", r#"{"name":"naca0012"}"#, &mut ctx);
        assert!(out.ok, "{}", out.content);
        assert!(out.content.contains("复用已有案例目录"), "应提示复用：{}", out.content);
    }
    assert_eq!(wf.case_dir, first_dir, "复用时工作流目录不应改变");
    let _ = std::fs::remove_dir_all(PathBuf::from(&cfg.workspace));
}

#[test]
fn create_case_rejects_path_traversal_names() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    for bad in [r#"{"name":"../evil"}"#, r#"{"name":"a/b"}"#, r#"{"name":"a\\b"}"#] {
        let out = execute("create_case", bad, &mut ctx);
        assert!(!out.ok, "应拒绝非法案例名 {bad}：{}", out.content);
    }
    let _ = std::fs::remove_dir_all(PathBuf::from(&cfg.workspace));
}

#[test]
fn list_files_returns_case_root_by_default() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    {
        let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
        execute("create_case", r#"{"name":"list-test"}"#, &mut ctx);
    }
    // list_dir_text 只展示直接子项；案例根目录下有标准子目录，
    // 断言输出包含这些目录名即可。
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    let out = execute("list_files", r#"{}"#, &mut ctx);
    assert!(out.ok, "{}", out.content);
    assert!(out.content.contains("01_geometry"), "应列出子目录：{}", out.content);
    assert!(out.content.contains("04_results"), "应列出子目录：{}", out.content);
    let _ = std::fs::remove_dir_all(PathBuf::from(&cfg.workspace));
}

#[test]
fn list_files_given_subdir_shows_files_in_that_dir() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    {
        let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
        execute("create_case", r#"{"name":"list-subdir"}"#, &mut ctx);
    }
    // 在 01_geometry 子目录写一个文件
    let geo = PathBuf::from(&wf.case_dir).join(DIR_GEOMETRY);
    std::fs::write(geo.join("model.step"), "synthetic step file").unwrap();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    let out = execute(
        "list_files",
        &serde_json::json!({"path": DIR_GEOMETRY}).to_string(),
        &mut ctx,
    );
    assert!(out.ok, "{}", out.content);
    assert!(out.content.contains("model.step"), "应列出文件：{}", out.content);
    let _ = std::fs::remove_dir_all(PathBuf::from(&cfg.workspace));
}

#[test]
fn list_files_rejects_path_outside_workspace() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    {
        let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
        execute("create_case", r#"{"name":"escape-test"}"#, &mut ctx);
    }
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    let out = execute("list_files", r#"{"path":"../../"}"#, &mut ctx);
    assert!(!out.ok, "路径逃逸应被拒绝：{}", out.content);
    let _ = std::fs::remove_dir_all(PathBuf::from(&cfg.workspace));
}

#[test]
fn read_file_offset_and_tail_windows() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    let content = (1..=10).map(|i| format!("line-{i}")).collect::<Vec<_>>().join("\n");
    execute(
        "write_file",
        &serde_json::json!({"path": "log.txt", "content": content}).to_string(),
        &mut ctx,
    );
    // 分段续读：跳过前 4 行，取 2 行
    let out = execute(
        "read_file",
        r#"{"path":"log.txt","offset_lines":4,"max_lines":2}"#,
        &mut ctx,
    );
    assert!(out.ok, "{}", out.content);
    assert!(out.content.contains("line-5") && out.content.contains("line-6"), "{}", out.content);
    assert!(!out.content.contains("line-7"), "{}", out.content);
    assert!(out.content.contains("共 10 行"), "{}", out.content);
    // 尾部模式：取最后 2 行
    let out = execute("read_file", r#"{"path":"log.txt","tail":true,"max_lines":2}"#, &mut ctx);
    assert!(out.ok, "{}", out.content);
    assert!(out.content.contains("line-9") && out.content.contains("line-10"), "{}", out.content);
    assert!(!out.content.contains("line-8"), "{}", out.content);
    let _ = std::fs::remove_dir_all(PathBuf::from(&cfg.workspace));
}

#[test]
fn read_file_truncates_large_files() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    // 写入一个超过默认 50_000 字节上限的文件
    let big_content = "x".repeat(60_000);
    execute(
        "write_file",
        &serde_json::json!({"path": "big.txt", "content": big_content}).to_string(),
        &mut ctx,
    );
    let out = execute("read_file", r#"{"path":"big.txt"}"#, &mut ctx);
    assert!(out.ok, "{}", out.content);
    assert!(out.content.contains("已截断"), "大文件应提示截断：{}", out.content);
    // 返回内容不应超过上限太多
    assert!(out.content.len() < 55_000, "截断后仍过大：{}", out.content.len());
    let _ = std::fs::remove_dir_all(PathBuf::from(&cfg.workspace));
}
