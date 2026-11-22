//! 原生窗口由独立工作进程执行；完成后窗口可保留，产物仍经过原有独立校验。
use crate::{config::Config, process::CmdSpec};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

const POLL_MS: u64 = 100;

#[derive(Serialize, Deserialize)]
struct Job {
    program: String,
    args: Vec<String>,
    cwd: PathBuf,
    status: PathBuf,
    log: PathBuf,
}

fn directory(case: &Path) -> Result<PathBuf> {
    let dir = case
        .join("00_agent/preview")
        .join(crate::run_store::unique_id());
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn host(job: Job, dir: &Path) -> Result<CmdSpec> {
    let request = dir.join("job.json");
    std::fs::write(&request, serde_json::to_vec_pretty(&job)?)?;
    // 测试驱动可显式指向已构建的生产 EXE，默认使用应用自身，避免发布额外控制器。
    let exe = std::env::var_os("QFLUX_AGENT_PREVIEW_HOST")
        .map(PathBuf::from)
        .unwrap_or(std::env::current_exe()?);
    let mut spec = CmdSpec::new(exe.to_string_lossy());
    spec.args = vec!["--preview-job".into(), request.to_string_lossy().into()];
    spec.cwd = Some(job.cwd);
    Ok(spec)
}

pub fn geometry(cfg: &Config, case: &Path, script: &Path) -> Result<CmdSpec> {
    if !cfg.geometry.visualize {
        return crate::adapters::geometry_cmd(cfg, case, script);
    }
    if !cfg.geometry.args_template.is_empty()
        && cfg.geometry.args_template != crate::config::DEFAULT_GEOMETRY_ARGS
    {
        bail!("当前几何工具使用自定义参数模板；原生过程窗口仅适配 FreeCAD 默认脚本入口。请关闭本次预览或配置相应适配器。");
    }
    let original = crate::adapters::geometry_cmd(cfg, case, script)?;
    let program = if !cfg.geometry.gui_exe.trim().is_empty() {
        PathBuf::from(cfg.geometry.gui_exe.trim())
    } else {
        let source = Path::new(&original.program);
        if !source
            .file_stem()
            .is_some_and(|stem| stem.to_string_lossy().to_lowercase().contains("freecad"))
        {
            bail!("当前几何工具不是 FreeCAD，尚未适配原生过程窗口");
        }
        source.with_file_name(if cfg!(windows) {
            "FreeCAD.exe"
        } else {
            "FreeCAD"
        })
    };
    let dir = directory(case)?;
    let macro_path = dir.join("preview.FCMacro");
    let status = dir.join("status.json");
    std::fs::write(&macro_path, include_str!("preview/freecad.py"))?;
    std::fs::write(
        macro_path.with_extension("json"),
        serde_json::to_vec(&json!({
            "input":script,"case_dir":case,"status":status,"title":case.file_name().unwrap_or_default().to_string_lossy()
        }))?,
    )?;
    host(
        Job {
            program: program.to_string_lossy().into(),
            args: vec![macro_path.to_string_lossy().into()],
            cwd: case.into(),
            status,
            log: dir.join("native.log"),
        },
        &dir,
    )
}

pub fn mesh(
    cfg: &Config,
    case: &Path,
    input: &Path,
    output: &Path,
    dimension: u8,
) -> Result<CmdSpec> {
    if !cfg.mesh.visualize {
        return crate::adapters::mesh_cmd(cfg, case, input, output);
    }
    if !cfg.mesh.args_template.is_empty()
        && cfg.mesh.args_template != crate::config::DEFAULT_MESH_ARGS
    {
        bail!("当前网格使用自定义命令模板；Gmsh 可视化通过 Python API 执行，不能静默忽略模板参数。请关闭预览或使用默认模板。");
    }
    let original = crate::adapters::mesh_cmd(cfg, case, input, output)?;
    if !Path::new(&original.program)
        .file_stem()
        .is_some_and(|stem| stem.to_string_lossy().to_lowercase().contains("gmsh"))
    {
        bail!("当前网格工具不是 Gmsh，尚未适配原生过程窗口");
    }
    let dir = directory(case)?;
    let script = dir.join("preview.py");
    let status = dir.join("status.json");
    std::fs::write(&script, include_str!("preview/gmsh.py"))?;
    std::fs::write(
        script.with_extension("json"),
        serde_json::to_vec(&json!({
            "input":input,"output":output,"case_dir":case,"status":status,"dimension":dimension,
            "title":case.file_name().unwrap_or_default().to_string_lossy()
        }))?,
    )?;
    let python = if cfg.mesh.gui_python.trim().is_empty() {
        "python"
    } else {
        cfg.mesh.gui_python.trim()
    };
    host(
        Job {
            program: python.into(),
            args: vec!["-u".into(), script.to_string_lossy().into()],
            cwd: case.into(),
            status,
            log: dir.join("native.log"),
        },
        &dir,
    )
}

/// 自身的轻量控制器入口，不加载个人配置、不启动第二个 Agent 或模型连接。
pub fn run(path: &Path) -> Result<()> {
    let job: Job = serde_json::from_slice(&std::fs::read(path)?)?;
    let log = std::fs::File::create(&job.log)?;
    let mut command = Command::new(&job.program);
    command
        .args(&job.args)
        .current_dir(&job.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log))
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUNBUFFERED", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("无法打开原生工具窗口：{}", job.program))?;
    let result = (|| -> Result<()> {
        let state = job.status.with_extension("window.json");
        crate::run_store::write_json(
            &state,
            &json!({"pid":child.id(),"executing":true,"program":job.program}),
        )?;
        println!("[PREVIEW_STATE] {}", state.display());
        println!("正在启动工具窗口；执行进展来自真实工具日志和阶段回调。");
        std::io::stdout().flush()?;
        let mut reader = std::fs::File::open(&job.log)?;
        let mut bytes = Vec::new();
        loop {
            reader.read_to_end(&mut bytes)?;
            while let Some(end) = bytes.iter().position(|b| *b == b'\n') {
                println!(
                    "{}",
                    String::from_utf8_lossy(&bytes[..end]).trim_end_matches('\r')
                );
                bytes.drain(..=end);
            }
            std::io::stdout().flush()?;
            if job.status.is_file() {
                let result: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(&job.status)?)?;
                if result["ok"] == true {
                    crate::run_store::write_json(
                        &state,
                        &json!({"pid":child.id(),"executing":false,"program":job.program}),
                    )?;
                    println!("工具操作结束，窗口保留供查看；正在继续独立产物校验。");
                    return Ok(());
                }
                let _ = child.kill();
                let _ = child.wait();
                bail!("原生工具操作失败：{}", result["error"]);
            }
            if let Some(status) = child.try_wait()? {
                bail!("工具窗口在提交完成状态前退出（{status}），本轮产物未验收");
            }
            std::thread::sleep(Duration::from_millis(POLL_MS));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

/// 将窗口带到前台；仅按本次记录的 PID 查找，不操作用户另外打开的工具窗口。
#[cfg(windows)]
pub fn focus(state: &Path) -> Result<()> {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::*,
    };
    struct Target {
        pid: u32,
        found: bool,
        activated: bool,
    }
    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> BOOL {
        let target = &mut *(data as *mut Target);
        let mut pid = 0;
        GetWindowThreadProcessId(window, &mut pid);
        if pid == target.pid
            && IsWindowVisible(window) != 0
            && GetWindow(window, GW_OWNER).is_null()
        {
            ShowWindow(window, SW_RESTORE);
            target.activated = SetForegroundWindow(window) != 0;
            target.found = true;
            return 0;
        }
        1
    }
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(state)?)?;
    let pid = value["pid"].as_u64().context("预览窗口 PID 缺失")? as u32;
    let mut target = Target {
        pid,
        found: false,
        activated: false,
    };
    unsafe {
        EnumWindows(Some(visit), &mut target as *mut Target as LPARAM);
    }
    if !target.found {
        bail!("预览窗口已关闭或尚未创建，请查看任务日志");
    }
    if !target.activated {
        bail!("Windows 未允许窗口切换，请在系统任务栏打开该工具窗口");
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn focus(_state: &Path) -> Result<()> {
    bail!("请在系统任务栏切换到已打开的工具窗口；本平台尚未实现窗口置前");
}
