//! 随领域实现迁移的原有回归测试，保留原始断言。

use super::*;
use crate::tools::context::ctx_setup;
use crate::tools::{
    execute, ToolCtx, ToolEv, CASE_SUBDIRS, DIR_GEOMETRY, DIR_MESH, DIR_PROJECT, DIR_RESULTS,
};
use std::path::PathBuf;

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

/// 单文件写入必须有上限，避免一次写满磁盘或撑爆上下文。
#[test]
fn oversized_single_write_is_rejected() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let huge = "x".repeat(MAX_WRITE_BYTES + 1);
    let args = serde_json::json!({"path":"huge.txt","content":huge}).to_string();
    let out = execute("write_file", &args, &mut ctx);
    assert!(!out.ok, "{}", out.content);
    assert!(out.content.contains("MiB"), "{}", out.content);
    // 批量写入同样受单文件上限约束，否则可以被拆成一次 write_files 绕过。
    let args = serde_json::json!({
        "files":[{"path":"huge2.txt","content":"x".repeat(MAX_WRITE_BYTES + 1)}]
    })
    .to_string();
    let out = execute("write_files", &args, &mut ctx);
    assert!(!out.ok, "{}", out.content);
    assert!(out.content.contains("MiB"), "{}", out.content);
}

#[test]
fn create_case_reuse_restores_progress_from_disk() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    // 独立工作目录，避免与其它用例共享临时根时互相清理。
    let root = std::env::temp_dir().join(format!("qfa-tools-{}-create-case", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    cfg.workspace = root.to_string_lossy().to_string();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute("create_case", r#"{"name":"case-reuse-test"}"#, &mut ctx);
    assert!(out.ok, "{}", out.content);
    let case_dir = PathBuf::from(ctx.wf.case_dir.clone());
    // 造出网格产物，模拟上次已经划分完网格。
    std::fs::write(case_dir.join("02_mesh").join("mesh.cgns"), vec![0u8; 4096]).unwrap();
    // 模拟上一次求解失败留下的失败标记。
    ctx.wf.failed_stage = Some(crate::workflow::Stage::Solve);
    ctx.wf.last_error = Some("旧失败".into());
    // 同名再次创建：应复用目录并从磁盘恢复进度，而不是把状态清零。
    let out = execute("create_case", r#"{"name":"case-reuse-test"}"#, &mut ctx);
    assert!(out.ok, "{}", out.content);
    assert!(
        !ctx.wf.mesh_done && out.content.contains("需要重验"),
        "未验收的网格只能作导入候选：{}",
        out.content
    );
    assert!(
        ctx.wf.failed_stage.is_none(),
        "有网格产物时应清除历史失败标记"
    );
    assert!(out.content.contains("已恢复进度"), "{}", out.content);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn write_files_writes_all_in_one_call() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    // 使用独立工作目录，避免与其它用例共用临时根目录时被并发清理。
    let root = std::env::temp_dir().join(format!("qfa-tools-{}-write-files", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    cfg.workspace = root.to_string_lossy().to_string();
    wf.reset(root.to_string_lossy().to_string());
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute(
        "write_files",
        r#"{"files":[{"path":"01_geometry/geo.py","content":"print(1)"},{"path":"02_mesh/mesh.geo","content":"// mesh"}]}"#,
        &mut ctx,
    );
    assert!(out.ok, "{}", out.content);
    let out = execute("read_file", r#"{"path":"01_geometry/geo.py"}"#, &mut ctx);
    assert!(out.ok, "{}", out.content);
    assert!(out.content.contains("print(1)"), "{}", out.content);
    // 空数组直接拒绝，避免无意义的空写入。
    let out = execute("write_files", r#"{"files":[]}"#, &mut ctx);
    assert!(!out.ok);
    let _ = std::fs::remove_dir_all(&root);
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
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute(
        "configure",
        r#"{"enabled_skills":["missing-skill-qflux-preflight-test"],"qflux_path":"invalid-change"}"#,
        &mut ctx,
    );
    assert!(!out.ok && out.content.contains("技能尚未安装"));
    assert_eq!(cfg.qflux.root, before);
    cfg.enabled_skills = vec!["previous-enabled".into()];
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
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
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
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
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        let out = execute("create_case", r#"{"name":"naca0012"}"#, &mut ctx);
        assert!(out.ok, "{}", out.content);
    }
    let first_dir = wf.case_dir.clone();
    // 再创建同名，应复用
    {
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        let out = execute("create_case", r#"{"name":"naca0012"}"#, &mut ctx);
        assert!(out.ok, "{}", out.content);
        assert!(
            out.content.contains("复用已有案例目录"),
            "应提示复用：{}",
            out.content
        );
    }
    assert_eq!(wf.case_dir, first_dir, "复用时工作流目录不应改变");
    let _ = std::fs::remove_dir_all(PathBuf::from(&cfg.workspace));
}

#[test]
fn create_case_rejects_path_traversal_names() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    for bad in [
        r#"{"name":"../evil"}"#,
        r#"{"name":"a/b"}"#,
        r#"{"name":"a\\b"}"#,
    ] {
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
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        execute("create_case", r#"{"name":"list-test"}"#, &mut ctx);
    }
    // list_dir_text 只展示直接子项；案例根目录下有标准子目录，
    // 断言输出包含这些目录名即可。
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute("list_files", r#"{}"#, &mut ctx);
    assert!(out.ok, "{}", out.content);
    assert!(
        out.content.contains("01_geometry"),
        "应列出子目录：{}",
        out.content
    );
    assert!(
        out.content.contains("04_results"),
        "应列出子目录：{}",
        out.content
    );
    let _ = std::fs::remove_dir_all(PathBuf::from(&cfg.workspace));
}

#[test]
fn list_files_given_subdir_shows_files_in_that_dir() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    {
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        execute("create_case", r#"{"name":"list-subdir"}"#, &mut ctx);
    }
    // 在 01_geometry 子目录写一个文件
    let geo = PathBuf::from(&wf.case_dir).join(DIR_GEOMETRY);
    std::fs::write(geo.join("model.step"), "synthetic step file").unwrap();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute(
        "list_files",
        &serde_json::json!({"path": DIR_GEOMETRY}).to_string(),
        &mut ctx,
    );
    assert!(out.ok, "{}", out.content);
    assert!(
        out.content.contains("model.step"),
        "应列出文件：{}",
        out.content
    );
    let _ = std::fs::remove_dir_all(PathBuf::from(&cfg.workspace));
}

#[test]
fn list_files_rejects_path_outside_workspace() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    {
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        execute("create_case", r#"{"name":"escape-test"}"#, &mut ctx);
    }
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute("list_files", r#"{"path":"../../"}"#, &mut ctx);
    assert!(!out.ok, "路径逃逸应被拒绝：{}", out.content);
    let _ = std::fs::remove_dir_all(PathBuf::from(&cfg.workspace));
}

#[test]
fn read_file_offset_and_tail_windows() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let content = (1..=10)
        .map(|i| format!("line-{i}"))
        .collect::<Vec<_>>()
        .join("\n");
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
    assert!(
        out.content.contains("line-5") && out.content.contains("line-6"),
        "{}",
        out.content
    );
    assert!(!out.content.contains("line-7"), "{}", out.content);
    assert!(out.content.contains("共 10 行"), "{}", out.content);
    // 尾部模式：取最后 2 行
    let out = execute(
        "read_file",
        r#"{"path":"log.txt","tail":true,"max_lines":2}"#,
        &mut ctx,
    );
    assert!(out.ok, "{}", out.content);
    assert!(
        out.content.contains("line-9") && out.content.contains("line-10"),
        "{}",
        out.content
    );
    assert!(!out.content.contains("line-8"), "{}", out.content);
    let _ = std::fs::remove_dir_all(PathBuf::from(&cfg.workspace));
}

#[test]
fn read_file_truncates_large_files() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    // 写入一个超过默认 50_000 字节上限的文件
    let big_content = "x".repeat(60_000);
    execute(
        "write_file",
        &serde_json::json!({"path": "big.txt", "content": big_content}).to_string(),
        &mut ctx,
    );
    let out = execute("read_file", r#"{"path":"big.txt"}"#, &mut ctx);
    assert!(out.ok, "{}", out.content);
    assert!(
        out.content.contains("已截断"),
        "大文件应提示截断：{}",
        out.content
    );
    // 返回内容不应超过上限太多
    assert!(
        out.content.len() < 55_000,
        "截断后仍过大：{}",
        out.content.len()
    );
    let _ = std::fs::remove_dir_all(PathBuf::from(&cfg.workspace));
}

#[test]
fn read_file_continues_inside_utf8_line_without_gaps() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let original = "中文日志\n第二节\nend";
    assert!(
        execute(
            "write_file",
            &serde_json::json!({"path":"utf.txt","content":original}).to_string(),
            &mut ctx
        )
        .ok
    );
    let mut collected = String::new();
    for _ in 0..20 {
        let out = execute(
            "read_file",
            &serde_json::json!({"path":"utf.txt","max_bytes":7,"offset_bytes":collected.len()})
                .to_string(),
            &mut ctx,
        );
        assert!(out.ok, "{}", out.content);
        let (body, hint) = out
            .content
            .split_once('\n')
            .unwrap()
            .1
            .rsplit_once("\n（")
            .unwrap();
        assert!(!body.is_empty() && body.len() <= 7);
        collected.push_str(body);
        if hint.contains("已到文件末尾") {
            break;
        }
        assert!(hint.contains(&format!("offset_bytes={}", collected.len())));
    }
    assert_eq!(collected, original);
    let _ = std::fs::remove_dir_all(&cfg.workspace);
}

#[test]
fn log_tail_reads_last_complete_lines_without_scanning_the_prefix() {
    use std::io::{Seek, SeekFrom, Write};
    let (mut cfg, mut wf, cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let path = PathBuf::from(&cfg.workspace).join("large.log");
    let mut file = std::fs::File::create(&path).unwrap();
    file.seek(SeekFrom::Start(8 * 1024 * 1024)).unwrap();
    file.write_all("excluded-marker\n倒数第二行\n最后一行\n".as_bytes())
        .unwrap();
    drop(file);
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute(
        "read_file",
        r#"{"path":"large.log","tail":true,"max_lines":2}"#,
        &mut ctx,
    );
    assert!(
        out.ok
            && out.content.contains("倒数第二行\n最后一行\n")
            && !out.content.contains("excluded-marker"),
        "{}",
        out.content
    );
    assert!(!out.content.contains("共 "));
    std::fs::remove_dir_all(&cfg.workspace).unwrap();
}

/// 图片诊断不应改写上游输入基线；明确的几何变更仍走原失效机制。
#[test]
fn post_png_checks_cannot_invalidate_accepted_geometry_by_accident() {
    let (mut cfg, mut wf, cancel) = ctx_setup();
    wf.geometry_done = true;
    wf.mesh_done = true;
    wf.solve_done = true;
    let root = PathBuf::from(&wf.case_dir);
    let mut emit = |_: ToolEv| {};
    let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    let script = "from PIL import Image\nImage.open('chart.png')";
    let mut item = serde_json::json!({"path":"01_geometry/check.py","content":script});
    assert!(tool_write_file(&item, &mut ctx).is_err());
    assert!(tool_write_files(&serde_json::json!({"files":[item]}), &mut ctx).is_err());
    assert!(!root.join("01_geometry/check.py").exists());
    item["path"] = serde_json::json!("04_results/check.py");
    tool_write_file(&item, &mut ctx).unwrap();
    assert!(ctx.wf.geometry_done && ctx.wf.solve_done);
    item["path"] = serde_json::json!("01_geometry/model.py");
    item["content"] = serde_json::json!("import FreeCAD");
    tool_write_file(&item, &mut ctx).unwrap();
    assert!(!ctx.wf.geometry_done && !ctx.wf.solve_done);
    let _ = std::fs::remove_dir_all(root);
}
