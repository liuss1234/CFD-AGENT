//! Only typed, bounded actions are schedulable. The model never supplies a command,
//! an executable, or an engineering constant. Replay requires no model or installation.
use super::*;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Node {
    Survey,
    NarrowGap,
    Baseline,
    VolumeMismatch,
    Remesh,
    CheckMesh,
}

struct Agenda {
    pending: VecDeque<Node>,
    done: Vec<Node>,
}
impl Agenda {
    fn new() -> Self {
        Self {
            pending: VecDeque::from([Node::Survey, Node::Baseline, Node::CheckMesh]),
            done: vec![],
        }
    }
    fn next(&mut self) -> Option<Node> {
        let node = self.pending.pop_front()?;
        self.done.push(node);
        Some(node)
    }
    // Splice in a repair before the quality gate. Never retry the same mesh or a solve.
    fn react(&mut self, issue: Node) -> Result<()> {
        use Node::*;
        match (self.done.last(), issue) {
            (Some(Survey), NarrowGap) => {
                ensure!(self.pending.pop_front() == Some(Baseline), "网格计划冲突")
            }
            (Some(Baseline), VolumeMismatch) => (),
            _ => bail!("禁止重复修复或越过前置检查"),
        }
        ensure!(self.pending.front() == Some(&CheckMesh), "缺失质量复核");
        self.pending.push_front(Remesh);
        self.pending.push_front(issue);
        Ok(())
    }
}

pub(super) fn mesh(
    root: &Path,
    task: &intent::Intent,
    f: &Value,
    hash: &str,
    notify: &dyn Fn(&'static str),
) -> Result<(Value, Value, Value)> {
    use Node::*;
    publish_bytes(&root.join("writer.py"), WRITER)?;
    let mut queue = Agenda::new();
    let mut fix = Value::Null;
    let mut rejected = Value::Null;
    while let Some(node) = queue.next() {
        notify(match node {
            Survey => "分析几何风险",
            NarrowGap => "发现窄隙，检索网格处置方法",
            VolumeMismatch => "体积偏差超限，保留拒收证据",
            Baseline => "生成基础网格",
            Remesh => "按当前尺寸重建局部网格",
            CheckMesh => "检查单元质量、体积与边界",
        });
        match node {
            Survey => {
                if f["gap_risk"] == true {
                    queue.react(NarrowGap)?;
                }
            }
            NarrowGap => fix = remedy(root, "narrow_gap", hash, f)?,
            VolumeMismatch => {
                fix = remedy(root, "volume_mismatch", hash, f)?;
                fix["rejected"] = rejected.take();
            }
            Baseline | Remesh => {
                let trial = if fix["rejected"].is_object() {
                    "refine.json"
                } else {
                    "trial.json"
                };
                let recipe = fix["action"].as_str().unwrap_or("baseline");
                publish(&root.join(trial), &json!({"intent":task,"recipe":recipe}))?;
                run_geometry(root, "mesh", trial)?;
                if !present(&root.join("mesh.json"))? {
                    ensure!(
                        node == Baseline && f["curved"] == true,
                        "拒收后已达到修复上限"
                    );
                    rejected = read(&root.join("rejected-baseline.json"))?;
                    rejection(&rejected)?;
                    queue.react(VolumeMismatch)?;
                }
            }
            CheckMesh => {
                let m = read(&root.join("mesh.json"))?;
                check_mesh(f, &m, &fix)?;
                return Ok((m, fix, json!(queue.done)));
            }
        }
    }
    bail!("计划未通过质量门")
}
fn rejection(v: &Value) -> Result<()> {
    ensure!(
        v["issue"] == "volume_mismatch"
            && v["recipe"] == "baseline"
            && v["volume_relative_error"]
                .as_f64()
                .is_some_and(|n| n > 0.025),
        "缺少首轮拒收证据"
    );
    Ok(())
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Installed {
    qflux: bool,
    star: bool,
}
fn home(s: Solver) -> Option<PathBuf> {
    let path = std::env::var_os(match s {
        Solver::Qflux => "QAGENT_QFLUX_HOME",
        Solver::Star => "QAGENT_STAR_HOME",
    })
    .map(PathBuf::from)?;
    local(&path).ok()?;
    s.validate_install(&path).ok()?;
    Some(path)
}
impl Installed {
    fn detect() -> Self {
        let star = home(Solver::Star)
            .and_then(|p| crate::star::check_install(&p).ok())
            .is_some_and(|s| s.contains(" 2510 "));
        Self {
            qflux: home(Solver::Qflux).is_some(),
            star,
        }
    }
}

fn candidates(h: &Installed, t: &intent::Intent, text: &str) -> Result<(Vec<Solver>, Value)> {
    let lower = text.to_ascii_lowercase();
    let q = lower.contains("qflux");
    let s = lower.contains("star") || lower.contains("ccm+");
    ensure!(
        !["不用", "不使用", "不要用", "禁用", "排除", "不要选"]
            .iter()
            .any(|k| lower.contains(k))
            || (!q && !s),
        "请用正面约束指定唯一求解器，或不指定"
    );
    let mut options = vec![];
    let mut why = json!({});
    for (solver, name, reason) in [
        (
            Solver::Qflux,
            "qflux",
            if !h.qflux {
                "not_installed"
            } else if s && !q {
                "explicit_other"
            } else {
                "eligible"
            },
        ),
        (
            Solver::Star,
            "star",
            if !h.star {
                "requires_2510"
            } else if q && !s {
                "explicit_other"
            } else if t.domain != "internal" {
                "unsupported_patches"
            } else if t.tasks.iter().any(|a| a == "field_range") {
                "no_field_extrema"
            } else {
                "eligible"
            },
        ),
    ] {
        if reason == "eligible" {
            options.push(solver);
        }
        why[name] = json!(reason);
    }
    ensure!(!options.is_empty(),"没有可用求解器满足请求和分析项。请检查 QAGENT_QFLUX_HOME、QAGENT_STAR_HOME 或边界能力；未授权运行。");
    Ok((options, why))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    solver: Solver,
}
fn method(s: Solver) -> &'static str {
    match s {
        Solver::Star => "native_surface_reports",
        Solver::Qflux => "field_and_monitors",
    }
}

pub(super) fn route(
    text: &str,
    t: &intent::Intent,
    m: &Value,
    trace: Value,
) -> Result<(Solver, Value)> {
    let h = Installed::detect();
    let (options, why) = candidates(&h, t, text)?;
    let (s, decision) = if options.len() == 1 {
        (options[0], Value::Null)
    } else {
        let packet = json!({"eligible":options,"domain":t.domain,"focus":t.focus,"metrics":&t.tasks[6..t.tasks.len()-1],"cells":m["cells"],"repair":m["recipe"]});
        let (pick, meta) = intent::ask::<Choice>(
            &intent::config()?,
            r#"你负责本机 CFD 求解器选择。必须从 eligible 内选择一个，只返回仅含 solver 字段的 JSON 对象，值为 star 或 qflux。对比首要指标、网格成本和证据类型：star 可在重新打开 SIM 后独立重测面积平均静压差和质量流量，适合强调静压差复核；qflux 支持场范围和逐步监测表，适合关注质量历史及场范围。不要改工况。"#,
            &packet,
        )?;
        (pick.solver, meta)
    };
    ensure!(options.contains(&s), "所选后端不可用");
    Ok((
        s,
        json!({"version":1,"mesh_trace":trace,"installed":h,"assessments":why,"eligible":options,"selected_by":if decision.is_null(){"capability"}else{"model"},"strategy":method(s),"decision":decision}),
    ))
}

pub(super) fn validate(root: &Path, p: &Value, t: &intent::Intent) -> Result<Solver> {
    let s: Solver = serde_json::from_value(p["solver"].clone())?;
    let a = &p["adaptive"];
    if p["kind"] != "step" || a.is_null() {
        ensure!(
            a.is_null()
                && s == if p["kind"] == "sim" {
                    Solver::Star
                } else {
                    Solver::Qflux
                },
            "旧计划或原生工程的求解器不匹配"
        );
        return Ok(s);
    }
    let h: Installed = serde_json::from_value(a["installed"].clone())?;
    let (eligible, why) = candidates(&h, t, p["request"].as_str().context("缺少需求")?)?;
    let multi = eligible.len() > 1;
    ensure!(
        a["version"] == 1
            && eligible.contains(&s)
            && a["eligible"] == json!(eligible)
            && a["assessments"] == why
            && a["strategy"] == method(s)
            && if multi {
                a["selected_by"] == "model"
                    && a["decision"]["response_sha256"]
                        .as_str()
                        .is_some_and(|s| s.len() == 64)
            } else {
                a["selected_by"] == "capability" && a["decision"].is_null()
            },
        "求解器和能力证据不一致"
    );
    use Node::*;
    let expected = if p["facts"]["gap_risk"] == true {
        vec![Survey, NarrowGap, Remesh, CheckMesh]
    } else if p["recipe"] == "curve_refine" {
        let v = read(&root.join("rejected-baseline.json"))?;
        rejection(&v)?;
        ensure!(
            p["facts"]["curved"] == true
                && json!(p["remedy"]["rejected"])
                    == serde_json::from_slice::<Value>(&serde_json::to_vec(&v)?)?,
            "拒收证据不符"
        );
        vec![Survey, Baseline, VolumeMismatch, Remesh, CheckMesh]
    } else {
        ensure!(
            p["recipe"] == "baseline" && p["remedy"].is_null(),
            "无依据的修复"
        );
        vec![Survey, Baseline, CheckMesh]
    };
    ensure!(
        a["mesh_trace"] == json!(expected)
            && p["mesh"]["inlet_area_m2"].as_f64().is_some_and(|v| v > 0.),
        "动态计划与实测数据不符"
    );
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn task() -> intent::Intent {
        intent::Intent {
            domain: "internal".into(),
            direction: "+x".into(),
            speed: 0.01,
            steps: 25,
            focus: "balance".into(),
            tasks: vec!["balance".into()],
        }
    }
    #[test]
    fn router_intersects_availability_with_user_and_evidence() {
        let mut t = task();
        let h = Installed {
            qflux: true,
            star: true,
        };
        assert_eq!(
            candidates(&h, &t, "计算压降").unwrap().0,
            [Solver::Qflux, Solver::Star]
        );
        assert_eq!(
            candidates(&h, &t, "用 STAR-CCM+").unwrap().0,
            [Solver::Star]
        );
        assert_eq!(candidates(&h, &t, "请用 QFlux").unwrap().0, [Solver::Qflux]);
        assert!(candidates(&h, &t, "不要用 STAR").is_err());
        t.tasks.push("field_range".into());
        let (list, why) = candidates(&h, &t, "自动").unwrap();
        assert_eq!(list, [Solver::Qflux]);
        assert_eq!(why["star"], "no_field_extrema");
        assert!(candidates(&h, &t, "STAR").is_err());
        t.tasks.pop();
        t.domain = "planar".into();
        assert_eq!(
            candidates(&h, &t, "内流").unwrap().1["star"],
            "unsupported_patches"
        );
    }
    #[test]
    fn single_available_backend_or_stop_not_speculative_fallback() {
        let h = Installed {
            qflux: false,
            star: true,
        };
        assert_eq!(candidates(&h, &task(), "自动").unwrap().0, [Solver::Star]);
        assert!(candidates(&h, &task(), "用 QFlux").is_err());
        assert!(candidates(&Installed { star: false, ..h }, &task(), "自动").is_err());
        assert!(
            serde_json::from_value::<Choice>(json!({"solver":"star","command":"start"})).is_err()
        );
        assert!(serde_json::from_value::<Choice>(json!({"solver":"cloud"})).is_err());
    }
    #[test]
    fn feedback_splices_before_gate_and_never_loops() {
        use Node::*;
        for issue in [NarrowGap, VolumeMismatch] {
            let mut a = Agenda::new();
            assert!(a.react(issue).is_err());
            assert_eq!(a.next(), Some(Survey));
            if issue == VolumeMismatch {
                assert_eq!(a.next(), Some(Baseline));
            }
            a.react(issue).unwrap();
            assert_eq!(a.next(), Some(issue));
            assert_eq!(a.next(), Some(Remesh));
            assert!(a.react(issue).is_err());
            assert_eq!(a.next(), Some(CheckMesh));
            assert!(a.next().is_none());
        }
        assert!(rejection(
            &json!({"issue":"volume_mismatch","recipe":"baseline","volume_relative_error":0.025})
        )
        .is_err());
    }
    #[test]
    fn replay_rejects_missing_gate_or_swapped_solver() {
        let dir = crate::flow::tests::empty();
        let mut p = json!({"kind":"step","solver":"qflux","request":"计算内流","mesh":{"inlet_area_m2":0.02},"recipe":"baseline","adaptive":{"version":1,"installed":{"star":false,"qflux":true},"eligible":["qflux"],"assessments":{"qflux":"eligible","star":"requires_2510"},"strategy":"field_and_monitors","selected_by":"capability","mesh_trace":["survey","baseline","check_mesh"]}});
        assert_eq!(validate(&dir, &p, &task()).unwrap(), Solver::Qflux);
        p["solver"] = json!("star");
        assert!(validate(&dir, &p, &task()).is_err());
        p["solver"] = json!("qflux");
        p["adaptive"]["mesh_trace"] = json!(["survey", "baseline"]);
        assert!(validate(&dir, &p, &task()).is_err());
    }
}
