//! An optional local catalogue of *pointers*, never instructions. Every hit must
//! replay from its origin. Report verification itself never reads this catalogue.
use super::*;
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
const INDEX: &str = "mesh-experience/1";
fn directory() -> Result<PathBuf> {
    let dir =
        PathBuf::from(std::env::var_os("QAGENT_EXPERIENCE_DIR").context("未配置本机经验目录")?);
    local(&dir)?;
    Ok(dir)
}
fn key(root: &Path) -> String {
    format!(
        "{:x}.json",
        Sha256::digest(root.to_string_lossy().as_bytes())
    )
}
fn entry(root: &Path) -> Result<Value> {
    describe(root, None)
}

// Optional compact UI projection, kept out of the persisted index and CLI schema.
// Always derived from the same independent verification as the index comparison.
fn describe(root: &Path, details: Option<&mut Value>) -> Result<Value> {
    local(root)?;
    if present(&root.join("stopped.json"))? {
        let stopped = read(&root.join("stopped.json"))?;
        ensure!(
            stopped["schema"] == SCHEMA
                && stopped["solver_submitted"] == false
                && !present(&root.join(EXECUTE))?,
            "停止记录矛盾"
        );
        let bad = read(&root.join("geometry-issue.json")).unwrap_or_default();
        let code = bad["issue"].as_str().unwrap_or("plan_blocked");
        ensure!(
            code.len() < 64 && code.bytes().all(|x| x == b'_' || x.is_ascii_lowercase()),
            "错误码异常"
        );
        return Ok(
            json!({"schema":INDEX,"root":root,"outcome":"blocked","stage":stopped["stage"],"issue":code,"score":0,"proof":digest(&root.join("stopped.json"))?,"from_input":stopped["input_sha256"]}),
        );
    }
    if present(&root.join("execution-stop.json"))? {
        let stop = read(&root.join("execution-stop.json"))?;
        ensure!(
            stop["authorization"] == digest(&root.join(EXECUTE))? && !present(&root.join(PROOF))?,
            "执行记录矛盾"
        );
        return Ok(
            json!({"schema":INDEX,"root":root,"outcome":"unconfirmed","stage":stop["stage"],"issue":"execution_incomplete","score":0,"proof":digest(&root.join("execution-stop.json"))?}),
        );
    }
    let v = verify(root, false)?;
    ensure!(
        v["workflow_state"] == "completed" && v["field_verified"] == true,
        "项目缺少原生回执或完整报告"
    );
    let l = &v["lesson"];
    let mesh = &v["plan"]["mesh"];
    // This is an evidence ranking for mesh actions, not a CFD accuracy estimate.
    if let Some(data) = details {
        let p = &v["plan"];
        *data = json!({
            "request":p["request"],"cells":v["cells"],"iteration":v["iteration"],
            "limit":p["intent"]["steps"],"balance":v["analysis"]["metrics"]["balance"]["relative_error"],
            "warning":v["native_precheck_warning"],"convergence":v["convergence_verified"],
            "remedy":p["remedy"],"local_mm":mesh["local_mm"],
            "plan":{"kind":p["kind"],"intent":{"direction":p["intent"]["direction"]},
                "artifacts":{"grid.cgns":p["artifacts"]["grid.cgns"]}}
        });
    }
    let warning = v["native_precheck_warning"] == true;
    let flux = v["analysis"]["metrics"]["balance"]["review_required"] == true;
    let volume = mesh["volume_relative_error"]
        .as_f64()
        .is_some_and(|e| e > 0.01);
    let score = 100 - 15 * i32::from(warning) - 10 * i32::from(flux) - 10 * i32::from(volume);
    Ok(
        json!({"schema":INDEX,"root":root,"outcome":"verified","scope":"mesh_only","score":score,"issue":l["issue"],"action":l["action"],"from_plan":v["plan_sha256"],"solver":v["solver"],"from_input":v["plan"]["input_sha256"],"proof":digest(&root.join(PROOF))?,"penalties":{"precheck":warning,"mass":flux,"volume":volume}}),
    )
}
pub(super) fn record(root: &Path) -> Result<()> {
    let dir = directory()?;
    ensure!(!dir.starts_with(root), "索引不得位于工程内部");
    if !present(&dir)? {
        fs::create_dir_all(&dir)?;
    }
    local(&dir)?;
    let p = dir.join(key(root));
    let data = entry(root)?;
    if present(&p)? {
        ensure!(identical(&p, &data)?, "本机索引冲突");
        return Ok(());
    }
    publish(&p, &data)
}
fn validate(path: &Path) -> Result<Value> {
    checked(path, false)
}
fn checked(path: &Path, for_display: bool) -> Result<Value> {
    let row = read(path)?;
    let root = Path::new(row["root"].as_str().context("缺少来源")?);
    ensure!(
        row["schema"] == INDEX && path.file_name() == Some(OsStr::new(&key(root))),
        "索引身份冲突"
    );
    let mut details = Value::Null;
    let mut verified = describe(root, for_display.then_some(&mut details))?;
    ensure!(row == verified, "索引与现场不一致");
    if for_display {
        verified["detail"] = details;
        let path = root.join(match verified["outcome"].as_str() {
            Some("verified") => PROOF,
            Some("blocked") => "stopped.json",
            _ => "execution-stop.json",
        });
        if let Ok(time) = fs::metadata(path).and_then(|meta| meta.modified()) {
            let time: chrono::DateTime<chrono::Local> = time.into();
            verified["modified"] = json!(time.timestamp_millis());
            verified["stamp"] = json!(time.format("%m/%d %H:%M").to_string());
        }
    }
    Ok(verified)
}
fn files(dir: &Path) -> Result<Vec<PathBuf>> {
    if !present(dir)? {
        return Ok(vec![]);
    }
    let mut files = vec![];
    for item in fs::read_dir(dir)?.take(1025) {
        let item = item?;
        if item.file_type()?.is_file() && item.path().extension() == Some(OsStr::new("json")) {
            files.push(item.path());
        }
    }
    ensure!(files.len() <= 1024, "经验库超出检索预算");
    files.sort();
    Ok(files)
}
pub(crate) fn inventory(issue: Option<&str>) -> Result<Value> {
    scan(issue, false)
}
pub(crate) fn project_inventory() -> Result<Value> {
    scan(None, true)
}
fn scan(issue: Option<&str>, for_display: bool) -> Result<Value> {
    let mut items = vec![];
    let mut skipped = 0;
    for path in files(&directory()?)? {
        match checked(&path, for_display) {
            Ok(v) => {
                if issue.is_none_or(|i| v["issue"] == i) {
                    items.push(v)
                }
            }
            Err(_) => skipped += 1,
        }
    }
    Ok(json!({"workflow_state":"completed","read_only":true,"entries":items,"rejected":skipped}))
}
pub(crate) fn reusable(v: &Value) -> bool {
    v["outcome"] == "verified"
        && v["scope"] == "mesh_only"
        && v["score"].as_i64().is_some_and(|s| s >= 70)
        && intent::allowed(
            v["issue"].as_str().unwrap_or_default(),
            v["action"].as_str().unwrap_or_default(),
            true,
        )
}

fn usable(v: &Value, root: &Path, issue: &str, hash: &str, global: bool) -> bool {
    reusable(v)
        && v["from_input"] != hash
        && v["issue"] == issue
        && v["root"]
            .as_str()
            .is_some_and(|s| Path::new(s).parent() != root.parent())
        && intent::allowed(issue, v["action"].as_str().unwrap_or_default(), global)
}
pub(super) fn recall(root: &Path, issue: &str, hash: &str, global: bool) -> Option<Value> {
    let mut candidates = vec![];
    for path in files(&directory().ok()?).ok()? {
        if let Ok(row) = read(&path) {
            if usable(&row, root, issue, hash, global) {
                candidates.push((std::cmp::Reverse(row["score"].as_i64()?), path));
            }
        }
    }
    candidates.sort();
    for (_, path) in candidates.into_iter().take(4) {
        if let Ok(v) = validate(&path) {
            if usable(&v, root, issue, hash, global) {
                return Some(
                    json!({"source":"cross_project","scope":"mesh_only","issue":issue,"action":v["action"],"score":v["score"],"from_input":v["from_input"],"from_plan":v["from_plan"],"from_solver":v["solver"],"proof":v["proof"],"penalties":v["penalties"]}),
                );
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_failures_low_scores_same_project_duplicate_or_over_budget() {
        let p = Path::new("B/mission");
        let row = json!({"outcome":"verified","scope":"mesh_only","score":85,"root":"A/mission","issue":"narrow_gap","action":"local_refine","from_input":"old"});
        let allows = |v: &Value| usable(v, p, "narrow_gap", "new", false);
        assert!(allows(&row));
        for (key, value) in [
            ("root", json!("B/other")),
            ("score", json!(40)),
            ("issue", json!("volume_mismatch")),
            ("action", json!("global_refine")),
            ("outcome", json!("blocked")),
            ("from_input", json!("new")),
            ("scope", json!("solve")),
        ] {
            let mut bad = row.clone();
            bad[key] = value;
            assert!(!allows(&bad));
        }
    }
    #[test]
    fn blocked_observation_is_traceable_not_executable() {
        let dir = crate::flow::tests::empty();
        publish(
            &dir.join("stopped.json"),
            &json!({"schema":SCHEMA,"solver_submitted":false,"stage":"geometry"}),
        )
        .unwrap();
        publish(
            &dir.join("geometry-issue.json"),
            &json!({"issue":"check_units"}),
        )
        .unwrap();
        let record = entry(&dir).unwrap();
        let path = dir.join(key(&dir));
        publish(&path, &record).unwrap();
        assert_eq!(validate(&path).unwrap()["issue"], "check_units");
        assert_eq!(record["score"], 0);
        assert!(record["action"].is_null());
        fs::write(dir.join("geometry-issue.json"), b"{}").unwrap();
        assert!(validate(&path).is_err());
    }
}
