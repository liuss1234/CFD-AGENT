//! 离线结构预检：只做图编译，不读取用户配置、不运行工具、不生成求解任务。
use super::{valid_id, Action, Catalog, BUILTIN, SCHEMA};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::OsString,
    fs::File,
    io::Read,
    path::Path,
};

const MAX_BYTES: u64 = 1024 * 1024;
const MAX_STEPS: usize = 512;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    schema: u32,
    workers: Vec<Worker>,
    steps: Vec<Step>,
}

/// 声明式节点快照，不包含主机地址或登录信息，也不是在线/许可证证明。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Worker {
    id: String,
    offers: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    id: String,
    uses: String,
    worker: String,
    // 引用上游步骤 ID；按动作的输入端口顺序匹配，允许分支与汇合。
    inputs: Vec<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct Transfer {
    pub producer: String,
    pub from: String,
    pub to: String,
    pub artifact_type: String,
}

#[derive(Debug, Serialize)]
pub(super) struct Check {
    pub order: Vec<String>,
    pub required_transfers: Vec<Transfer>,
}

fn index_actions(catalog: &Catalog) -> BTreeMap<String, &Action> {
    let mut actions = BTreeMap::new();
    for provider in &catalog.providers {
        for action in &provider.actions {
            actions.insert(format!("{}/{}", provider.id, action.id), action);
        }
    }
    actions
}

/// 输入是显式传入的两个文档。即使验证通过，返回值也没有执行权限。
pub(super) fn check(route: &str, extension: Option<&str>) -> Result<Check> {
    let mut catalog = Catalog::parse(BUILTIN)?;
    if let Some(json) = extension {
        catalog.providers.extend(Catalog::parse(json)?.providers);
    }
    catalog.validate()?;
    let actions = index_actions(&catalog);
    let route: Route = serde_json::from_str(route).context("工作流格式错误")?;
    ensure!(
        route.schema == SCHEMA,
        "不支持的工作流版本：{}",
        route.schema
    );
    let steps = &route.steps;
    ensure!(
        (1..=MAX_STEPS).contains(&steps.len()),
        "工作流必须包含 1 至 {MAX_STEPS} 步"
    );

    let mut workers = BTreeMap::new();
    for w in &route.workers {
        let mut offers = BTreeSet::new();
        for name in &w.offers {
            ensure!(
                actions.contains_key(name),
                "节点 {} 引用了未声明的动作：{name}",
                w.id
            );
            ensure!(
                offers.insert(name.as_str()),
                "节点 {} 的动作重复：{name}",
                w.id
            );
        }
        ensure!(
            valid_id(&w.id) && workers.insert(&w.id, offers).is_none(),
            "节点编号非法或重复：{}",
            w.id
        );
    }

    let mut by_id = BTreeMap::new();
    let mut remaining = Vec::new();
    let mut ready = VecDeque::new();
    for (i, s) in steps.iter().enumerate() {
        ensure!(
            valid_id(&s.id) && by_id.insert(&s.id, i).is_none(),
            "步骤编号非法或重复：{}",
            s.id
        );
        let a = actions
            .get(&s.uses)
            .with_context(|| format!("步骤 {} 的动作未声明：{}", s.id, s.uses))?;
        let offers = workers
            .get(&s.worker)
            .with_context(|| format!("步骤 {} 的节点不存在：{}", s.id, s.worker))?;
        ensure!(
            offers.contains(s.uses.as_str()),
            "步骤 {}：节点 {} 不提供 {}",
            s.id,
            s.worker,
            s.uses
        );
        ensure!(
            a.inputs.len() == s.inputs.len(),
            "步骤 {} 需要 {} 个输入，实际 {} 个",
            s.id,
            a.inputs.len(),
            s.inputs.len()
        );
        remaining.push(s.inputs.len());
        if s.inputs.is_empty() {
            ready.push_back(i);
        }
    }

    let mut downstream = vec![Vec::new(); steps.len()];
    let mut transfer_keys = BTreeSet::new();
    let mut required_transfers = Vec::new();
    for (i, s) in steps.iter().enumerate() {
        let expected = &actions[&s.uses].inputs;
        for (from, need) in s.inputs.iter().zip(expected) {
            let &j = by_id
                .get(from)
                .with_context(|| format!("步骤 {} 的上游不存在：{from}", s.id))?;
            let parent = &steps[j];
            let actual = &actions[&parent.uses].output;
            ensure!(
                actual == need,
                "{from} → {} 类型不匹配：产出 {actual}，要求 {need}。请显式选择转换动作",
                s.id
            );
            if actual.starts_with("session:") {
                // 相同类型名不等于能共享宿主句柄。动作编号已在目录中校验为「软件/动作」。
                ensure!(
                    parent.worker == s.worker,
                    "{from} → {} 不能跨节点传递原生会话",
                    s.id
                );
                ensure!(
                    parent.uses.split('/').next() == s.uses.split('/').next(),
                    "{from} → {} 不能跨软件传递原生会话，请先导出文件",
                    s.id
                );
            } else if parent.worker != s.worker {
                // 同一份产物被同一目的节点的多个步骤使用时，只需交接一次。
                if transfer_keys.insert((from, &s.worker)) {
                    required_transfers.push(Transfer {
                        producer: from.clone(),
                        from: parent.worker.clone(),
                        to: s.worker.clone(),
                        artifact_type: actual.clone(),
                    });
                }
            }
            downstream[j].push(i);
        }
    }

    // 相同输入总是得到相同的拓扑顺序；未解决的依赖不能被当作待执行任务。
    let mut order = Vec::new();
    while let Some(i) = ready.pop_front() {
        order.push(steps[i].id.clone());
        for &next in &downstream[i] {
            remaining[next] -= 1;
            if remaining[next] == 0 {
                ready.push_back(next);
            }
        }
    }
    ensure!(order.len() == steps.len(), "工作流存在循环依赖");
    Ok(Check {
        order,
        required_transfers,
    })
}

fn read_document(path: &Path) -> Result<String> {
    ensure!(path.is_file(), "不是普通文件：{}", path.display());
    let mut data = String::new();
    File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut data)?;
    ensure!(data.len() as u64 <= MAX_BYTES, "单个预检文件不能超过 1 MiB");
    Ok(data.strip_prefix('\u{feff}').unwrap_or(&data).to_owned())
}

/// 在桌面配置和模型初始化之前调用。错误和成功均输出可机读 JSON。
pub(crate) fn cli(args: &[OsString]) -> i32 {
    let result = (|| -> Result<Check> {
        ensure!(
            (1..=2).contains(&args.len()),
            "用法：--check-pipeline 工作流.json [附加能力目录.json]"
        );
        let route = read_document(Path::new(&args[0]))?;
        let extra = args
            .get(1)
            .map(|s| read_document(Path::new(s)))
            .transpose()?;
        check(&route, extra.as_deref())
    })();
    let (code, out) = match result {
        Ok(plan) => (
            0,
            serde_json::json!({"schema":SCHEMA,"status":"structure_valid","executable":false,"plan":plan}),
        ),
        Err(e) => (
            2,
            serde_json::json!({"schema":SCHEMA,"status":"invalid","executable":false,"error":format!("{e:#}")}),
        ),
    };
    println!("{out}");
    code
}
