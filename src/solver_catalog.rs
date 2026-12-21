//! 桌面求解器目录与方案数据。声明可配置项不等于注册执行器。
//! 本模块不持有运行句柄、模型配置或发送通道；草稿不是可执行工作流。

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const MAX_CORES: u32 = 1024;
pub const MAX_STEPS: u32 = 10_000_000;
const MAX_FILE: u64 = 64 * 1024;
const SCHEMA: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Solver {
    #[serde(rename = "TF-QFLUX")]
    Qflux,
    Fluent,
    #[serde(rename = "STAR-CCM+")]
    Star,
    #[serde(rename = "OpenFOAM")]
    Foam,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Window,
    Batch,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Window => "原生窗口",
            Self::Batch => "后台求解",
        }
    }
}

/// 声明式表单：所有求解器共用资源项；模式、专属选项和限制由目录提供。
pub struct Descriptor {
    pub solver: Solver,
    pub name: &'static str,
    pub bridge: &'static str,
    pub format: &'static str,
    pub modes: &'static [Mode],
    pub field: &'static str,
    pub options: &'static [&'static str],
    pub note: &'static str,
}

const BOTH: &[Mode] = &[Mode::Window, Mode::Batch];
pub const CATALOG: &[Descriptor] = &[
    Descriptor {
        solver: Solver::Qflux,
        name: "TF-QFLUX",
        bridge: "MCP · qfxPyApi · QSolver",
        format: "QFX + DAT",
        modes: BOTH,
        field: "宿主策略",
        options: &["独立工程副本", "复用已核验的窗口"],
        note: "继续使用现有 QFLUX 助手。原生窗口操作前仍需核验宿主、工程归属和空闲状态。",
    },
    Descriptor {
        solver: Solver::Fluent,
        name: "Fluent",
        bridge: "PyFluent · gRPC",
        format: "CAS + DAT",
        modes: BOTH,
        field: "会话类型",
        options: &["独立会话", "连接已有会话"],
        note: "需重新映射区域、材料与边界。QFX 不是 Fluent 工程，保存草稿不会转换文件。",
    },
    Descriptor {
        solver: Solver::Star,
        name: "STAR-CCM+",
        bridge: "Simulation Operations · Java",
        format: "SIM",
        modes: BOTH,
        field: "工程来源",
        options: &["模板副本", "已有 SIM 副本"],
        note: "需核对模板、连续体、区域和接口映射，并验证原生场景与图表导出。",
    },
    Descriptor {
        solver: Solver::Foam,
        name: "OpenFOAM",
        bridge: "字典文件 · function objects",
        format: "Case 目录",
        modes: &[Mode::Batch],
        field: "发行版",
        options: &["待确认", "Foundation", "OpenCFD"],
        note: "需确认发行版、场量维度和压力基准。外部可视化不能代替要求的原生窗口出图。",
    },
];

impl Solver {
    pub fn descriptor(self) -> &'static Descriptor {
        CATALOG
            .iter()
            .find(|item| item.solver == self)
            .expect("求解器目录完整")
    }

    pub fn status(self) -> &'static str {
        match self {
            Self::Qflux => "现有后端",
            _ => "待接入",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub backend: Solver,
    pub mode: Mode,
    pub option: String,
    pub cores: u32,
    pub iterations: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    backend: Solver,
    pub case_id: String,
    location_id: String,
}

impl Source {
    /// 不导出用户目录。不同工作区可能有同名案例，不可仅凭目录名回填。
    pub fn from_root(root: &Path) -> Self {
        use sha2::{Digest, Sha256};
        Self {
            backend: Solver::Qflux,
            case_id: source_id(Some(root)).unwrap_or_else(|| "未命名".into()),
            location_id: format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    schema: u32,
    executable: bool,
    pub id: String,
    pub name: String,
    // 只记录来源标识；不得用草稿里的字符串打开工程或指定命令路径。
    pub source: Option<Source>,
    pub target: Target,
}

pub fn source_id(root: Option<&Path>) -> Option<String> {
    root?.file_name()?.to_str().map(str::to_owned)
}

impl Plan {
    pub fn new(root: Option<&Path>, solver: Solver, cores: u32, iterations: u32) -> Self {
        let source = root.map(Source::from_root);
        let name = source
            .as_ref()
            .map(|s| s.case_id.as_str())
            .map(crate::store::display_name)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "新计算方案".into());
        let spec = solver.descriptor();
        Self {
            schema: SCHEMA,
            executable: false,
            id: crate::run_store::unique_id(),
            name: name.chars().take(65).collect(),
            source,
            target: Target {
                backend: solver,
                mode: spec.modes[0],
                option: spec.options[0].into(),
                cores: cores.clamp(1, MAX_CORES),
                iterations: iterations.clamp(1, MAX_STEPS),
            },
        }
    }

    /// 只迁移公共资源参数；切换软件不能沿用另一家软件的原生选项。
    pub fn switch(&mut self, solver: Solver) {
        if solver != self.target.backend {
            let spec = solver.descriptor();
            self.target.backend = solver;
            self.target.option = spec.options[0].into();
            if !spec.modes.contains(&self.target.mode) {
                self.target.mode = spec.modes[0];
            }
        }
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.schema == SCHEMA && !self.executable,
            "不兼容的方案版本或类型"
        );
        ensure!(
            !self.id.is_empty()
                && self.id.len() <= 96
                && self.id.bytes().all(|c| c.is_ascii_digit() || c == b'-'),
            "无效的方案编号"
        );
        ensure!(
            !self.name.trim().is_empty() && self.name.chars().count() <= 65,
            "请输入 1–65 个字符的名称"
        );
        let t = &self.target;
        let spec = t.backend.descriptor();
        ensure!(
            (1..=MAX_CORES).contains(&t.cores) && (1..=MAX_STEPS).contains(&t.iterations),
            "核数或迭代步超出范围"
        );
        ensure!(
            spec.modes.contains(&t.mode) && spec.options.contains(&t.option.as_str()),
            "求解器选项不兼容"
        );
        Ok(())
    }

    /// 一个方案一个 JSON。仅允许更新打开时的同一版本，损坏和未知版本不能静默覆盖。
    pub fn save(&self, dir: &Path, original: Option<&Self>) -> Result<()> {
        self.validate()?;
        let file = dir.join(format!("{}.json", self.id));
        if let Some(old) = original {
            ensure!(
                self.id == old.id && self.source == old.source && Self::read(&file)? == *old,
                "草稿来源或磁盘内容已改变，请刷新后重新编辑"
            );
        } else {
            ensure!(!file.try_exists()?, "目标方案已存在");
        }
        crate::atomic_file::atomic_write(&file, &serde_json::to_vec_pretty(self)?)
    }

    fn read(path: &Path) -> Result<Self> {
        let meta = path.symlink_metadata()?;
        ensure!(meta.is_file() && meta.len() <= MAX_FILE, "无效的方案文件");
        let draft: Self = serde_json::from_slice(&std::fs::read(path)?)?;
        draft.validate()?;
        ensure!(
            path.file_stem().and_then(|s| s.to_str()) == Some(&draft.id),
            "文件名与方案不匹配"
        );
        Ok(draft)
    }

    pub fn list(dir: &Path) -> Result<(Vec<Self>, usize)> {
        let mut items = Vec::new();
        let mut invalid = 0;
        if dir.try_exists()? {
            for entry in std::fs::read_dir(dir).context("读取方案目录")? {
                let file = entry?.path();
                if file.extension().is_some_and(|s| s == "json") {
                    match Self::read(&file) {
                        Ok(item) => items.push(item),
                        Err(_) => invalid += 1,
                    }
                }
            }
            items.sort_by(|a, b| b.id.cmp(&a.id));
        }
        Ok((items, invalid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_backend_never_inherits_an_unsupported_mode() {
        let mut p = Plan::new(
            Some(Path::new("project/20260508-1000_pipe")),
            Solver::Qflux,
            8,
            300,
        );
        for d in CATALOG {
            p.switch(d.solver);
            assert_eq!(p.target.option, d.options[0]);
            p.validate().unwrap();
            assert_eq!(p.source.as_ref().unwrap().case_id, "20260508-1000_pipe");
            assert_ne!(
                p.source,
                Some(Source::from_root(Path::new("other/20260508-1000_pipe")))
            );
            assert_eq!(p.target.cores, 8);
            assert!(!p.executable);
        }
        assert_eq!(p.target.mode, Mode::Batch);
        p.target.mode = Mode::Window;
        assert!(p.validate().is_err());
        p.target.mode = Mode::Batch;
        p.target.option = "独立会话".into();
        assert!(p.validate().is_err());
    }

    #[test]
    fn saved_json_is_inert_and_stale_or_invalid_edits_are_refused() {
        let dir = std::env::temp_dir().join(crate::run_store::unique_id());
        let original = Plan::new(Some(Path::new("cfd")), Solver::Fluent, 6, 500);
        original.save(&dir, None).unwrap();
        let mut p = original.clone();
        p.switch(Solver::Star);
        p.save(&dir, Some(&original)).unwrap();
        assert!(original.save(&dir, Some(&original)).is_err());
        assert!(original.save(&dir, None).is_err());
        assert!(!serde_json::to_value(&p).unwrap()["executable"]
            .as_bool()
            .unwrap());
        std::fs::write(dir.join("invalid.json"), b"{bad").unwrap();
        assert_eq!(Plan::list(&dir).unwrap(), (vec![p.clone()], 1));
        p.target.cores = 0;
        assert!(p.validate().is_err());
        p.target.cores = 2;
        p.id = "../bad".into();
        assert!(p.save(&dir, None).is_err());
        std::fs::remove_file(dir.join("invalid.json")).unwrap();
        std::fs::remove_file(dir.join(format!("{}.json", original.id))).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
