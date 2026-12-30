//! A solver log can explain a missing GUI reply, never replace it.
use super::{path, recovery, Job, NATIVE, RESULT};
use serde::Serialize;
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};

const LIMIT: u64 = 64 * 1024;

#[derive(Debug, Serialize)]
pub(crate) struct FailureHint {
    stage: &'static str,
    pub(crate) exit_code: i32,
    pub(crate) log: String,
    pub(crate) advice: &'static str,
}

impl FailureHint {
    pub(crate) fn message(&self) -> String {
        format!(
            "QSolver 日志显示输入转换失败（退出码 {}）。{}",
            self.exit_code, self.advice
        )
    }
}

// Only a fresh, unambiguous conversion failure in this project's own output.
// QSolver can rewrite the QFX during execution. Check the unchanged setup
// receipt and the path in the invocation instead of comparing the live QFX
// to its pre-submit bytes. Never expose the invocation or raw log text.
pub(super) fn conversion(root: &Path, j: &Job) -> Option<FailureHint> {
    if j.dispatch_protocol != Some(1)
        || recovery::has_cancel(root).ok()?
        || path(root, RESULT).ok()?.try_exists().ok()?
        || path(root, NATIVE).ok()?.try_exists().ok()?
    {
        return None;
    }
    let qfx = path(root, &j.qfx).ok()?;
    let stem = j.qfx.rsplit_once('.')?.0.replace('\\', "/");
    let log = format!("{stem}_data/solver.log");
    let file = path(root, &log).ok()?;
    let sent = fs::metadata(path(root, recovery::SEND).ok()?)
        .ok()?
        .modified()
        .ok()?;
    let info = file.symlink_metadata().ok()?;
    if !info.is_file() || info.len() > LIMIT || info.modified().ok()? < sent {
        return None;
    }
    let mut content = String::new();
    File::open(file)
        .ok()?
        .take(LIMIT + 1)
        .read_to_string(&mut content)
        .ok()?;
    if content.len() as u64 != info.len() {
        return None;
    }
    let exit_code = parse(&content, &qfx)?;
    let setup = path(root, &format!("{stem}.setup.json")).ok()?;
    if !setup.is_file() || super::sha256(&setup).ok()? != j.setup_sha256 {
        return None;
    }
    Some(FailureHint {
        stage: "input_conversion",
        exit_code,
        log,
        advice: "先核对原窗口和进程，再检查工程、网格引用与转换日志。宿主状态待核实，勿重投。",
    })
}

fn parse(text: &str, qfx: &Path) -> Option<i32> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let code = lines
        .next_back()?
        .strip_prefix("solver finished, code = ")?
        .parse::<i32>()
        .ok()?;
    if code == 0
        || lines.next_back()? != "qsolver: finish run h5!"
        || lines.next_back()? != "qsolver: ui2Core error!"
    {
        return None;
    }
    let cmd = lines.next_back()?.strip_prefix("uiToCore cmd: ")?;
    let mut fields = cmd.strip_prefix('"')?.split('"');
    let tool = fields.next()?.rsplit(['/', '\\']).next()?;
    if !matches!(tool, "uiToCore" | "uiToCore.exe") || !fields.next()?.trim().is_empty() {
        return None;
    }
    let project = fields.next()?;
    if fields.next().is_none() || project.replace('\\', "/") != qfx.to_str()?.replace('\\', "/") {
        return None;
    }
    if lines.next()? != "qsolver: start run h5!"
        || lines.any(|s| {
            s.starts_with("solver finished,")
                || s.starts_with("uiToCore cmd:")
                || s == "qsolver: start run h5!"
        })
    {
        return None;
    }
    Some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unrelated_partial_success_and_multiple_runs() {
        let file = Path::new("folder/pipe.qfx");
        let log = "qsolver: start run h5!\r\nuiToCore cmd: \"tools/uiToCore\" \"folder/pipe.qfx\" -c memory\r\nqsolver: ui2Core error!\r\nqsolver: finish run h5!\r\nsolver finished, code = 3\r\n";
        assert_eq!(parse(log, file), Some(3));
        for invalid in [
            log.replace("pipe.qfx", "old.qfx"),
            log.replace("code = 3", "code = 0"),
            log.replace("ui2Core error!", "precheck threw an exception"),
            log.replace("code = 3", "code = 3 extra"),
            format!("{log}next run"),
            log.repeat(2),
        ] {
            assert!(parse(&invalid, file).is_none());
        }
    }
}
