//! 内置工作流配置：声明各阶段的允许工具、预期产物与产物级前置条件。
//!
//! 第一版只读内置配置，不加载用户 YAML；配置非法时整体拒绝执行（fail-closed），
//! 不静默放行。前置条件只描述「需要什么产物」，不绑定上一阶段是否成功。

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::sync::OnceLock;

/// 阶段预期产物；artifact_kind 用于与结构化结果中的产物类型对应。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputSpec {
    pub path_glob: String,
    pub artifact_kind: String,
    /// 需要独立回读通过才视为满足；当前仅声明，供后续阶段消费。
    pub require_verified: bool,
}

/// 产物级前置条件：只允许基于文件产物，禁止写成「上一层阶段成功」。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Prerequisite {
    /// 案例目录内存在匹配该 glob 的文件。
    FileExists { glob: String },
    /// 任一子条件满足即可，用于合法旁路（如直接用 .geo 划网格）。
    AnyOf { options: Vec<Prerequisite> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageConfig {
    pub name: String,
    pub tools: Vec<String>,
    pub outputs: Vec<OutputSpec>,
    pub prerequisites: Vec<Prerequisite>,
}

fn output(glob: &str, kind: &str) -> OutputSpec {
    OutputSpec {
        path_glob: glob.into(),
        artifact_kind: kind.into(),
        require_verified: true,
    }
}

fn file(glob: &str) -> Prerequisite {
    Prerequisite::FileExists { glob: glob.into() }
}

/// 网格输入候选：与 run_mesh 现有输入探测保持完全一致，避免配置比工具更严格而误拦。
fn mesh_inputs() -> Vec<Prerequisite> {
    let mut options = Vec::new();
    for dir in ["01_geometry", "02_mesh"] {
        for ext in ["geo", "step", "stp", "brep", "iges", "igs", "msh"] {
            options.push(file(&format!("{dir}/*.{ext}")));
        }
    }
    vec![Prerequisite::AnyOf { options }]
}

/// 内置配置：完整描述现有四环节中工具与产物的关系，不新增阶段语义。
pub fn builtin() -> Vec<StageConfig> {
    vec![
        StageConfig {
            name: "geometry".into(),
            tools: vec!["run_geometry".into()],
            outputs: vec![
                output("01_geometry/*.step", "geometry"),
                output("01_geometry/*.stp", "geometry"),
                output("01_geometry/*.iges", "geometry"),
                output("01_geometry/*.igs", "geometry"),
                output("01_geometry/*.brep", "geometry"),
                output("01_geometry/*.stl", "geometry"),
            ],
            // 几何脚本是否可运行由工具自身校验，这里不重复声明。
            prerequisites: Vec::new(),
        },
        StageConfig {
            name: "mesh".into(),
            tools: vec!["run_mesh".into()],
            outputs: vec![output("02_mesh/*.msh", "mesh")],
            // 直接用 .geo、已有几何或已有网格均可，三种旁路都合法。
            prerequisites: mesh_inputs(),
        },
        StageConfig {
            name: "solve".into(),
            tools: vec![
                "qflux_run".into(),
                "qflux_execute".into(),
                "qflux_validate".into(),
            ],
            outputs: vec![
                output("03_project/qflux_runs/*", "case"),
                output("04_results/runs/*", "results"),
            ],
            // qfx/case 是否存在由工具按子阶段自行校验，避免子阶段互相误拦。
            prerequisites: Vec::new(),
        },
    ]
}

/// 配置级校验：工具名必须在工具定义白名单内，glob 必须落在案例目录内。
pub fn validate(config: &[StageConfig]) -> Result<()> {
    let allowed: Vec<String> = crate::tools::defs().into_iter().map(|def| def.name).collect();
    let mut names = std::collections::BTreeSet::new();
    for stage in config {
        if stage.name.trim().is_empty() {
            bail!("阶段名不能为空");
        }
        if !names.insert(stage.name.clone()) {
            bail!("阶段名重复：{}", stage.name);
        }
        for tool in &stage.tools {
            if !allowed.iter().any(|name| name == tool) {
                bail!("阶段 {} 引用了不存在的工具：{}", stage.name, tool);
            }
        }
        for spec in &stage.outputs {
            check_glob(&spec.path_glob)?;
        }
        for prerequisite in &stage.prerequisites {
            check_prerequisite(prerequisite)?;
        }
    }
    Ok(())
}

/// 只允许「相对目录/*」或「相对目录/*.扩展名」，拒绝越界与复杂通配。
fn check_glob(spec: &str) -> Result<()> {
    let normalized = spec.replace('\\', "/");
    if normalized.is_empty() {
        bail!("产物 glob 不能为空");
    }
    if normalized.starts_with('/') || Path::new(&normalized).is_absolute() {
        bail!("产物 glob 不允许绝对路径：{spec}");
    }
    if normalized.split('/').any(|part| part == "..") {
        bail!("产物 glob 不允许 ..：{spec}");
    }
    if normalized.split('/').any(|part| part.trim().is_empty()) {
        bail!("产物 glob 含空路径段：{spec}");
    }
    let (directory, pattern) = normalized
        .rsplit_once('/')
        .with_context(|| format!("产物 glob 必须包含目录：{spec}"))?;
    if directory.contains('*') {
        bail!("产物 glob 只允许在最后一段使用 *：{spec}");
    }
    if !(pattern == "*" || (pattern.starts_with("*.") && pattern.len() > 2)) {
        bail!("产物 glob 只支持 * 或 *.扩展名：{spec}");
    }
    Ok(())
}

fn check_prerequisite(prerequisite: &Prerequisite) -> Result<()> {
    match prerequisite {
        Prerequisite::FileExists { glob } => check_glob(glob),
        Prerequisite::AnyOf { options } => {
            if options.is_empty() {
                bail!("AnyOf 前置条件不能为空");
            }
            for option in options {
                check_prerequisite(option)?;
            }
            Ok(())
        }
    }
}

fn artifact_exists(root: &Path, spec: &str) -> bool {
    let normalized = spec.replace('\\', "/");
    let Some((directory, pattern)) = normalized.rsplit_once('/') else {
        return false;
    };
    let Ok(entries) = std::fs::read_dir(root.join(directory)) else {
        return false;
    };
    entries.flatten().any(|entry| {
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            return false;
        }
        if pattern == "*" {
            return true;
        }
        let extension = pattern.trim_start_matches("*.").to_lowercase();
        entry
            .file_name()
            .to_string_lossy()
            .to_lowercase()
            .ends_with(&format!(".{extension}"))
    })
}

fn satisfied(root: &Path, prerequisite: &Prerequisite) -> bool {
    match prerequisite {
        Prerequisite::FileExists { glob } => artifact_exists(root, glob),
        Prerequisite::AnyOf { options } => options.iter().any(|option| satisfied(root, option)),
    }
}

static CONFIG: OnceLock<Result<Vec<StageConfig>, String>> = OnceLock::new();

/// 加载并校验内置配置；校验失败后所有被声明工具统一拒绝，不退回未校验状态。
pub fn load() -> Result<&'static [StageConfig]> {
    match CONFIG.get_or_init(|| {
        let config = builtin();
        match validate(&config) {
            Ok(()) => Ok(config),
            Err(error) => Err(format!("{error:#}")),
        }
    }) {
        Ok(config) => Ok(config.as_slice()),
        Err(error) => bail!("工作流配置无效：{error}"),
    }
}

/// 工具执行前的配置级检查：只拦截配置声明的必需产物。
/// 显式指定 input 时由工具内部解析并校验，避免与配置重复拦截。
pub fn check_tool(tool: &str, args: &Value, root: &Path) -> Result<()> {
    let config = load()?;
    let Some(stage) = config
        .iter()
        .find(|stage| stage.tools.iter().any(|name| name == tool))
    else {
        return Ok(());
    };
    if stage.prerequisites.is_empty() {
        return Ok(());
    }
    if args
        .get("input")
        .and_then(Value::as_str)
        .is_some_and(|input| !input.trim().is_empty())
    {
        return Ok(());
    }
    if stage.prerequisites.iter().all(|item| satisfied(root, item)) {
        return Ok(());
    }
    bail!(
        "{} 缺少必要输入：需要 01_geometry 或 02_mesh 下的 .geo/.step/.brep/.iges/.msh 之一，或显式指定 input",
        tool
    )
}

#[cfg(test)]
mod tests;
