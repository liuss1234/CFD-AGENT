//! STAR 2510 only. Import the sealed SI mesh, save at iteration zero, then
//! validate the actual native state in a second process before permitting a solve.
use super::*;
const TEMPLATE: &str = include_str!("PrepareMission.java");
const SIM: &str = "prepared.sim";
fn program(p: &Value, check: bool) -> Result<(&'static str, String, String)> {
    let cells = p["mesh"]["cells"].as_u64().context("缺少单元数")?;
    let speed = p["intent"]["speed"].as_f64().context("缺少速度")?;
    ensure!(
        (1..=180000).contains(&cells)
            && (0.00001..=1.).contains(&speed)
            && p["intent"]["domain"] == "internal",
        "无法构建单域内流"
    );
    let name = if check {
        "ConfirmMission"
    } else {
        "PrepareMission"
    };
    let src = TEMPLATE
        .replace("PrepareMission", name)
        .replace("@check@", &check.to_string())
        .replace("@speed@", &speed.to_string())
        .replace("@cells@", &cells.to_string());
    Ok((name, src, format!("air:{cells}:{speed}")))
}
fn exact(path: &Path, bytes: &[u8]) -> Result<()> {
    file(path)?;
    ensure!(
        path.metadata()?.len() == bytes.len() as u64 && fs::read(path)? == bytes,
        "STAR 建模程序或回执不一致"
    );
    Ok(())
}
fn receipt(check: bool) -> &'static str {
    if check {
        "confirmed.txt"
    } else {
        "built.txt"
    }
}
pub(super) fn build(root: &Path, install: &Path, p: &Value) -> Result<PathBuf> {
    let exe = crate::star::executable(install)?;
    ensure!(
        crate::star::check_install(install)?.contains(" 2510 "),
        "此适配器仅支持 STAR 2510"
    );
    let sim = root.join(SIM);
    ensure!(!present(&sim)?, "已有 SIM，停止建模");
    for check in [false, true] {
        let (class, src, expected) = program(p, check)?;
        let java = format!("{class}.java");
        let path = root.join(&java);
        let marker = root.join(receipt(check));
        ensure!(
            !present(&marker)? && digest(&root.join("grid.cgns"))? == p["artifacts"]["grid.cgns"],
            "网格或建模回执已变"
        );
        publish_bytes(&path, src.as_bytes())?;
        let before = if check { Some(digest(&sim)?) } else { None };
        let mut cmd = Command::new(&exe);
        cmd.current_dir(root).args([
            "-locale",
            "en:US",
            "-noretry",
            "-batch",
            &java,
            if check { SIM } else { "-new" },
        ]);
        exact(&path, src.as_bytes())?;
        // Starting the client + server is not equivalent to reading a local file.
        // A phase marker grants no right to run a simulation or repeat a process.
        let phase = if check { "confirm" } else { "import" };
        let started = std::time::Instant::now();
        let outcome = adapters::wait_bounded(cmd, std::time::Duration::from_secs(600))
            .and_then(|_| exact(&marker, expected.as_bytes()))
            .and_then(|_| file(&sim));
        let state = match &outcome {
            Ok(()) => "verified",
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|x| x.kind() == std::io::ErrorKind::TimedOut) =>
            {
                "timeout"
            }
            Err(_) => "native_or_receipt_failed",
        };
        publish(
            &root.join(format!("star-{phase}.json")),
            &json!({"phase":phase,"state":state,"seconds":started.elapsed().as_secs(),"budget_seconds":600,"solver_submitted":false,"script_sha256":digest(&path)?}),
        )?;
        ensure!(
            outcome.is_ok(),
            "STAR 设置阶段 {phase}：{state}，已停在求解前。请核对本机进程和阶段回执。"
        );
        if let Some(seal) = before {
            ensure!(digest(&sim)? == seal, "复查时 SIM 已变");
        }
    }
    publish(&root.join("setup-seal.json"), &seals(root, p)?)?;
    Ok(sim)
}
fn seals(root: &Path, p: &Value) -> Result<Value> {
    let mut hashes = BTreeMap::new();
    for check in [false, true] {
        let (class, src, expected) = program(p, check)?;
        for (name, body) in [
            (format!("{class}.java"), src),
            (receipt(check).to_owned(), expected),
        ] {
            exact(&root.join(&name), body.as_bytes())?;
            hashes.insert(name.clone(), digest(&root.join(name))?);
        }
    }
    for (phase, script) in [
        ("import", "PrepareMission.java"),
        ("confirm", "ConfirmMission.java"),
    ] {
        let name = format!("star-{phase}.json");
        let v = read(&root.join(&name))?;
        ensure!(
            v["phase"] == phase
                && v["state"] == "verified"
                && v["solver_submitted"] == false
                && v["script_sha256"] == hashes[script],
            "STAR 预处理回执不符"
        );
        hashes.insert(name.clone(), digest(&root.join(name))?);
    }
    hashes.insert(SIM.into(), digest(&root.join(SIM))?);
    Ok(json!(hashes))
}
pub(super) fn confirm(root: &Path, p: &Value, sha: &str) -> Result<()> {
    let v = seals(root, p)?;
    ensure!(
        v[SIM] == sha && identical(&root.join("setup-seal.json"), &v)?,
        "原生建模凭据已变化"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_bounded_numeric_inputs_are_substituted() {
        let mut p = json!({"mesh":{"cells":100},"intent":{"domain":"internal","speed":0.025},"request":"arbitrary text"});
        for check in [true, false] {
            let (name, src, expected) = program(&p, check).unwrap();
            assert!(
                src.contains(&format!("class {name} "))
                    && !src.contains('@')
                    && !src.contains("arbitrary")
            );
            assert_eq!(expected, "air:100:0.025");
            assert!(!src.contains(".step("));
        }
        p["intent"]["speed"] = json!("0.02");
        assert!(program(&p, true).is_err());
        p["intent"]["speed"] = json!(0.02);
        p["mesh"]["cells"] = json!(180001);
        assert!(program(&p, false).is_err());
    }
}
