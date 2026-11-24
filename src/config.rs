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
/// 默认是否展示中间过程（模型推理 / 工具调用）；关闭时只交付关键结果
pub const DEFAULT_SHOW_PROCESS: bool = false;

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
    /// 求解阶段墙钟超时（分钟），0 表示不限时（默认，适配长时运算）
    pub solve_timeout_mins: u64,
    /// MCP 控制类工具执行前，若检测到 QFLUX 宿主未运行，自动以 `QFLUX.exe --lc` 拉起宿主
    pub auto_host: bool,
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
            solve_timeout_mins: 0,
            auto_host: true,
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
/// 命令默认执行目录的范围
///
/// - `Case`：当前案例目录（未创建案例时回退到案例根目录）
/// - `Global`：全局工作目录（即案例根目录，跨案例操作时使用）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecScope {
    /// 当前案例目录（默认）
    #[default]
    Case,
    /// 全局工作目录
    Global,
}

impl ExecScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Case => "当前案例目录",
            Self::Global => "全局工作目录（案例根目录）",
        }
    }
}

/// 智能体全部可持久化配置
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub llm: LlmConfig,
    pub geometry: ToolPaths,
    pub mesh: ToolPaths,
    pub qflux: QFluxConfig,
    /// 工作目录：案例都创建在这里
    pub workspace: String,
    /// run_command 未指定 cwd 时的默认执行目录范围
    pub exec_scope: ExecScope,
    /// 悬浮窗是否置顶
    pub always_on_top: bool,
    /// 界面风格（深色 / 亮色）
    pub theme: Theme,
    /// 对话区是否展示中间过程（模型推理与工具调用）
    pub show_process: bool,
    /// 已启用技能的目录名（对应 %APPDATA%\QFluxAgent\skills\<name>）
    pub enabled_skills: Vec<String>,
    /// 外部 MCP 服务器列表
    pub mcp_servers: Vec<McpServer>,
    /// 额外允许 run_command 执行的程序（命令行名或绝对路径）。
    /// 默认清单已包含几何/网格/QFLUX/MCP 程序与 python 等解释器，这里用于显式放行其他工具。
    pub extra_programs: Vec<String>,
    /// 通用命令墙钟超时（分钟），0 表示不限时；默认 30
    pub command_timeout_mins: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            llm: LlmConfig::default(),
            geometry: ToolPaths::geometry_default(),
            mesh: ToolPaths::mesh_default(),
            qflux: QFluxConfig::default(),
            workspace: default_workspace().to_string_lossy().to_string(),
            exec_scope: ExecScope::default(),
            always_on_top: true,
            theme: DEFAULT_THEME,
            show_process: DEFAULT_SHOW_PROCESS,
            enabled_skills: Vec::new(),
            mcp_servers: Vec::new(),
            extra_programs: Vec::new(),
            command_timeout_mins: 30,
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

    /// 读取配置；文件缺失或损坏时回退默认值，并返回提示信息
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
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Config>(&text) {
                Ok(cfg) => (cfg, None),
                Err(e) => (
                    Self::default(),
                    Some(format!("配置文件解析失败，已使用默认配置：{e}")),
                ),
            },
            Err(e) => (
                Self::default(),
                Some(format!("读取配置文件失败，已使用默认配置：{e}")),
            ),
        }
    }

    /// 写入配置文件
    pub fn save(&self) -> Result<()> {
        #[cfg(windows)]
        {
            return self.save_with_keys(&Self::path(), &crate::credentials::WindowsKeys::default());
        }
        #[cfg(not(windows))]
        self.save_to_path(&Self::path())
    }

    fn save_to_path(&self, path: &std::path::Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("无法创建配置目录: {}", dir.display()))?;
        }
        crate::run_store::write_json(path, &serde_json::to_value(self)?)
            .with_context(|| format!("写入配置失败: {}", path.display()))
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
                let mut value: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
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
        &self,
        path: &std::path::Path,
        keys: &impl crate::credentials::KeyStore,
    ) -> Result<()> {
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
}

#[cfg(all(test, windows))]
#[path = "config_credentials_tests.rs"]
mod credential_tests;
