//! 桌面求解器目录与方案数据。声明可配置项不等于注册执行器。
//! 本模块不持有运行句柄、模型配置或发送通道；草稿不是可执行工作流。

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const MAX_CORES: u32 = 1024;
pub const MAX_STEPS: u32 = 10_000_000;
const MAX_FILE: u64 = 64 * 1024;
const SCHEMA: u32 = 1;

pub(crate) use crate::pipeline::Mode;
use crate::pipeline::SolverForm;

// 这是旧版草稿和现有执行器的兼容标识，不是新软件的枚举表。
const QFLUX: &str = "TF-QFLUX";

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Window => "原生窗口",
            Self::Batch => "后台求解",
        }
    }
}

/// 仅持有经过验证的内置表单。落盘仍为原来的字符串，不能从草稿注入动作或命令。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Solver {
    id: &'static str,
    form: &'static SolverForm,
}

pub fn catalog() -> impl Iterator<Item = Solver> {
    crate::pipeline::solver_forms().map(|(id, form)| Solver { id, form })
}

impl Solver {
    pub fn lookup(id: &str) -> Option<Self> {
        catalog().find(|s| s.id == id)
    }

    pub fn name(self) -> &'static str {
        self.id
    }

    pub fn descriptor(self) -> &'static SolverForm {
        self.form
    }

    /// 声明表单不代表可运行。只有原有 TF-QFLUX 可进入旧助手的核对流程。
    pub fn is_qflux(self) -> bool {
        self.id == QFLUX
    }

    pub fn status(self) -> &'static str {
        if self.is_qflux() {
            "现有后端"
        } else if self.name() == "STAR-CCM+" {
            "本机 SIM 批算 · 从工作台单独启动"
        } else {
            "待接入"
        }
    }
}

// 引用指向内置目录而非 JSON 缓冲区，反序列化时只用输入标识查表。
impl<'de> Deserialize<'de> for Solver {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        let id = String::deserialize(reader)?;
        Self::lookup(&id).ok_or_else(|| serde::de::Error::custom(format!("未知求解器：{id}")))
    }
}

impl Serialize for Solver {
    fn serialize<S: serde::Serializer>(&self, writer: S) -> Result<S::Ok, S::Error> {
        writer.serialize_str(self.id)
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
            backend: Solver::lookup(QFLUX).expect("内置 QFLUX 表单缺失"),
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
                option: spec.options[0].clone(),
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
            self.target.option = spec.options[0].clone();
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
            spec.modes.contains(&t.mode) && spec.options.contains(&t.option),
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
    fn v1_drafts_keep_wire_names_and_only_original_qflux_gets_a_backend() {
        for (id, key, mode, option) in [
            ("TF-QFLUX", "Qflux", "window", "独立工程副本"),
            ("Fluent", "Fluent", "window", "独立会话"),
            ("STAR-CCM+", "Star", "window", "模板副本"),
            ("OpenFOAM", "Foam", "batch", "待确认"),
        ] {
            let old = serde_json::json!({
                "schema":1,"executable":false,"id":"1-10","name":"兼容性核对",
                "source":{"backend":"TF-QFLUX","case_id":"pipe","location_id":"old"},
                "target":{"backend":id,"mode":mode,"option":option,"cores":2,"iterations":50}
            });
            let draft: Plan = serde_json::from_value(old.clone()).unwrap();
            draft.validate().unwrap();
            assert_eq!(draft.target.backend.descriptor().key, key);
            assert_eq!(draft.target.backend.is_qflux(), id == "TF-QFLUX");
            assert_eq!(serde_json::to_value(draft).unwrap(), old);
        }
        assert!(serde_json::from_str::<Solver>(r#""Unknown""#).is_err());
        assert!(serde_json::from_str::<Solver>(r#""Gmsh""#).is_err());
    }

    #[test]
    fn switching_backend_never_inherits_an_unsupported_mode() {
        let mut p = Plan::new(
            Some(Path::new("project/20260508-1000_pipe")),
            Solver::lookup(QFLUX).unwrap(),
            8,
            300,
        );
        for solver in catalog() {
            p.switch(solver);
            assert_eq!(p.target.option, solver.descriptor().options[0]);
            p.validate().unwrap();
            assert_eq!(p.source.as_ref().unwrap().case_id, "20260508-1000_pipe");
            assert_ne!(
                p.source,
                Some(Source::from_root(Path::new("other/20260508-1000_pipe")))
            );
            assert_eq!(p.target.cores, 8);
            assert!(!p.executable);
        }
        // 新增目录项或调整排序不应影响 OpenFOAM 专属断言。
        p.switch(Solver::lookup("OpenFOAM").unwrap());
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
        let original = Plan::new(
            Some(Path::new("cfd")),
            Solver::lookup("Fluent").unwrap(),
            6,
            500,
        );
        original.save(&dir, None).unwrap();
        let mut p = original.clone();
        p.switch(Solver::lookup("STAR-CCM+").unwrap());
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
