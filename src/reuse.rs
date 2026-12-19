//! 案例复用判定：打开历史案例时，对比输入、工具版本与产物指纹，
//! 给出「可复用 / 需要重验 / 必须重算」结论。
//!
//! 只把哈希与结论写入 `00_agent/case_state.json` 的 `reuse` 段，
//! 不写绝对路径、凭据或提示词全文；判定结果同时注入提示词与 get_state。

use crate::config::Config;
#[cfg(test)]
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::Path;

/// 判定级别
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// 输入、工具、产物均未变化，可直接沿用既有产物
    Reusable,
    /// 输入未变但工具版本/产物指纹变化，需先做校验再沿用
    Reverify,
    /// 输入已变化，下游产物失效，必须重算
    Recompute,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::Reusable => "可复用",
            Level::Reverify => "需要重验",
            Level::Recompute => "必须重算",
        }
    }
}

use crate::workflow::{Stage, Workflow};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Acceptance {
    #[default]
    Pending,
    Running,
    Failed,
    Unverified,
    Invalidated,
    Verified {
        inputs: Vec<String>,
        artifacts: String,
        tools: String,
    },
}

const DIRS: [&str; 4] = ["01_geometry", "02_mesh", "03_project", "04_results"];
const LABELS: [&str; 4] = ["几何", "网格", "求解", "后处理"];
/// 几何输入扩展名（脚本与交换格式）
const GEOMETRY_EXTS: &[&str] = &[
    ".py", ".fcmacro", ".fcstd", ".step", ".stp", ".iges", ".igs", ".brep", ".stl",
];
/// 网格输入扩展名
const MESH_EXTS: &[&str] = &[".geo", ".msh", ".py", ".json", ".yaml", ".yml", ".cgns"];
/// 工程输入扩展名
const PROJECT_EXTS: &[&str] = &[
    ".qfx", ".case", ".memory", ".py", ".json", ".yaml", ".yml", ".toml",
];

// 每个目录只走一遍，输入和产物共享同一次流式 SHA256。普通对话不触发读取。
fn scan(root: &Path, stage: usize, include_outputs: bool) -> anyhow::Result<(String, String)> {
    Ok(scan_with_base(root, stage, include_outputs, &[])?.0)
}

type Fingerprints = (String, String);

/// 同一次流式读取，同时计算完整目录和剔除新导出文件后的旧基线。
fn scan_with_base(
    root: &Path, stage: usize, include_outputs: bool, omit: &[&Path],
) -> anyhow::Result<(Fingerprints, Fingerprints)> {
    let base = root.join(DIRS[stage]);
    let exts = [GEOMETRY_EXTS, MESH_EXTS, PROJECT_EXTS, &[]][stage];
    let mut dirs = vec![base.clone()];
    let mut entries = Vec::new();
    while let Some(dir) = dirs.pop() {
        if !dir.try_exists()? && dir == base {
            continue;
        }
        anyhow::ensure!(
            crate::case_history::plain_directory(&dir),
            "目录链接不可验收"
        );
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let ty = entry.file_type()?;
            if ty.is_dir() {
                dirs.push(path);
                continue;
            }
            anyhow::ensure!(ty.is_file(), "非普通文件不可验收");
            let rel = path
                .strip_prefix(&base)?
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("文件名编码错误"))?
                .replace('\\', "/");
            if !include_outputs
                && !exts
                    .iter()
                    .any(|ext| rel.to_ascii_lowercase().ends_with(ext))
            {
                continue;
            }
            let before = entry.metadata()?;
            let digest = crate::validation::sha256(&path)?;
            let after = path.metadata()?;
            anyhow::ensure!(
                before.len() == after.len() && before.modified()? == after.modified()?,
                "验收期间文件变化"
            );
            entries.push((rel, digest, omit.contains(&path.as_path())));
        }
    }
    entries.sort_unstable();
    let mut inputs = Sha256::new();
    let mut all = Sha256::new();
    let mut base_inputs = Sha256::new();
    let mut base_outputs = Sha256::new();
    for (name, hash, added) in entries {
        let row = format!("{name}\0{hash}\n");
        all.update(row.as_bytes());
        let lower = name.to_ascii_lowercase();
        let is_input = exts.iter().any(|ext| lower.ends_with(ext));
        if is_input {
            inputs.update(row.as_bytes());
        }
        if !omit.is_empty() && !added {
            base_outputs.update(row.as_bytes());
            if is_input {
                base_inputs.update(row.as_bytes());
            }
        }
    }
    Ok((
        (format!("{:x}", inputs.finalize()), format!("{:x}", all.finalize())),
        (format!("{:x}", base_inputs.finalize()), format!("{:x}", base_outputs.finalize())),
    ))
}

/// 工具版本指纹：路径、参数模板与可执行文件元数据（大小/修改时间）。
/// 只保存聚合哈希，避免把本机绝对路径写入案例目录。
fn tool_fingerprint(cfg: &Config) -> String {
    let mut parts = vec![
        cfg.geometry.check_args_template.clone(),
        cfg.mesh.check_args_template.clone(),
        cfg.qflux.residual_tolerance.to_string(),
        cfg.qflux.cores.to_string(),
        cfg.qflux.data_time.to_string(),
        cfg.qflux.env_script.clone(),
        cfg.geometry.exe.clone(),
        cfg.geometry.args_template.clone(),
        cfg.geometry.check_exe.clone(),
        cfg.mesh.exe.clone(),
        cfg.mesh.args_template.clone(),
        cfg.mesh.check_exe.clone(),
        cfg.qflux.root.clone(),
        cfg.qflux.ui_to_core.clone(),
        cfg.qflux.partition.clone(),
        cfg.qflux.qcore.clone(),
        cfg.qflux.recombine.clone(),
        cfg.qflux.mpi.clone(),
        cfg.qflux.extra_solve_args.clone(),
        cfg.qflux.check_exe.clone(),
        cfg.qflux.check_args_template.clone(),
    ];
    for path in [
        &cfg.geometry.check_exe,
        &cfg.mesh.check_exe,
        &cfg.qflux.partition,
        &cfg.qflux.recombine,
        &cfg.qflux.mpi,
        &cfg.geometry.exe,
        &cfg.mesh.exe,
        &cfg.qflux.qcore,
        &cfg.qflux.check_exe,
        &cfg.qflux.ui_to_core,
    ] {
        if let Ok(meta) = std::fs::metadata(path) {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            parts.push(format!("{path}:{}:{mtime}", meta.len()));
        }
    }
    format!("{:x}", Sha256::digest(serde_json::to_vec(&parts).unwrap()))
}

pub fn flags(wf: &Workflow) -> [bool; 4] {
    [wf.geometry_done, wf.mesh_done, wf.solve_done, wf.post_done]
}

fn clear_from(wf: &mut Workflow, start: usize, reason: Acceptance) {
    let mut done = flags(wf);
    for i in start..4 {
        if done[i] || matches!(wf.acceptance[i], Acceptance::Verified { .. }) {
            wf.acceptance[i] = reason.clone();
        }
        done[i] = false;
    }
    [wf.geometry_done, wf.mesh_done, wf.solve_done, wf.post_done] = done;
    let rank = match wf.stage {
        Stage::Done => 4,
        Stage::Post => 3,
        Stage::Solve | Stage::Partition | Stage::Preprocess => 2,
        Stage::Mesh => 1,
        _ => 0,
    };
    if rank > start {
        wf.stage = [Stage::Geometry, Stage::Mesh, Stage::Solve, Stage::Post][start];
    }
}

fn note(wf: &mut Workflow) -> Level {
    let mut level = Level::Reusable;
    let mut messages = Vec::new();
    for (i, state) in wf.acceptance.iter().enumerate() {
        match state {
            Acceptance::Invalidated => {
                level = Level::Recompute;
                messages.push(format!("{}输入变化或上游失效，必须重算", LABELS[i]));
            }
            Acceptance::Unverified | Acceptance::Running => {
                if level != Level::Recompute {
                    level = Level::Reverify;
                }
                messages.push(format!("{}缺少有效验收记录，沿用前需要重验", LABELS[i]));
            }
            Acceptance::Failed => {
                if level != Level::Recompute {
                    level = Level::Reverify;
                }
                messages.push(format!("{}上次执行失败，需重验或重算", LABELS[i]));
            }
            _ => {}
        }
    }
    wf.reuse_note = Some(if messages.is_empty() {
        "仅可沿用已验收的完成环节。".into()
    } else {
        messages.join("；")
    });
    level
}

/// 恢复时逐段验证，每段独立保留上次验收时的输入基线。
pub fn restore(cfg: &Config, root: &Path, wf: &mut Workflow) -> Level {
    let done = flags(wf);
    let tools = tool_fingerprint(cfg);
    let mut inputs = Vec::new();
    for i in 0..4 {
        if !done[i]
            && matches!(
                wf.acceptance[i],
                Acceptance::Running | Acceptance::Verified { .. }
            )
        {
            wf.acceptance[i] = Acceptance::Unverified;
        }
        if !done[i..].contains(&true) {
            continue;
        }
        let Ok((input, artifacts)) = scan(root, i, done[i]) else {
            clear_from(wf, i, Acceptance::Unverified);
            break;
        };
        inputs.push(input);
        if !done[i] {
            continue;
        }
        match &wf.acceptance[i] {
            Acceptance::Verified { inputs: old, .. } if old != &inputs => {
                clear_from(wf, i, Acceptance::Invalidated);
                break;
            }
            Acceptance::Verified {
                tools: t,
                artifacts: a,
                ..
            } if t == &tools && a == &artifacts => {}
            _ => {
                clear_from(wf, i, Acceptance::Unverified);
                break;
            }
        }
    }
    note(wf)
}

/// 在启动可能覆盖产物的工具前，先把运行中状态落盘，防止断电后沿用旧验收。
pub fn start(wf: &Workflow, tool: &str, args: &str) -> std::io::Result<()> {
    if wf.case_dir.is_empty() {
        return Ok(());
    }
    let stage = match tool {
        "run_geometry" => 0,
        "run_mesh" => 1,
        "qflux_verify" => 2,
        "qflux_run" => 2,
        _ if crate::progress::post_tool(tool, args) => 3,
        _ => return Ok(()),
    };
    let mut pending = wf.clone();
    clear_from(&mut pending, stage, Acceptance::Invalidated);
    pending.acceptance[stage] = Acceptance::Running;
    crate::store::write_state(Path::new(&wf.case_dir), &pending, None, None)
}

/// 用实际路径失效，批量写到一半失败也不丢失前面文件的变化。
pub fn written(wf: &mut Workflow, path: &Path) {
    if wf.case_dir.is_empty() {
        return;
    }
    let root = Path::new(&wf.case_dir);
    let Some(i) = DIRS.iter().position(|dir| path.starts_with(root.join(dir))) else {
        return;
    };
    if !flags(wf)[i..].contains(&true) {
        return;
    }
    let name = path.to_string_lossy().to_ascii_lowercase();
    let exts = [GEOMETRY_EXTS, MESH_EXTS, PROJECT_EXTS, &[]][i];
    if exts.iter().any(|e| name.ends_with(e)) {
        clear_from(wf, i, Acceptance::Invalidated);
        note(wf);
    }
}

/// 已验收 MSH 后再导出 CGNS 时 mesh_done 原本就为真，不能仅凭 false → true 判断。
/// 只扩展既有基线：移除两个新文件后原目录必须逐字节匹配，不能顺带认可外部改写。
pub(crate) fn extend_export(
    cfg: &Config,
    wf: &mut Workflow,
    mesh: &Path,
    manifest: &Path,
    digest: &str,
) -> anyhow::Result<()> {
    if !wf.geometry_done || !wf.mesh_done || wf.solve_done || wf.post_done {
        return Ok(());
    }
    let Acceptance::Verified {
        inputs,
        artifacts,
        tools,
    } = &wf.acceptance[1]
    else {
        return Ok(());
    };
    let root = Path::new(&wf.case_dir);
    let folder = root.join(DIRS[1]);
    let source = mesh;
    let mesh = folder.join(
        mesh.file_name()
            .ok_or_else(|| anyhow::anyhow!("缺少网格名"))?,
    );
    let expected = mesh.with_extension("expected.json");
    if mesh
        .extension()
        .is_none_or(|s| !s.eq_ignore_ascii_case("cgns"))
        || !mesh.is_file()
        || mesh.canonicalize()? != source.canonicalize()?
        || !expected.is_file()
        || expected.canonicalize()? != manifest.canonicalize()?
        || !mesh.with_extension("msh").is_file()
        || tools != &tool_fingerprint(cfg)
        || inputs.len() != 2
        || inputs[0] != scan(root, 0, false)?.0
    {
        return Ok(());
    }
    let ((updated, outputs), (previous, old_outputs)) =
        scan_with_base(root, 1, true, &[&mesh, &expected])?;
    if inputs[1] != previous || *artifacts != old_outputs {
        return Ok(());
    }
    if crate::validation::sha256(&mesh)? != digest {
        return Ok(());
    }
    wf.acceptance[1] = Acceptance::Verified {
        inputs: vec![inputs[0].clone(), updated],
        artifacts: outputs,
        tools: tools.clone(),
    };
    note(wf);
    Ok(())
}

/// 只在实际产生阶段完成证据时提交该环节的基线，不给其它环节补签。
pub fn checkpoint(
    cfg: &Config,
    wf: &mut Workflow,
    tool: &str,
    ok: bool,
    before: [bool; 4],
    post_changed: bool,
) -> anyhow::Result<()> {
    if wf.case_dir.is_empty() || tool == "create_case" {
        return Ok(());
    }
    let done = flags(wf);
    for i in 0..4 {
        if before[i] && !done[i] {
            wf.acceptance[i] = Acceptance::Invalidated;
        }
    }
    let stage = match tool {
        "run_geometry" => 0,
        "run_mesh" => 1,
        // 独立 CGNS 核验使网格从未完成转为已验证时，才记录转换后的新基线。
        "qflux_validate" if ok && !before[1] && done[1] => 1,
        "qflux_verify" | "qflux_run" => 2,
        _ if post_changed || (!before[3] && done[3]) => 3,
        _ => {
            if before != done {
                note(wf);
            }
            return Ok(());
        }
    };
    if !ok {
        clear_from(wf, stage, Acceptance::Unverified);
        wf.acceptance[stage] = Acceptance::Failed;
    } else if done[stage] {
        let root = Path::new(&wf.case_dir);
        let scans = (0..=stage)
            .map(|i| scan(root, i, i == stage))
            .collect::<anyhow::Result<Vec<_>>>();
        let scans = match scans {
            Ok(v) => v,
            Err(e) => {
                clear_from(wf, stage, Acceptance::Unverified);
                note(wf);
                return Err(e);
            }
        };
        wf.acceptance[stage] = Acceptance::Verified {
            inputs: scans.iter().map(|pair| pair.0.clone()).collect(),
            artifacts: scans[stage].1.clone(),
            tools: tool_fingerprint(cfg),
        };
    }
    note(wf);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(tag: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("qfa-reuse-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&root);
        for sub in [
            "00_agent",
            "01_geometry",
            "02_mesh",
            "03_project",
            "04_results",
        ] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }
        std::fs::write(root.join("01_geometry/geo.py"), b"box").unwrap();
        std::fs::write(root.join("02_mesh/mesh.geo"), b"mesh").unwrap();
        std::fs::write(root.join("03_project/case.qfx"), b"qfx").unwrap();
        std::fs::write(
            root.join("00_agent/case_state.json"),
            json!({"done":{"geometry":true,"mesh":true,"solve":false,"post":false}}).to_string(),
        )
        .unwrap();
        root
    }

    #[test]
    fn verified_export_survives_reopen_but_unrelated_mesh_edits_do_not() {
        let cfg = Config::default();
        for changed in [false, true] {
            let root = fixture(if changed { "export-change" } else { "export" });
            let mut wf = Workflow::default();
            wf.reset(root.display().to_string());
            let mesh = root.join("02_mesh/pipe.cgns");
            let expected = mesh.with_extension("expected.json");
            let msh = mesh.with_extension("msh");
            std::fs::write(&msh, b"original").unwrap();
            wf.geometry_done = true;
            checkpoint(&cfg, &mut wf, "run_geometry", true, [false; 4], false).unwrap();
            wf.mesh_done = true;
            checkpoint(
                &cfg,
                &mut wf,
                "run_mesh",
                true,
                [true, false, false, false],
                false,
            )
            .unwrap();
            if changed {
                std::fs::write(&msh, b"replaced").unwrap();
            }
            std::fs::write(&mesh, b"grid").unwrap();
            std::fs::write(&expected, b"manifest").unwrap();
            extend_export(
                &cfg,
                &mut wf,
                &mesh,
                &expected,
                &crate::validation::sha256(&mesh).unwrap(),
            )
            .unwrap();
            wf.solve_done = true;
            checkpoint(
                &cfg,
                &mut wf,
                "qflux_verify",
                true,
                [true, true, false, false],
                false,
            )
            .unwrap();
            wf.post_done = true;
            checkpoint(
                &cfg,
                &mut wf,
                "qflux_execute",
                true,
                [true, true, true, false],
                true,
            )
            .unwrap();
            restore(&cfg, &root, &mut wf);
            assert_eq!(flags(&wf), [true, !changed, !changed, !changed]);
            std::fs::write(&expected, b"altered").unwrap();
            restore(&cfg, &root, &mut wf);
            assert_eq!(flags(&wf), [true, false, false, false]);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn repeated_post_outputs_reopen_but_a_report_alone_is_not_a_result() {
        let root = fixture("post-refresh");
        let cfg = Config::default();
        let mut wf = Workflow::default();
        wf.reset(root.display().to_string());
        wf.stage = Stage::Post;
        let dir = root.join("04_results");
        let export = r#"{"action":"export_slice","operation_id":"slice_1","axis":"z"}"#;

        let before = crate::progress::snapshot(&wf.case_dir);
        std::fs::write(dir.join("initial.html"), "仅证据摘要").unwrap();
        assert!(!crate::progress::finish(&mut wf, "qflux_report", "{}", true, &before, &[]));
        assert!(!wf.post_done);
        for (tool, args, file) in [
            ("qflux_execute", export, "slice.csv"),
            ("run_command", r#"{"args":["postprocess.py"]}"#, "summary.csv"),
            ("qflux_report", "{}", "latest.html"),
        ] {
            let done = flags(&wf);
            let before = crate::progress::snapshot(&wf.case_dir);
            std::fs::write(dir.join(file), "valid output").unwrap();
            let changed = crate::progress::finish(&mut wf, tool, args, true, &before, &[]);
            assert!(changed, "应更新 {file} 的指纹");
            checkpoint(&cfg, &mut wf, tool, true, done, changed).unwrap();
            assert_eq!(restore(&cfg, &root, &mut wf), Level::Reusable);
            assert!(wf.post_done);
        }
        std::fs::write(dir.join("summary.csv"), "external edit").unwrap();
        assert_eq!(restore(&cfg, &root, &mut wf), Level::Reverify);
        assert!(!wf.post_done);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn chat_does_not_certify_external_changes() {
        let root = fixture("chat");
        let cfg = Config::default();
        let mut wf = Workflow::default();
        wf.reset(root.display().to_string());
        wf.geometry_done = true;
        checkpoint(&cfg, &mut wf, "run_geometry", true, [false; 4], false).unwrap();
        crate::store::write_state(&root, &wf, None, None).unwrap();
        assert_eq!(restore(&cfg, &root, &mut wf), Level::Reusable);
        std::fs::write(root.join("01_geometry/result.log"), "external").unwrap();
        assert_eq!(restore(&cfg, &root, &mut wf), Level::Reverify);
        assert!(!wf.geometry_done);
        crate::store::write_state(&root, &wf, Some("聊天"), None).unwrap();
        let mut resumed = Workflow::default();
        crate::store::load_state_into(&mut resumed, &root);
        assert_eq!(restore(&cfg, &root, &mut resumed), Level::Reverify);
        assert!(!resumed.geometry_done);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn large_input_same_size_and_time_invalidates_dependents() {
        let root = fixture("large");
        let cfg = Config::default();
        let mut wf = Workflow::default();
        wf.reset(root.display().to_string());
        let path = root.join("01_geometry/model.step");
        std::fs::write(&path, vec![1u8; 4200000]).unwrap();
        let time = path.metadata().unwrap().modified().unwrap();
        wf.geometry_done = true;
        checkpoint(&cfg, &mut wf, "run_geometry", true, [false; 4], false).unwrap();
        wf.mesh_done = true;
        std::fs::write(&path, vec![2u8; 4200000]).unwrap();
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
        assert_eq!(restore(&cfg, &root, &mut wf), Level::Recompute);
        assert_eq!(flags(&wf), [false; 4]);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn interrupted_run_and_corrupt_primary_cannot_silently_complete() {
        let root = fixture("crash");
        let cfg = Config::default();
        let mut wf = Workflow::default();
        wf.reset(root.display().to_string());
        wf.geometry_done = true;
        checkpoint(&cfg, &mut wf, "run_geometry", true, [false; 4], false).unwrap();
        crate::store::write_state(&root, &wf, Some("上一轮"), None).unwrap();
        start(&wf, "run_geometry", "{}").unwrap();
        let mut restored = Workflow::default();
        crate::store::load_state_into(&mut restored, &root);
        assert_eq!(restored.acceptance[0], Acceptance::Running);
        assert_eq!(restore(&cfg, &root, &mut restored), Level::Reverify);
        assert!(!restored.geometry_done);
        crate::store::write_state(&root, &restored, None, None).unwrap();
        std::fs::write(root.join("00_agent/case_state.json"), "{").unwrap();
        let mut backup = Workflow::default();
        crate::store::load_state_into(&mut backup, &root);
        assert_eq!(backup.acceptance[0], Acceptance::Running);
        assert!(!backup.geometry_done);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn mesh_script_edit_keeps_geometry_only() {
        let mut wf = Workflow::default();
        wf.reset("case");
        wf.stage = Stage::Done;
        wf.geometry_done = true;
        wf.mesh_done = true;
        wf.solve_done = true;
        wf.post_done = true;
        written(&mut wf, Path::new("case/02_mesh/build.py"));
        assert_eq!(flags(&wf), [true, false, false, false]);
        assert_eq!(wf.stage, Stage::Mesh);
    }

    #[test]
    fn missing_snapshot_requires_reverify() {
        let root = fixture("legacy");
        let mut wf = Workflow::default();
        crate::store::load_state_into(&mut wf, &root);
        assert_eq!(restore(&Config::default(), &root, &mut wf), Level::Reverify);
        assert_eq!(flags(&wf), [false; 4]);
        std::fs::remove_dir_all(root).unwrap();
    }
}
