//! The vendor bridge may time out while the GUI thread is still running.
//! Never resend a pending operation. Only the GUI publishes terminal state.
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const WRAPPER: &str = include_str!("gui_job.py");
const HELPERS: &str = include_str!("gui_helpers.py");

fn record(path: &Path) -> Result<Value> {
    ensure!(
        fs::metadata(path)?.len() <= 512 * 1024,
        "GUI 状态记录超过上限"
    );
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

fn operation_path(dir: &Path, id: &str) -> Result<PathBuf> {
    ensure!(
        !id.is_empty()
            && id.len() <= 96
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')),
        "operation_id 限 1 至 96 位英文字母、数字、横线或下划线"
    );
    Ok(dir.join(format!("op-{id}.json")))
}

pub(super) struct Job {
    path: PathBuf,
    token: String,
    id: String,
    request: Option<String>,
}

impl Job {
    #[cfg(test)]
    fn prepare(dir: &Path, code: &str, host: &str, key: Option<&str>) -> Result<Self> {
        Self::prepare_action(dir, code, host, key, None)
    }

    fn prepare_action(
        dir: &Path, code: &str, host: &str, key: Option<&str>, action: Option<&str>,
    ) -> Result<Self> {
        let token = crate::run_store::unique_id();
        let id = key.unwrap_or(&token).to_owned();
        let path = operation_path(dir, &id)?;
        let digest = format!("{:x}", Sha256::digest(code.as_bytes()));
        fs::create_dir_all(dir)?;
        // Explicit IDs are single-use, including after a process restart.
        let mut file = match fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let old = record(&path)?;
                ensure!(
                    old["sha256"] == digest && old["host"] == host,
                    "操作 {id} 的脚本或宿主不同，拒绝复用编号"
                );
                let token = old["token"].as_str().context("缺少操作标记")?.to_owned();
                return Ok(Self {
                    path,
                    token,
                    id,
                    request: None,
                });
            }
            Err(e) => return Err(e.into()),
        };
        // 只登记白名单动作名，便于断点恢复区分提交和只读查询，不存脚本或模型参数。
        let mut meta = json!({"id":id,"token":token,"host":host,"sha256":digest,"state":"submitted"});
        if let Some(name) = action.filter(|a| crate::tools::GUI_ACTIONS.contains(a)) {
            meta["action"] = json!(name);
        }
        file.write_all(&serde_json::to_vec(&meta)?)?;
        file.sync_all()?;
        let script = format!(
            "exec({},dict(scope=globals(),source={},filename={},helpers={},meta={}))",
            json!(WRAPPER),
            json!(code),
            json!(path),
            json!(HELPERS),
            meta
        );
        let request = Some(json!({"code":script}).to_string());
        Ok(Self {
            path,
            token,
            id,
            request,
        })
    }

    fn wait(
        &self,
        transport: Result<(String, Vec<PathBuf>)>,
        start: Instant,
        timeout: u64,
        cancel: &AtomicBool,
        mut log: impl FnMut(String),
    ) -> Result<(String, Vec<PathBuf>)> {
        let id = &self.id;
        let mut tick = 0;
        let mut seen = false;
        loop {
            let r = record(&self.path)
                .with_context(|| format!("操作 {id} 的状态不明，请核对宿主，勿重发"))?;
            ensure!(
                r["token"] == self.token && r["id"] == id.as_str(),
                "操作 {id} 的状态标记不符"
            );
            let elapsed = start.elapsed().as_secs();
            match r["state"].as_str() {
                Some("done") => {
                    let images = transport.ok().map(|x| x.1).unwrap_or_default();
                    let marker = if self.request.is_some() {
                        "完成"
                    } else {
                        "读取已有完成记录，未重新执行"
                    };
                    return Ok((
                        format!(
                            "操作 {id} {marker}\n{}",
                            r["output"].as_str().unwrap_or_default()
                        ),
                        images,
                    ));
                }
                Some("failed") => bail!(
                    "操作 {id} 执行失败，未重发\n{}",
                    r["error"].as_str().unwrap_or("无错误详情")
                ),
                Some("running") => {
                    if let Some(pid) = r["pid"].as_u64().and_then(|v| u32::try_from(v).ok()) {
                        if !super::host::pid_alive(pid) {
                            // Completion may race the host closing. Never turn missing evidence into success.
                            let latest = record(&self.path)?;
                            if latest["state"] != "running" {
                                continue;
                            }
                            bail!("操作 {id} 的 GUI 宿主进程 {pid} 已退出或无法访问，未收到完成记录。请先检查产物，勿重发");
                        }
                    }
                    seen = true;
                }
                Some("submitted") => {}
                _ => bail!("操作 {id} 状态异常，请核对宿主，勿重发"),
            }
            if cancel.load(Ordering::SeqCst)
                || (timeout != 0 && elapsed >= timeout)
                || (!seen && (elapsed >= 30 || self.request.is_none()))
            {
                bail!(
                    "已停止等待操作 {id}，宿主可能仍在执行。请查看 {}，勿重发",
                    self.path.display()
                )
            }
            if !seen {
                if let Err(e) = &transport {
                    let msg = format!("{e:#}").to_ascii_lowercase();
                    if !msg.contains("timed out")
                        && !msg.contains("timeout")
                        && !msg.contains("超时")
                    {
                        bail!("操作 {id} 未收到启动记录，勿自动重试。{e:#}")
                    }
                }
            }
            if elapsed >= tick {
                log(format!(
                    "QFLUX 操作 {id} 等待宿主完成，已等待 {elapsed} 秒，未重发"
                ));
                tick = elapsed + 10;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

pub(super) fn execute(
    directory: &Path,
    raw: &str,
    host: &str,
    timeout: u64,
    cancel: &AtomicBool,
    mut log: impl FnMut(String),
    send: impl FnOnce(&str) -> Result<(String, Vec<PathBuf>)>,
) -> Result<(String, Vec<PathBuf>)> {
    let args: Value = serde_json::from_str(raw)?;
    let root = directory.parent().and_then(Path::parent).context("GUI 作业没有案例目录")?;
    if cancel.load(Ordering::SeqCst) {
        bail!("等待已取消，未向宿主发送操作");
    }
    crate::pipeline::qflux::dispatch(root, host, &args, || {
        execute_once(directory, &args, host, timeout, cancel, &mut log, send)
    })
}

fn execute_once(
    directory: &Path,
    args: &Value,
    host: &str,
    timeout: u64,
    cancel: &AtomicBool,
    mut log: impl FnMut(String),
    send: impl FnOnce(&str) -> Result<(String, Vec<PathBuf>)>,
) -> Result<(String, Vec<PathBuf>)> {
    let code = args["code"].as_str().context("缺少 GUI 代码")?;
    let key = args["operation_id"].as_str();
    let job = Job::prepare_action(directory, code, host, key, args["action"].as_str())?;
    let start = Instant::now();
    log(format!(
        "QFLUX 操作 {}，记录 {}",
        job.id,
        job.path.display()
    ));
    let sent = match &job.request {
        Some(request) => send(request),
        None => Ok(Default::default()),
    };
    let (mut content, images) = job.wait(sent, start, timeout, cancel, log)?;
    if args["action"] == "export_slice" {
        let root = directory.parent().and_then(Path::parent).context("缺少导图案例目录")?;
        crate::report::native::check_export(root, &job.id, &content)?;
        content.insert_str(0, "已核验返回的原生 PNG 路径、摘要及像素内容；缺图见 chart_note。不需要自写验图脚本。\n");
    }
    Ok((content, images))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    fn test_dir() -> PathBuf {
        std::env::temp_dir().join(format!("gui-{}", crate::run_store::unique_id()))
    }
    fn run_py(raw: &str) -> Result<(String, Vec<PathBuf>)> {
        let parsed: Value = serde_json::from_str(raw)?;
        let result = Command::new(crate::test_python())
            .arg("-X")
            .arg("utf8")
            .arg("-c")
            .arg(parsed["code"].as_str().unwrap())
            .output()?;
        ensure!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        bail!("run_qfx_python: timed out")
    }
    #[test]
    fn timeout_after_completion_and_duplicate_submit() {
        let dir = test_dir();
        let raw =
            json!({"action":"save_project","operation_id":"save-1","code":"print('OK',qagent.si(60,'CFM'))"}).to_string();
        let cancel = AtomicBool::new(false);
        let first = execute(&dir, &raw, "gui", 4, &cancel, |_| {}, run_py).unwrap();
        assert!(first.0.contains("OK 0.02831684659"));
        let meta = record(&operation_path(&dir, "save-1").unwrap()).unwrap();
        assert_eq!(meta["action"], "save_project");
        assert!(meta.get("code").is_none());
        let again = execute(
            &dir,
            &raw,
            "gui",
            4,
            &cancel,
            |_| {},
            |_| panic!("must not resubmit"),
        )
        .unwrap();
        assert!(again.0.contains("未重新执行"));
        assert!(Job::prepare(&dir, "other", "gui", Some("save-1")).is_err());
        assert!(Job::prepare(
            &dir,
            "print('OK',qagent.si(60,'CFM'))",
            "other",
            Some("save-1")
        )
        .is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn delayed_terminal_record() {
        let dir = test_dir();
        let job = Job::prepare(&dir, "pass", "gui", None).unwrap();
        let mut state = record(&job.path).unwrap();
        state["state"] = json!("running");
        crate::atomic_file::atomic_write(&job.path, &serde_json::to_vec(&state).unwrap()).unwrap();
        let path = job.path.clone();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            state["state"] = json!("done");
            state["output"] = json!("verified");
            crate::atomic_file::atomic_write(&path, &serde_json::to_vec(&state).unwrap()).unwrap();
        });
        let out = job
            .wait(
                Err(anyhow::anyhow!("timed out")),
                Instant::now(),
                5,
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap();
        assert!(out.0.contains("verified"));
        worker.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn cannot_escape_or_replay_in_flight() {
        let dir = test_dir();
        for key in ["", "../x", "a:b", "/x", ".."] {
            assert!(operation_path(&dir, key).is_err());
        }
        let raw = json!({"operation_id":"wait","code":"pass"}).to_string();
        let cancel = AtomicBool::new(true);
        assert!(execute(&dir, &raw, "gui", 0, &cancel, |_| {}, |_| panic!("pre-cancelled")).is_err());
        assert!(!dir.exists());
        // 先真正发出请求，再取消等待，验证恢复时不会重发未决操作。
        cancel.store(false, Ordering::SeqCst);
        assert!(execute(
            &dir,
            &raw,
            "gui",
            0,
            &cancel,
            |_| {},
            |_| { cancel.store(true, Ordering::SeqCst); Ok(Default::default()) }
        ).is_err());
        cancel.store(false, Ordering::SeqCst);
        assert!(execute(
            &dir,
            &raw,
            "gui",
            0,
            &cancel,
            |_| {},
            |_| panic!("still pending")
        )
        .is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn host_disappears_without_terminal_record() {
        let dir = test_dir();
        let job = Job::prepare(&dir, "pass", "gui", None).unwrap();
        let mut state = record(&job.path).unwrap();
        state["state"] = json!("running");
        state["pid"] = json!(2147483647);
        crate::atomic_file::atomic_write(&job.path, &serde_json::to_vec(&state).unwrap()).unwrap();
        let out = job
            .wait(
                Err(anyhow::anyhow!("timed out")),
                Instant::now(),
                5,
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap_err();
        assert!(out.to_string().contains("宿主进程"));
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn script_failure_persists() {
        let dir = test_dir();
        let raw = json!({"code":"raise RuntimeError('bad readback')"}).to_string();
        let error = execute(
            &dir,
            &raw,
            "gui",
            1,
            &AtomicBool::new(false),
            |_| {},
            run_py,
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("bad readback"));
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn checked_save_rejects_wrong_units_and_caches_field() {
        let dir = test_dir();
        fs::create_dir_all(&dir).unwrap();
        let source = r#"
import sys,types
from pathlib import Path
from types import SimpleNamespace as NS
m=NS(currentCase='',currentResult='')
calls=[]
def opened(op):
    calls.append('case')
    m.currentCase=op.caseFile
def loaded(op):
    calls.append('dat')
    m.currentResult=op.dataFile
def saved(op):
    calls.append('save')
    Path(op.caseFile).write_bytes(b'ok')
cmd=NS(ICmdOpenCaseParameter=NS,ICmdOpenDataParameter=NS,ICmdOpenCase=opened,ICmdOpenData=loaded,
       ICmdExportCaseJson=lambda f:Path(f).write_text('{"flow":1}'),ICmdSaveCaseParameter=NS,
       ESaveCasePersistence=NS(ProjectFile=1),ICmdSaveCase=saved)
sys.modules['qfxPyApi']=NS(qxcmd=cmd)
sys.modules['qfxPyApi.qxmod']=NS(runtime=NS(getActiveModel=lambda:m))
for f in ('a.qfx','a.dat'):Path(f).write_bytes(b'1')
qagent.open_once('a.qfx','a.dat')
assert qagent.open_once('a.qfx','a.dat')=={}
Path('a.dat').write_bytes(b'changed')
qagent.open_once('a.qfx','a.dat')
try:qagent.save_checked('out.qfx',lambda s:s['flow']==qagent.si(60,'CFM'))
except ValueError:pass
else:raise AssertionError('failed verification allowed a save')
assert calls==['case','dat','dat']
qagent.save_checked('out.qfx',lambda s:s['flow']==1)
assert calls[-1]=='save'
"#;
        let job = Job::prepare(&dir, source, "gui", None).unwrap();
        let req: Value = serde_json::from_str(job.request.as_ref().unwrap()).unwrap();
        let out = Command::new(crate::test_python())
            .current_dir(&dir)
            .arg("-c")
            .arg(req["code"].as_str().unwrap())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
#[test]
fn native_post_batch_reuses_geometry_but_rechecks_data() {
    let script = r#"
import sys,tempfile
from types import SimpleNamespace as N
from pathlib import Path
class Slices(list):
    def find(self,name):
        return next((s for s in self if s.name==name),None)
slices=Slices()
def add(p):slices.append(N(name=p.name,id=len(slices)))
calls=[]
m=N(currentCase='',currentResult='',sliceFaceMng=slices,zoneFaceMng=[],monitorMng=N(
    updateRuntimeFile=lambda path:calls.append(path),reloadRuntimeData=lambda:None,
    getChartRowCount=lambda source:54,find=lambda source:source))
rt=N(getActiveModel=lambda:m)
sys.modules['qfxPyApi']=N(qxcmd=N(ICmdAddSliceFace=add,setPostObjectsVisible=lambda names,state:None))
sys.modules['qfxPyApi.qxmod']=N(runtime=rt,post=N(txSliceUIParam=N))
with tempfile.TemporaryDirectory() as tmp:
    d=Path(tmp).resolve()
    a,b=d/'a.qfx',d/'b.dat'
    a.write_bytes(b'a')
    b.write_bytes(b'b')
    m.currentCase,m.currentResult=str(a),str(b)
    rt._qagent_opened=(_stamp(a),_stamp(b))
    spec=dict(origin=[0,0,0],axis=[0,0,1],radius=.02,exclude_zones=[0,1])
    fn=lambda s,n,f:f.id
    assert not QAgent.cylinders([spec],fn)[0]['reused']
    assert QAgent.cylinders([spec],fn)[0]['reused']
    assert not QAgent.cylinders([dict(spec,radius=.03)],fn)[0]['reused']
    assert len(slices)==2
    file=d/'region-00-Mz.dat'
    file.write_bytes(b'm')
    assert not QAgent.load_monitors(d,['Mz'],54)['reused']
    assert QAgent.load_monitors(d,['Mz'],54)['reused']
    file.write_bytes(b'm2')
    assert not QAgent.load_monitors(d,['Mz'],54)['reused']
    b.write_bytes(b'changed')
    try:QAgent.cylinders([spec],fn)
    except RuntimeError:pass
    else:raise AssertionError('stale field reused')
"#;
    let out = std::process::Command::new(crate::test_python())
        .arg("-c")
        .arg(format!("{HELPERS}\n{script}"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
