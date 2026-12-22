//! 软件能力目录。只声明输入、输出和可选表单，不装载代码、探测环境或授权执行。
//! CLI 的附加清单仅在本次校验中生效，不能改动工作台使用的只读目录。
mod check;
pub(crate) mod execution;
pub(crate) mod qflux;
#[cfg(test)]
mod tests;

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, sync::OnceLock};

const SCHEMA: u32 = 1;
const MAX_ID: usize = 96;
const BUILTIN: &str = include_str!("builtin.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Window,
    Batch,
}

/// 现有工作台的声明式表单。key 保持自动化控件 ID 不变，不作为执行入口。
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SolverForm {
    pub key: String,
    pub bridge: String,
    pub format: String,
    pub modes: Vec<Mode>,
    pub field: String,
    pub options: Vec<String>,
    pub note: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    schema: u32,
    providers: Vec<Provider>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Provider {
    id: String,
    solver_form: Option<SolverForm>,
    actions: Vec<Action>,
}

/// 一款软件可以有多个动作，工作流只引用「软件 ID / 动作 ID」。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    id: String,
    inputs: Vec<String>,
    output: String,
}

fn valid_id(id: &str) -> bool {
    id.len() <= MAX_ID
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"._-+".contains(&ch))
}

/// 类型名包含作用域和版本。会话不能像文件一样在机器间复制。
fn valid_type(value: &str) -> bool {
    let Some(("file" | "session", kind)) = value.split_once(':') else {
        return false;
    };
    let Some((name, version)) = kind.rsplit_once(".v") else {
        return false;
    };
    valid_id(name)
        && version
            .parse::<u16>()
            .is_ok_and(|v| v > 0 && v.to_string() == version)
}

impl Catalog {
    fn parse(json: &str) -> Result<Self> {
        let catalog: Catalog = serde_json::from_str(json).context("能力目录格式错误")?;
        ensure!(
            catalog.schema == SCHEMA,
            "不支持的能力目录版本：{}",
            catalog.schema
        );
        ensure!(!catalog.providers.is_empty(), "能力目录为空");
        Ok(catalog)
    }

    /// 附加目录与内置目录一并检查，禁止大小写别名和重复定义覆盖原有插件。
    fn validate(&self) -> Result<()> {
        let mut ids = BTreeSet::new();
        let mut controls = BTreeSet::new();
        for p in &self.providers {
            ensure!(
                valid_id(&p.id) && ids.insert(p.id.to_ascii_lowercase()),
                "软件编号非法或重复：{}",
                p.id
            );
            ensure!(
                !p.actions.is_empty() || p.solver_form.is_some(),
                "{} 未声明动作或表单",
                p.id
            );
            if let Some(f) = &p.solver_form {
                ensure!(
                    valid_id(&f.key) && controls.insert(&f.key),
                    "表单标识非法或重复：{}",
                    f.key
                );
                ensure!(
                    !f.modes.is_empty()
                        && !f.options.is_empty()
                        && f.options.iter().all(|x| !x.trim().is_empty())
                        && !f.field.trim().is_empty(),
                    "{} 的表单缺少模式或选项",
                    p.id
                );
            }
            let mut actions = BTreeSet::new();
            for a in &p.actions {
                ensure!(
                    valid_id(&a.id) && actions.insert(&a.id),
                    "{} 的动作非法或重复：{}",
                    p.id,
                    a.id
                );
                ensure!(
                    valid_type(&a.output) && a.inputs.iter().all(|t| valid_type(t)),
                    "{}/{} 的产物类型或版本非法",
                    p.id,
                    a.id
                );
            }
        }
        Ok(())
    }

    fn forms(&self) -> impl Iterator<Item = (&str, &SolverForm)> {
        self.providers
            .iter()
            .filter_map(|p| Some((p.id.as_str(), p.solver_form.as_ref()?)))
    }
}

/// 旧方案界面只读取随程序发布的目录。此处不扫描案例、外部目录或网络。
pub(crate) fn solver_forms() -> impl Iterator<Item = (&'static str, &'static SolverForm)> {
    builtin().forms()
}

fn builtin() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let catalog = Catalog::parse(BUILTIN).expect("内置能力目录格式错误");
        catalog.validate().expect("内置能力目录不完整");
        catalog
    })
}

pub(crate) use check::cli;
