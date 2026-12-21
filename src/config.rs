//! 配置模型与持久化
//!
//! 覆盖：LLM 双后端（OpenAI 兼容 / Ollama）、几何工具、网格软件、QFLUX 安装路径与工作目录。
//! 所有可调默认值集中在文件顶部的常量区，便于统一修改。

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// ---------------------------------------------------------------------------
// 默认参数（统一在此修改）
// ---------------------------------------------------------------------------
/// DeepSeek 的 OpenAI 兼容接口默认地址
pub const DEFAULT_OPENAI_BASE: &str = "https://api.deepseek.com/v1";
/// 默认对话模型（api.deepseek.com 当前可用：deepseek-flash / deepseek-v4-pro）
pub const DEFAULT_OPENAI_MODEL: &str = "deepseek-flash";
/// 模型下拉预设：与 api.deepseek.com 的 /v1/models 返回保持一致，也允许手填其他模型名
pub const MODEL_PRESETS: [&str; 2] = ["deepseek-flash", "deepseek-v4-pro"];
/// 默认 Ollama 服务地址
pub const DEFAULT_OLLAMA_BASE: &str = "http://127.0.0.1:11434";
/// 默认 Ollama 模型（需支持工具调用）
pub const DEFAULT_OLLAMA_MODEL: &str = "qwen2.5:7b";
/// 默认推理后端：OpenAI 兼容接口（DeepSeek）；可在设置页切换为本地 Ollama
pub const DEFAULT_PROVIDER: Provider = Provider::OpenAi;
/// 默认求解核数
pub const DEFAULT_CORES: u32 = 8;
/// 几何工具默认参数模板（占位符：{exe} {script} {case_dir}）
pub const DEFAULT_GEOMETRY_ARGS: &str = "\"{exe}\" \"{script}\"";
/// 网格软件默认参数模板（占位符：{exe} {input} {output} {case_dir}）
pub const DEFAULT_MESH_ARGS: &str = "\"{exe}\" -3 -o \"{output}\" \"{input}\"";
/// 默认模型温度（CFD 场景偏确定性）
pub const DEFAULT_TEMPERATURE: f32 = 0.2;
/// 默认界面主题：QFLUX 风格（白色底 + 微软雅黑）
pub const DEFAULT_THEME: Theme = Theme::Qflux;

// ---------------------------------------------------------------------------
// 界面主题
// ---------------------------------------------------------------------------
/// 界面风格
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    /// 深色（默认）
    Dark,
    /// QFLUX 风格：白色底 + 微软雅黑 + 蓝色点缀
    Qflux,
}

impl Default for Theme {
    fn default() -> Self {
        DEFAULT_THEME
    }
}

impl Theme {
    pub fn label(self) -> &'static str {
        match self {
            Theme::Dark => "深色",
            Theme::Qflux => "亮色",
        }
    }
}

// ---------------------------------------------------------------------------
// LLM 配置
// ---------------------------------------------------------------------------
/// 推理后端类型
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// OpenAI 兼容接口（DeepSeek / 通义 / Kimi / vLLM 等）
    OpenAi,
    /// 本地 Ollama
    Ollama,
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Provider::OpenAi => "OpenAI 兼容",
            Provider::Ollama => "Ollama 本地",
        }
    }
}

/// LLM 连接参数
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LlmConfig {
    /// 当前使用的后端
    pub provider: Provider,
    /// OpenAI 兼容接口 Base URL（需包含 /v1 等版本前缀）
    pub base_url: String,
    /// Windows 的 Key 不序列化到配置；只由当前账户的系统凭据管理器持久化。
    #[cfg_attr(windows, serde(skip_serializing))]
    pub api_key: String,
    /// OpenAI 兼容模型名
    pub model: String,
    /// 采样温度
    pub temperature: f32,
    /// Ollama 服务地址
    pub ollama_base_url: String,
    /// Ollama 模型名
    pub ollama_model: String,
    /// 追加到系统提示词的个性化要求
    pub system_extra: String,
}

/// 调试配置时也不输出 API Key，避免错误日志意外携带凭证。
impl std::fmt::Debug for LlmConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LlmConfig")
            .field("provider", &self.provider)
            .field("base_url", &self.base_url)
            .field(
                "api_key",
                &if self.api_key.is_empty() {
                    "<empty>"
                } else {
                    "<redacted>"
                },
            )
            .field("model", &self.model)
            .field("temperature", &self.temperature)
            .field("ollama_base_url", &self.ollama_base_url)
            .field("ollama_model", &self.ollama_model)
            .field("system_extra", &self.system_extra)
            .finish()
    }
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            provider: DEFAULT_PROVIDER,
            base_url: DEFAULT_OPENAI_BASE.to_string(),
            api_key: String::new(),
            model: DEFAULT_OPENAI_MODEL.to_string(),
            temperature: DEFAULT_TEMPERATURE,
            ollama_base_url: DEFAULT_OLLAMA_BASE.to_string(),
            ollama_model: DEFAULT_OLLAMA_MODEL.to_string(),
            system_extra: String::new(),
        }
    }
}

impl LlmConfig {
    /// 当前后端实际使用的模型名
    pub fn active_model(&self) -> &str {
        match self.provider {
            Provider::OpenAi => &self.model,
            Provider::Ollama => &self.ollama_model,
        }
    }
}

// ---------------------------------------------------------------------------
// 外部工具配置（几何 / 网格）
// ---------------------------------------------------------------------------
/// 通用外部工具：名称、可执行文件、参数模板
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolPaths {
    /// 显示原生执行窗口；关闭时继续走已有后台链路。
    pub visualize: bool,
    /// FreeCAD GUI 可执行文件，留空从 FreeCADCmd 同目录查找。
    pub gui_exe: String,
    /// Gmsh GUI 使用能导入 gmsh 且带 FLTK 的外部 Python，默认 python。
    pub gui_python: String,
    /// 工具显示名（FreeCAD / SolidWorks / Gmsh / ICEM CFD ...）
    pub name: String,
    /// 可执行文件路径或 PATH 中的命令名
    pub exe: String,
    /// 参数模板，支持占位符
    pub args_template: String,
    /// 外部产物校验器；留空时 FreeCAD 使用自身 CLI，Gmsh 使用 PATH 中的 python+gmsh API。
    pub check_exe: String,
    /// 自定义校验参数，可用 {script} {input} {report} {case_dir}；结果须遵守校验 JSON 契约。
    pub check_args_template: String,
}

impl ToolPaths {
    pub fn geometry_default() -> Self {
        Self {
            name: "FreeCAD".into(),
            exe: "freecadcmd".into(),
            args_template: DEFAULT_GEOMETRY_ARGS.into(),
            ..Default::default()
        }
    }

    pub fn mesh_default() -> Self {
        Self {
            name: "Gmsh".into(),
            exe: "gmsh".into(),
            args_template: DEFAULT_MESH_ARGS.into(),
            ..Default::default()
        }
    }
}

// ---------------------------------------------------------------------------
// QFLUX 配置
// ---------------------------------------------------------------------------
/// QFLUX 安装路径与各阶段可执行文件名
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct QFluxConfig {
    /// QFLUX 安装根目录（用于定位 bin 下的可执行文件）
    pub root: String,
    /// qfx → case 转换工具
    pub ui_to_core: String,
    /// 网格分区工具
    pub partition: String,
    /// 求解器
    pub qcore: String,
    /// 结果合并工具
    pub recombine: String,
    /// MPI 启动器（如 mpiexec；留空表示直接串行启动 qcore）
    pub mpi: String,
    /// 默认并行核数
    pub cores: u32,
    /// 环境脚本（Windows 下 .bat，Linux 下 .sh；用于加载许可证/运行时环境）
    pub env_script: String,
    /// 追加到 qcore 的额外参数
    pub extra_solve_args: String,
    /// 分区/合并使用的数据时刻（定常为 0；瞬态填对应物理时间）
    pub data_time: f64,
    /// 收敛判据：残差最大值上限，超过则不视为求解完成
    pub residual_tolerance: f64,
    /// 求解阶段墙钟超时（分钟），0 表示不限时。
    /// 默认 120 分钟：既覆盖常规中小案例，又避免无人值守时无限挂起。
    pub solve_timeout_mins: u64,
    /// 无可用宿主时自动拉起 GUI（QFlux.exe / TF-QFLUX.exe --lc，兼容 qfxConsole.exe ui），必须回读注册状态；
    /// 默认开启，避免未启动 QFLUX 时直接报错中断
    pub auto_host: bool,
    /// 宿主 GUI 可执行文件：绝对路径或安装根下的文件名；留空自动探测
    /// （依次查找 QFlux.exe、TF-QFLUX.exe、qfxConsole.exe）
    pub host_exe: String,
    /// GUI 工程操作默认走已绑定宿主；关闭后才允许通用命令直接运行离线 QFLUX API。
    pub live_gui: bool,
    /// 与 qfxPyApi ABI 匹配的外部 Python，用于独立读取末场；不在 Agent 内加载厂商 DLL。
    pub check_exe: String,
    /// 可选自定义场校验参数，默认执行内置的官方 API 调度脚本。
    pub check_args_template: String,
}

impl Default for QFluxConfig {
    fn default() -> Self {
        Self {
            root: String::new(),
            ui_to_core: "uiToCore".into(),
            partition: "partition".into(),
            qcore: "qcore".into(),
            recombine: "recombine".into(),
            mpi: "mpiexec".into(),
            cores: DEFAULT_CORES,
            env_script: String::new(),
            extra_solve_args: String::new(),
            data_time: 0.0,
            residual_tolerance: 1e-4,
            solve_timeout_mins: 120,
            auto_host: true,
            host_exe: String::new(),
            live_gui: true,
            check_exe: String::new(),
            check_args_template: String::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// 技能（Skill）与 MCP
// ---------------------------------------------------------------------------
/// 外部 MCP 服务器（stdio 传输）
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct McpServer {
    /// 服务器标识（用于拼装工具名 mcp__{name}__{tool}）
    pub name: String,
    /// 启动命令（如 npx / python / 可执行文件路径）
    pub command: String,
    /// 命令参数
    pub args: Vec<String>,
    /// 环境变量，每项格式 "KEY=VALUE"
    pub env: Vec<String>,
    /// 是否启用（设置页勾选）
    pub enabled: bool,
}

impl Default for McpServer {
    fn default() -> Self {
        Self {
            name: String::new(),
            command: String::new(),
            args: Vec::new(),
            env: Vec::new(),
            // 新建的服务器默认启用，装完即可用
            enabled: true,
        }
    }
}

// ---------------------------------------------------------------------------
// 顶层配置
// ---------------------------------------------------------------------------
/// 目录访问权限范围（同时决定命令的默认执行目录）
///
/// - `Case`：只允许案例目录与软件安装目录（受限，默认）
/// - `Global`：完全访问所有目录
///
/// `run_command` 未指定 cwd 时：受限模式跟随当前案例，
/// 全局模式固定在案例根目录（`workspace`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecScope {
    /// 案例目录 + 软件安装目录（默认，受限）
    #[default]
    Case,
    /// 全局：完全访问所有目录
    Global,
}

impl ExecScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Case => "案例与软件目录（受限）",
            Self::Global => "全局（完全访问所有目录）",
        }
    }

    /// 是否放开全部目录限制
    pub fn unrestricted(self) -> bool {
        matches!(self, Self::Global)
    }
}

/// 智能体全部可持久化配置
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub llm: LlmConfig,
    pub geometry: ToolPaths,
    pub mesh: ToolPaths,
    pub qflux: QFluxConfig,
    /// 待接入求解器的安装位置备注。只供界面显示，不加入可执行程序或目录授权。
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub solver_profiles: std::collections::BTreeMap<String, String>,
    /// 工作目录：案例都创建在这里
    pub workspace: String,
    /// 文件与命令的目录访问权限范围；同时决定 run_command 未指定 cwd 时的默认执行目录
    pub exec_scope: ExecScope,
    /// 悬浮窗是否置顶
    pub always_on_top: bool,
    /// 界面风格（深色 / 亮色）
    pub theme: Theme,
    /// 已启用技能的目录名（对应 %APPDATA%\QFluxAgent\skills\<name>）
    pub enabled_skills: Vec<String>,
    /// 外部 MCP 服务器列表
    pub mcp_servers: Vec<McpServer>,
    /// 额外允许 run_command 执行的程序（命令行名或绝对路径）。
    /// 默认清单已包含几何/网格/QFLUX/MCP 程序与 python 等解释器，这里用于显式放行其他工具。
    pub extra_programs: Vec<String>,
    /// 通用命令墙钟超时（分钟），0 表示不限时；默认 30
    pub command_timeout_mins: u64,
    /// 本地知识库总开关；关闭时不注入提示词、不下发检索工具
    pub kb_enabled: bool,
    /// 参与检索的知识库文档（相对 knowledge 目录）；为空表示全部文档
    pub kb_docs: Vec<String>,
    /// 兼容旧配置的空列表（全部）；显式清空后保持零篇。
    pub kb_none: bool,
    /// 配置解析失败时保留错误状态，阻止默认值自动覆盖原文件；不写入 JSON。
    #[serde(skip)]
    pub(crate) load_error: Option<String>,
    /// 最近成功加载/保存时的 JSON 基线，用于只合并内存中实际修改的字段；不写入 JSON。
    #[serde(skip)]
    baseline_json: Option<serde_json::Value>,
    /// 测试桩/临时会话：禁止把内存配置写回文件与凭据库；不写入 JSON。
    /// 否则 Mock 覆盖（临时工作区、假模型）会污染用户真实配置。
    #[serde(skip)]
    pub(crate) ephemeral: bool,
}

/// 配置调试输出显式省略原始 JSON 基线，避免其中的 API Key 被 `Debug` 意外打印。
impl std::fmt::Debug for Config {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Config")
            .field("llm", &self.llm)
            .field("geometry", &self.geometry)
            .field("mesh", &self.mesh)
            .field("qflux", &self.qflux)
            .field("workspace", &self.workspace)
            .field("exec_scope", &self.exec_scope)
            .field("always_on_top", &self.always_on_top)
            .field("theme", &self.theme)
            .field("enabled_skills", &self.enabled_skills)
            .field("mcp_servers", &self.mcp_servers)
            .field("extra_programs", &self.extra_programs)
            .field("command_timeout_mins", &self.command_timeout_mins)
            .field("kb_enabled", &self.kb_enabled)
            .field("kb_docs", &self.kb_docs)
            .field("load_error", &self.load_error)
            .field("baseline_loaded", &self.baseline_json.is_some())
            .finish()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            llm: LlmConfig::default(),
            geometry: ToolPaths::geometry_default(),
            mesh: ToolPaths::mesh_default(),
            qflux: QFluxConfig::default(),
            solver_profiles: Default::default(),
            workspace: default_workspace().to_string_lossy().to_string(),
            exec_scope: ExecScope::default(),
            always_on_top: true,
            theme: DEFAULT_THEME,
            enabled_skills: Vec::new(),
            mcp_servers: Vec::new(),
            extra_programs: Vec::new(),
            command_timeout_mins: 30,
            kb_enabled: false,
            kb_docs: Vec::new(),
            kb_none: false,
            load_error: None,
            baseline_json: None,
            ephemeral: false,
        }
    }
}

impl Config {
    /// 配置文件完整路径（Windows 用 %APPDATA%，其他平台用 ~/.config）
    pub fn path() -> PathBuf {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata)
                .join("QFluxAgent")
                .join("config.json");
        }
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join(".config"));
        base.join("qflux-agent").join("config.json")
    }

    /// 模型列表缓存路径（与配置文件同目录；列表来自接口 GET /models，
    /// 持久化后重启无需重新获取即可在对话页下拉选择）。
    pub fn model_cache_path() -> PathBuf {
        Config::path().with_file_name("model-list.json")
    }

    /// 读取模型列表缓存；文件不存在、解析失败、或缓存对应的接口地址
    /// 与当前 Base URL 不一致时返回空（换接口后旧模型列表不得沿用）。
    pub fn load_model_cache(base_url: &str) -> Vec<String> {
        let path = Config::model_cache_path();
        if !path.is_file() {
            return Vec::new();
        }
        let parsed: serde_json::Value = match std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
        {
            Some(value) => value,
            None => return Vec::new(),
        };
        let cached_base = parsed.get("base_url").and_then(|v| v.as_str()).unwrap_or("");
        if cached_base.trim() != base_url.trim() {
            return Vec::new();
        }
        parsed
            .get("models")
            .and_then(|m| m.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 写入模型列表缓存（与当前接口地址绑定）；失败静默。
    pub fn save_model_cache(base_url: &str, models: &[String]) {
        let path = Config::model_cache_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let payload = serde_json::json!({
            "base_url": base_url,
            "models": models,
        });
        if let Ok(json) = serde_json::to_string_pretty(&payload) {
            let _ = std::fs::write(&path, json);
        }
    }

    /// 删除模型列表缓存（接口更换后旧列表不再适用）。
    pub fn clear_model_cache() {
        let _ = std::fs::remove_file(Config::model_cache_path());
    }

    /// 读取配置；支持 UTF-8 BOM，解析失败时保留原文件并设置写入保护。
    pub fn load_or_default() -> (Self, Option<String>) {
        #[cfg(windows)]
        {
            return Self::load_with_keys(
                &Self::path(),
                &crate::credentials::WindowsKeys::default(),
            );
        }
        #[cfg(not(windows))]
        Self::load_from_path(&Self::path())
    }

    /// 独立路径入口便于在临时用户配置中测试，不修改进程环境或真实配置。
    fn load_from_path(path: &std::path::Path) -> (Self, Option<String>) {
        if !path.is_file() {
            return (Self::default(), None);
        }
        let parsed = std::fs::read(&path)
            .map_err(|e| format!("读取配置文件失败：{e}"))
            .and_then(|bytes| {
                let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
                let value = serde_json::from_slice::<serde_json::Value>(bytes)
                    .map_err(|e| format!("配置文件 JSON 解析失败：{e}"))?;
                let cfg = serde_json::from_value::<Config>(value.clone())
                    .map_err(|e| format!("配置字段解析失败：{e}"))?;
                Ok((cfg, value))
            });
        match parsed {
            Ok((mut cfg, baseline)) => {
                cfg.baseline_json = Some(baseline);
                (cfg, None)
            }
            Err(error) => {
                let warning = format!(
                    "配置文件 {}：{error}。原文件已保留，普通保存已锁定；请检查文件，或在设置页确认备份后覆盖。",
                    path.display()
                );
                let mut cfg = Self::default();
                cfg.load_error = Some(warning.clone());
                (cfg, Some(warning))
            }
        }
    }

    /// 写入配置文件
    pub fn save(&mut self) -> Result<()> {
        #[cfg(windows)]
        {
            return self.save_with_keys(&Self::path(), &crate::credentials::WindowsKeys::default());
        }
        #[cfg(not(windows))]
        self.save_to_path(&Self::path())
    }

    fn save_to_path(&mut self, path: &std::path::Path) -> Result<()> {
        self.save_to_path_inner(path, false)
    }

    /// 用户确认后，先备份无法解析的原配置，再显式用当前设置替换。
    pub(crate) fn save_recovery(&mut self) -> Result<()> {
        #[cfg(windows)]
        {
            return self.save_with_keys_recovery(
                &Self::path(),
                &crate::credentials::WindowsKeys::default(),
            );
        }
        #[cfg(not(windows))]
        self.save_to_path_inner(&Self::path(), true)
    }

    fn save_to_path_inner(&mut self, path: &std::path::Path, recover_invalid: bool) -> Result<()> {
        // 测试桩的 Mock 覆盖只存在于本次进程：任何保存都必须是空操作，
        // 否则临时工作区、假模型会写回用户真实配置。
        if self.ephemeral {
            return Ok(());
        }
        if self.load_error.is_some() && !recover_invalid {
            anyhow::bail!(
                "配置加载失败，为防止覆盖原文件已禁用保存；请确认备份后再覆盖，或先修复配置文件"
            );
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("无法创建配置目录: {}", dir.display()))?;
        }

        let desired = serde_json::to_value(&*self)?;
        let current = if path.is_file() {
            let bytes = std::fs::read(path)
                .with_context(|| format!("读取现有配置失败，未覆盖原文件：{}", path.display()))?;
            let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
            match serde_json::from_slice::<serde_json::Value>(bytes) {
                Ok(value) => Some(value),
                Err(_error) if recover_invalid => None,
                Err(error) => {
                    anyhow::bail!(
                        "当前配置文件已无法解析，为防止覆盖原文件已停止保存：{error}；请重新启动后使用备份覆盖流程"
                    )
                }
            }
        } else {
            None
        };

        let replace_corrupt_file =
            recover_invalid && self.load_error.is_some() && current.is_none();
        let mut merged = if replace_corrupt_file {
            // 恢复流程必须完整替换损坏 JSON，不能把旧字节混入新配置。
            desired.clone()
        } else {
            current
                .or_else(|| self.baseline_json.clone())
                .or_else(|| serde_json::to_value(Self::default()).ok())
                .unwrap_or_else(|| serde_json::json!({}))
        };
        if !replace_corrupt_file {
            let baseline = self
                .baseline_json
                .clone()
                .or_else(|| serde_json::to_value(Self::default()).ok())
                .unwrap_or_else(|| serde_json::json!({}));
            merge_changed_fields(&baseline, &desired, &mut merged);
        }
        // Windows 凭据只保存在系统凭据库，不能因差异合并而把旧明文 Key 留在 JSON。
        #[cfg(windows)]
        if let Some(llm) = merged
            .get_mut("llm")
            .and_then(serde_json::Value::as_object_mut)
        {
            llm.remove("api_key");
        }

        // 至多保留 3 个历史版本。任一备份失败都中止写入，确保原配置仍在原位。
        backup_config(path)?;
        crate::run_store::write_json(path, &merged)
            .with_context(|| format!("写入配置失败: {}", path.display()))
            .map(|_| {
                self.baseline_json = Some(merged);
                self.load_error = None;
            })
    }

    /// 旧版明文 Key 没有来源证明，不自动导入。仅加载本机、当前账户、当前接口的凭据。
    #[cfg(windows)]
    fn load_with_keys(
        path: &std::path::Path,
        keys: &impl crate::credentials::KeyStore,
    ) -> (Self, Option<String>) {
        let (mut cfg, warning) = Self::load_from_path(path);
        if warning.is_some() || !path.is_file() {
            return (cfg, warning);
        }
        let legacy = !cfg.llm.api_key.is_empty();
        cfg.llm.api_key.clear();
        let mut warnings = Vec::new();
        if legacy {
            warnings.push("旧配置中的明文 API Key 已忽略，不会自动沿用；请在这台电脑重新填写并保存自己的 Key。".into());
            // 只移除旧 Key，保留未知扩展字段；写入失败时仍不把该 Key 交给模型。
            let scrub = (|| -> Result<()> {
                let bytes = std::fs::read(path)?;
                let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
                let mut value: serde_json::Value = serde_json::from_slice(bytes)?;
                if let Some(llm) = value
                    .get_mut("llm")
                    .and_then(serde_json::Value::as_object_mut)
                {
                    llm.remove("api_key");
                }
                crate::run_store::write_json(path, &value)
            })();
            if scrub.is_err() {
                warnings.push(
                    "旧配置暂时不可写，明文清理未完成；该 Key 仍不会被加载，请保存设置后重试。"
                        .into(),
                );
            }
        }
        match keys.read(&cfg.llm.base_url) {
            Ok(Some(value)) => cfg.llm.api_key = value,
            Ok(None) => {}
            Err(error) => warnings.push(format!("本机凭据读取失败，Key 保持为空：{error:#}")),
        }
        (
            cfg,
            if warnings.is_empty() {
                None
            } else {
                Some(warnings.join("\n"))
            },
        )
    }

    /// 系统凭据写入失败不降级明文；配置写入失败时回滚已更新的凭据。
    #[cfg(windows)]
    fn save_with_keys(
        &mut self,
        path: &std::path::Path,
        keys: &impl crate::credentials::KeyStore,
    ) -> Result<()> {
        // 凭据库同样不能写：测试桩的假模型 Key 不应覆盖用户真实 Key。
        if self.ephemeral {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let previous = keys.read(&self.llm.base_url)?;
        keys.write(&self.llm.base_url, &self.llm.api_key)?;
        if let Err(error) = self.save_to_path(path) {
            keys.write(&self.llm.base_url, previous.as_deref().unwrap_or(""))
                .context("配置保存失败，凭据回滚也未完成，请重新保存设置")?;
            return Err(error);
        }
        Ok(())
    }

    /// Windows 恢复保存与普通保存一样遵守系统凭据回滚，只额外允许用户确认覆盖损坏文件。
    #[cfg(windows)]
    fn save_with_keys_recovery(
        &mut self,
        path: &std::path::Path,
        keys: &impl crate::credentials::KeyStore,
    ) -> Result<()> {
        if self.ephemeral {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let previous = keys.read(&self.llm.base_url)?;
        keys.write(&self.llm.base_url, &self.llm.api_key)?;
        if let Err(error) = self.save_to_path_inner(path, true) {
            keys.write(&self.llm.base_url, previous.as_deref().unwrap_or(""))
                .context("配置恢复失败，凭据回滚也未完成，请重新保存设置")?;
            return Err(error);
        }
        Ok(())
    }

    /// 供系统提示词使用的配置摘要（敏感字段脱敏）
    pub fn summary(&self) -> String {
        let key_state = if self.llm.api_key.trim().is_empty() {
            "未填写"
        } else {
            "已填写"
        };
        format!(
            "- 模型后端: {} / {} (API Key: {})\n\
             - 几何工具: {} (exe: {})\n\
             - 网格软件: {} (exe: {})\n\
             - QFLUX 根目录: {}\n\
             - QFLUX 命令: uiToCore={}, partition={}, qcore={}, recombine={}, mpi={}, 核数={}\n\
             - QFLUX 数据时刻: {}；最大残差阈值: {:.1e}\n\
             - 结果场独立回读: {}\n\
             - 环境脚本: {}\n\
             - 工作目录: {}\n\
             - 命令默认执行目录: {}\n\
             - 交付目录: 01_geometry / 02_mesh / 03_project / 04_results\n\
             - 知识库: {}\n\
             - 已启用技能: {}；已启用 MCP: {}",
            self.llm.provider.label(),
            self.llm.active_model(),
            key_state,
            blank(&self.geometry.name, "未配置"),
            blank(&self.geometry.exe, "未配置"),
            blank(&self.mesh.name, "未配置"),
            blank(&self.mesh.exe, "未配置"),
            blank(&self.qflux.root, "未配置"),
            self.qflux.ui_to_core,
            self.qflux.partition,
            self.qflux.qcore,
            self.qflux.recombine,
            blank(&self.qflux.mpi, "串行"),
            self.qflux.cores,
            self.qflux.data_time,
            self.qflux.residual_tolerance,
            blank(&self.qflux.check_exe, "未配置（未回读时不会标记求解完成）"),
            blank(&self.qflux.env_script, "无"),
            self.workspace,
            self.exec_scope.label(),
            if !self.kb_enabled {
                "未启用".to_string()
            } else if self.kb_none {
                "已启用（未选择文档）".to_string()
            } else if self.kb_docs.is_empty() {
                "已启用（全部文档）".to_string()
            } else {
                format!("已启用（{} 篇文档）", self.kb_docs.len())
            },
            if self.enabled_skills.is_empty() {
                "无".to_string()
            } else {
                self.enabled_skills.join(", ")
            },
            {
                let names: Vec<&str> = self
                    .mcp_servers
                    .iter()
                    .filter(|s| s.enabled && !s.command.trim().is_empty())
                    .map(|s| s.name.as_str())
                    .collect();
                if names.is_empty() {
                    "无".to_string()
                } else {
                    names.join(", ")
                }
            },
        )
    }
}

/// 把内存配置相对加载基线的变更合并到磁盘当前 JSON，保留外部扩展字段与并发修改。
fn merge_changed_fields(
    baseline: &serde_json::Value,
    desired: &serde_json::Value,
    current: &mut serde_json::Value,
) {
    match (baseline.as_object(), desired.as_object()) {
        (Some(before), Some(after)) => {
            let Some(target) = current.as_object_mut() else {
                *current = desired.clone();
                return;
            };
            for (key, wanted) in after {
                match before.get(key) {
                    // 未修改字段继续采用磁盘值，避免覆盖外部编辑器或其他实例的新值。
                    Some(original) if original == wanted => {}
                    Some(original) => {
                        let value = target
                            .entry(key.clone())
                            .or_insert_with(|| original.clone());
                        merge_changed_fields(original, wanted, value);
                    }
                    // 新增字段按当前程序值补入；未知字段不会出现在 desired 中，因此保留。
                    None => {
                        target.insert(key.clone(), wanted.clone());
                    }
                }
            }
        }
        _ if baseline != desired => *current = desired.clone(),
        _ => {}
    }
}

/// 为 config.json 保留最近三份原文件备份；备份失败时调用方不得继续覆盖原文件。
fn backup_config(path: &std::path::Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let backups = [".bak", ".bak.1", ".bak.2"].map(|suffix| append_path_suffix(path, suffix));
    for index in (0..backups.len() - 1).rev() {
        let source = &backups[index];
        let destination = &backups[index + 1];
        if source.exists() {
            if destination.exists() {
                std::fs::remove_file(destination)
                    .with_context(|| format!("无法轮转配置备份：{}", destination.display()))?;
            }
            std::fs::rename(source, destination)
                .with_context(|| format!("无法轮转配置备份：{}", source.display()))?;
        }
    }

    let temporary = append_path_suffix(&backups[0], ".tmp");
    if temporary.exists() {
        std::fs::remove_file(&temporary)?;
    }
    let original = std::fs::read(path)
        .with_context(|| format!("无法读取待备份配置文件：{}", path.display()))?;
    #[cfg(windows)]
    let backup_bytes = {
        // 有效旧配置中的明文 Key 不复制进备份；JSON 已损坏时保留原始字节供人工恢复。
        let bytes = original
            .strip_prefix(&[0xEF, 0xBB, 0xBF])
            .unwrap_or(&original);
        match serde_json::from_slice::<serde_json::Value>(bytes) {
            Ok(mut value) => {
                if let Some(llm) = value
                    .get_mut("llm")
                    .and_then(serde_json::Value::as_object_mut)
                {
                    llm.remove("api_key");
                }
                serde_json::to_vec_pretty(&value)?
            }
            Err(_) => original.clone(),
        }
    };
    #[cfg(not(windows))]
    let backup_bytes = original;
    if let Err(error) = std::fs::write(&temporary, backup_bytes) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error).with_context(|| format!("无法备份配置文件：{}", path.display()));
    }
    std::fs::rename(&temporary, &backups[0])
        .with_context(|| format!("无法提交配置备份：{}", backups[0].display()))?;
    Ok(())
}

/// 追加文件名后缀而不替换原扩展名，例如 config.json -> config.json.bak。
fn append_path_suffix(path: &std::path::Path, suffix: &str) -> PathBuf {
    let mut value = path.as_os_str().to_os_string();
    value.push(suffix);
    PathBuf::from(value)
}

fn blank(s: &str, alt: &str) -> String {
    if s.trim().is_empty() {
        alt.to_string()
    } else {
        s.to_string()
    }
}

/// 用户主目录
pub fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 默认工作目录：~/QFluxCases
pub fn default_workspace() -> PathBuf {
    home_dir().join("QFluxCases")
}

/// 启动时只读检测：配置与常见正确用法明显偏离时给出提示，不自动修改任何字段。
///
/// 检查项：
/// - env_script 指向疑似求解器启动器（emag / solver / mpi / run_，且不含 env / setup / license）；
/// - residual_tolerance 比默认 1e-4 放宽 100 倍以上；
/// - exec_scope 为全局完全访问。
pub fn drift_warnings(cfg: &Config) -> Vec<String> {
    let mut warnings = Vec::new();
    let env = cfg.qflux.env_script.trim();
    if !env.is_empty() {
        let name = std::path::Path::new(env)
            .file_name()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let looks_solver = ["emag", "solver", "mpi", "run_"]
            .iter()
            .any(|k| name.contains(k));
        let looks_env = ["env", "setup", "license", "setvars"]
            .iter()
            .any(|k| name.contains(k));
        if looks_solver && !looks_env {
            warnings.push(format!(
                "配置漂移：环境脚本指向疑似求解器启动器「{}」。该字段用于设置环境变量，命令前置执行时可能因缺参报错或提前启动求解器；请改为 setvars/环境脚本，或留空（本次未自动修改）。",
                name
            ));
        }
    }
    let tolerance = cfg.qflux.residual_tolerance;
    let default_tolerance = QFluxConfig::default().residual_tolerance;
    if tolerance.is_finite() && tolerance > default_tolerance * 100.0 {
        warnings.push(format!(
            "配置漂移：残差阈值 {tolerance} 比默认 {default_tolerance} 放宽超过 100 倍，可能把未收敛结果判为通过；请确认它符合当前算例（本次未自动修改）。"
        ));
    }
    if cfg.exec_scope.unrestricted() {
        warnings.push(
            "配置漂移：命令与文件访问范围为「全局（完全访问所有目录）」。若不需要跨目录访问，建议改为案例目录受限模式（本次未自动修改）。"
                .to_string(),
        );
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrip() {
        let cfg = Config::default();
        let text = serde_json::to_string_pretty(&cfg).unwrap();
        let back: Config = serde_json::from_str(&text).unwrap();
        assert_eq!(back.geometry.name, "FreeCAD");
        assert_eq!(back.mesh.name, "Gmsh");
        assert_eq!(back.qflux.cores, DEFAULT_CORES);
        assert_eq!(back.qflux.data_time, 0.0);
        assert_eq!(back.qflux.residual_tolerance, 1e-4);
        assert!(back.always_on_top);
        // ephemeral 是运行时开关，不能出现在 JSON 中，反序列化后必须回到 false。
        assert!(!back.ephemeral);
    }

    /// 测试桩会话的配置不得写回磁盘：临时工作区与假模型只能存在于内存。
    #[test]
    fn ephemeral_config_never_writes_disk() {
        let dir = std::env::temp_dir().join(format!(
            "qfa-ephemeral-{}",
            crate::run_store::unique_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let mut cfg = Config::default();
        cfg.ephemeral = true;
        cfg.workspace = "C:/should-not-be-written".into();
        cfg.save_to_path(&path).unwrap();
        assert!(!path.exists(), "ephemeral 配置不应创建文件");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_fields_fall_back() {
        let text = r#"{"llm":{"api_key":"sk-test"}}"#;
        let cfg: Config = serde_json::from_str(text).unwrap();
        assert_eq!(cfg.llm.api_key, "sk-test");
        assert_eq!(cfg.llm.provider, DEFAULT_PROVIDER);
        assert_eq!(cfg.llm.provider, Provider::OpenAi);
        assert_eq!(cfg.qflux.qcore, "qcore");
        assert_eq!(cfg.qflux.data_time, 0.0);
        assert_eq!(cfg.qflux.residual_tolerance, 1e-4);
        assert_eq!(cfg.geometry.name, "FreeCAD");
    }

    /// P1-E：启动漂移检测只提示，不修改配置；默认配置不应产生噪音。
    #[test]
    fn drift_warnings_are_read_only() {
        let mut cfg = Config::default();
        assert!(drift_warnings(&cfg).is_empty(), "默认配置不应有漂移提示");

        cfg.qflux.env_script =
            r"C:\Program Files\TenFong\TenFong\TF-QFLUX\Core\run_emag_solver.bat".into();
        cfg.qflux.residual_tolerance = 0.02;
        cfg.exec_scope = ExecScope::Global;
        let warnings = drift_warnings(&cfg);
        assert!(warnings.iter().any(|w| w.contains("环境脚本")), "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("残差阈值")), "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("全局")), "{warnings:?}");

        // 只读：检测过程不修改任何字段。
        assert_eq!(cfg.qflux.residual_tolerance, 0.02);
        assert_eq!(cfg.exec_scope, ExecScope::Global);
    }
}

#[cfg(all(test, windows))]
#[path = "config_credentials_tests.rs"]
mod credential_tests;
