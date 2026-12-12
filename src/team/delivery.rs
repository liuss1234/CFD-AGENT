//! 单次交付。模型只给出正文，目录、文件名、执行器及验收由程序决定。
use super::{Action, Task};
use crate::{
    llm::{ToolCall, ToolDef},
    tools::{self, ToolCtx, ToolEv, ToolOut},
};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
    sync::atomic::Ordering,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    content: String,
}

pub(crate) struct Plan {
    role: String,
    root: PathBuf,
    directory: &'static str,
    extension: &'static str,
    description: &'static str,
    runner: Option<Runner>,
}

enum Runner {
    Geometry,
    Mesh(u8),
    Validate(String),
}

fn case_input(root: &Path, input: &str) -> Result<()> {
    let path = Path::new(input);
    ensure!(
        !input.contains(':') && path.components().all(|c| matches!(c, Component::Normal(_))),
        "需要案例内相对路径"
    );
    let canonical = root.join(path).canonicalize()?;
    ensure!(
        canonical.is_file() && canonical.starts_with(root),
        "输入不在案例内"
    );
    let ext = canonical
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    ensure!(
        matches!(ext.as_str(), "qfx" | "cgns" | "msh"),
        "仅支持 QFX、CGNS 或 MSH"
    );
    Ok(())
}

impl Plan {
    pub(super) fn prepare(job: &Task, ctx: &ToolCtx, allow_scripts: bool) -> Result<Option<Self>> {
        let run = job.action == Action::Run;
        ensure!(
            job.input.is_none() || (run && job.role == "solver"),
            "仅 solver/run 可指定 input"
        );
        ensure!(
            job.dimension.is_none()
                || (run && job.role == "mesh" && matches!(job.dimension, Some(2 | 3))),
            "仅 mesh/run 支持 2 或 3 维"
        );
        if job.action == Action::Advice {
            return Ok(None);
        }
        let case = ctx.wf.case_dir.trim();
        ensure!(
            !case.is_empty() && Path::new(case).is_dir(),
            "请先创建或打开案例"
        );
        let root = Path::new(case).canonicalize()?;
        let (directory,extension,description)=match job.role.as_str(){
            "geometry"=>(tools::DIR_GEOMETRY,"py","提交 FreeCAD Python 正文。工作目录为案例根目录，将新几何导出到 01_geometry，避免覆盖旧文件。"),
            "mesh"=>(tools::DIR_MESH,"geo","提交独立 Gmsh .geo 正文，文件位于 02_mesh，输出路径由适配器管理。"),
            "solver"=>(tools::DIR_PROJECT,"json","提交 QFlux 回读验收期望清单 JSON 对象，不能执行求解。"),
            "post"=>(tools::DIR_RESULTS,"py","提交后处理 Python 脚本正文，仅保存。"),
            "optimization"=>(tools::DIR_PROJECT,"json","提交参数方案 JSON 对象，仅保存。"),
            _=>anyhow::bail!("角色无交付权限"),
        };
        let runner = if !run {
            None
        } else {
            Some(match job.role.as_str() {
                "geometry" | "mesh" if !allow_scripts => {
                    anyhow::bail!("专家脚本执行未开启，可改用 save；请勿代为绕过权限")
                }
                "geometry" => Runner::Geometry,
                "mesh" => Runner::Mesh(job.dimension.unwrap_or(3)),
                "solver" => {
                    let input = job.input.as_deref().context("solver/run 需要 input")?;
                    case_input(&root, input)?;
                    Runner::Validate(input.into())
                }
                _ => anyhow::bail!("此角色只允许保存产物"),
            })
        };
        Ok(Some(Self {
            role: job.role.clone(),
            root,
            directory,
            extension,
            description,
            runner,
        }))
    }

    pub(super) fn tool(&self) -> ToolDef {
        ToolDef {
            name: format!("deliver_{}", self.role),
            description: self.description.into(),
            parameters: json!({"type":"object","properties":{"content":{"type":"string","minLength":1,"maxLength":32768}},"required":["content"],"additionalProperties":false}),
        }
    }

    pub(crate) fn commit(self, ctx: &mut ToolCtx, calls: &[ToolCall]) -> Result<ToolOut> {
        ensure!(
            calls.len() == 1 && calls[0].name == self.tool().name,
            "只允许一次本专业交付，未执行任何工具"
        );
        let Submission { content } = serde_json::from_str(&calls[0].arguments)?;
        ensure!(
            !content.trim().is_empty()
                && content.len() <= 32768
                && !content.contains('\0')
                && !content.trim_start().starts_with("```"),
            "交付内容为空、过长或含非法格式"
        );
        if self.extension == "json" {
            let value: Value = serde_json::from_str(&content)?;
            ensure!(
                value.as_object().is_some_and(|v| !v.is_empty()),
                "需要非空 JSON 对象"
            );
        }
        ensure!(!ctx.cancel.load(Ordering::SeqCst), "已取消，未写入");
        ensure!(
            Path::new(ctx.wf.case_dir.trim()).canonicalize()? == self.root,
            "案例已切换"
        );
        let dir = self.root.join(self.directory);
        if !dir.try_exists()? {
            fs::create_dir(&dir)?;
        }
        ensure!(dir.canonicalize()? == dir, "交付目录不可重定向");
        let id = crate::run_store::unique_id();
        let source = format!("{}/{}-{id}.{}", self.directory, self.role, self.extension);
        let path = self.root.join(&source);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        ensure!(fs::read(&path)? == content.as_bytes(), "写入回读不一致");
        let digest = crate::validation::sha256(&path)?;
        (ctx.emit)(ToolEv::Log(format!("专家已保存 {source}")));
        let mut receipt = json!({"role":self.role,"source":source,"sha256":digest,"status":"saved","verified":false});
        let Some(runner) = self.runner else {
            return Ok(ToolOut {
                ok: true,
                content: receipt.to_string(),
            });
        };
        let (name, args) = match runner {
            Runner::Geometry => ("run_geometry", json!({"script":source})),
            Runner::Mesh(dimension) => (
                "run_mesh",
                json!({"input":source,"dimension":dimension,"output":format!("02_mesh/mesh-{id}.msh")}),
            ),
            Runner::Validate(input) => {
                case_input(&self.root, &input)?;
                ("qflux_validate", json!({"input":input,"expected":source}))
            }
        };
        if ctx.cancel.load(Ordering::SeqCst) {
            receipt["status"] = json!("cancelled_before_run");
            return Ok(ToolOut {
                ok: false,
                content: receipt.to_string(),
            });
        }
        // 只给本次默认 Gmsh 适配器和回读进程注入环境，不改变主进程和自定义命令。
        let mut cfg = ctx.cfg.clone();
        if name == "run_mesh"
            && (cfg.mesh.args_template.is_empty()
                || cfg.mesh.args_template == crate::config::DEFAULT_MESH_ARGS)
            && std::env::var_os("GMSH_HOME").is_none()
        {
            let home = Path::new(ctx.wf.case_dir.trim())
                .join(self.directory)
                .join(format!(".gmsh-{id}"));
            fs::create_dir(&home)?;
            cfg.mesh.gmsh_home = Some(home.to_string_lossy().into_owned());
        }
        let mut runtime = ToolCtx {
            cfg: &mut cfg,
            wf: ctx.wf,
            cancel: ctx.cancel,
            emit: ctx.emit,
        };
        let (output, trace) = tools::execute_traced(name, &args.to_string(), &mut runtime);
        let (evidence, record) = trace.context("本次工具缺少执行记录，请先检查产物，勿重复执行")?;
        receipt["tool"] = json!(name);
        let verified = output.ok
            && evidence
                .artifacts
                .iter()
                .any(|a| a.verified && (name == "qflux_validate" || a.created_or_updated));
        receipt["verified"] = json!(verified);
        receipt["status"] = json!(if verified {
            "verified"
        } else if output.ok {
            "unverified"
        } else {
            "failed"
        });
        receipt["artifacts"] = json!(evidence
            .artifacts
            .iter()
            .filter(|a| a.verified)
            .take(4)
            .map(|a| &a.path)
            .collect::<Vec<_>>());
        for key in ["cells", "nodes", "dimension", "faces", "solids", "min_sicn"] {
            if let Some(v) = evidence.metrics.get(key).filter(|v| v.is_number()) {
                receipt[key] = v.clone();
            }
        }
        receipt["record"] = json!(record.and_then(|p| p
            .strip_prefix(ctx.wf.case_dir.trim())
            .ok()
            .map(|p| p.to_string_lossy().replace('\\', "/"))));
        if receipt["record"].is_null() {
            receipt["warning"] = json!("记录未保存，请检查现场，勿重跑");
        }
        if !output.ok {
            let lines = output.content.lines();
            let reason = lines
                .clone()
                .find(|s| {
                    s.contains("校验未通过") || s.starts_with("Error") || s.starts_with("结果：")
                })
                .or_else(|| {
                    lines
                        .rev()
                        .find(|s| !s.trim().is_empty() && !s.starts_with("提示："))
                })
                .unwrap_or("执行失败");
            receipt["error"] = json!(reason.chars().take(220).collect::<String>());
        }
        Ok(ToolOut {
            ok: verified,
            content: receipt.to_string(),
        })
    }
}

/// 聊天气泡突出执行状态与路径，完整回执保留在本轮工具消息中。
pub(crate) fn summary(receipt: &Value) -> Option<String> {
    if let Some(items) = receipt["results"].as_array() {
        return Some(
            items
                .iter()
                .map(|item| {
                    let status = match item["status"].as_str() {
                        Some("verified") => "回读通过",
                        Some("reused") => "已复用",
                        Some("saved") => "已保存",
                        Some("blocked") => "依赖未满足",
                        Some("cancelled" | "cancelled_before_run") => "已取消",
                        Some("budget") => "预算不足",
                        _ => "未通过",
                    };
                    format!("{} {status}", item["role"].as_str().unwrap_or("?"))
                })
                .collect::<Vec<_>>()
                .join(" · "),
        );
    }
    if receipt["status"] == "reused" {
        return Some(format!("已复用 · {}", receipt["artifacts"][0].as_str()?));
    }
    let source = receipt["source"].as_str()?;
    let text = match receipt["status"].as_str()? {
        "saved" => format!("已保存，未执行 · {source}"),
        "verified" => {
            let path = receipt["artifacts"][0].as_str().unwrap_or(source);
            if let Some(cells) = receipt["cells"].as_u64() {
                format!("网格回读通过 · {cells} 单元 · {path}")
            } else {
                format!("独立回读通过 · {path}")
            }
        }
        "cancelled_before_run" => format!("已取消执行 · {source}"),
        "failed" => format!(
            "执行失败 · {} · {source}",
            receipt["error"].as_str().unwrap_or("请查看记录")
        ),
        _ => format!("未验收 · {source}"),
    };
    Some(text)
}

#[cfg(test)]
pub(crate) fn exercise(
    ctx: &mut ToolCtx,
    role: &str,
    action: &str,
    calls: &[ToolCall],
    allow: bool,
) -> Result<ToolOut> {
    let job = serde_json::from_value(json!({"role":role,"action":action,"task":"fixture"}))?;
    Plan::prepare(&job, ctx, allow)?.unwrap().commit(ctx, calls)
}
