//! 用户发起的本机诊断。复用现有进程超时，避免阻塞 UI 或触发仿真。
use crate::{adapters, config::Config, process};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

fn resolve(value: &str, defaults: &[&str]) -> Option<PathBuf> {
    let value = value.trim();
    if !value.is_empty() {
        if let Some(path) = adapters::detect_exe(value, defaults) {
            return Some(path);
        }
        if Path::new(value).components().count() > 1 {
            return None;
        }
    }
    let names = if value.is_empty() {
        defaults.to_vec()
    } else {
        vec![value]
    };
    for dir in std::env::split_paths(&std::env::var_os("PATH")?) {
        if !dir.is_absolute() {
            continue;
        }
        for name in &names {
            let path = dir.join(name);
            if path.is_file() {
                return Some(path);
            }
            if cfg!(windows) && path.extension().is_none() && path.with_extension("exe").is_file() {
                return Some(path.with_extension("exe"));
            }
        }
    }
    None
}

pub fn python(value: &str) -> Option<PathBuf> {
    if !value.trim().is_empty() {
        return resolve(value, &["python.exe", "python3", "python"]);
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|p| p.is_absolute() && !p.ends_with("WindowsApps"))
        .flat_map(|dir| ["python.exe", "python3", "python"].map(|n| dir.join(n)))
        .find(|p| p.is_file())
}

fn probe(label: &str, path: Option<PathBuf>, args: &[&str]) -> String {
    let Some(path) = path else {
        return format!("{label} · 未找到，请检查安装路径或 PATH");
    };
    let mut cmd = process::CmdSpec::new(path.to_string_lossy());
    cmd.args = args.iter().map(|s| s.to_string()).collect();
    let limits = process::Limits {
        timeout: Some(Duration::from_secs(5)),
        max_line_bytes: 512,
    };
    let message = match process::run(&cmd, &Default::default(), limits, |_, _| {}) {
        Ok(out) if out.timed_out => "探测超时".into(),
        Ok(out) if out.success => out
            .tail
            .first()
            .cloned()
            .unwrap_or_else(|| "命令执行成功，无版本输出".into()),
        Ok(out) => format!(
            "探测失败 {:?}，{}",
            out.code,
            out.tail.last().cloned().unwrap_or_default()
        ),
        Err(e) => format!("无法执行：{e}"),
    };
    format!("{label} · {} · {message}", path.display())
}

#[cfg(windows)]
fn free_space(path: &Path) -> String {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut bytes = 0u64;
    // SAFETY: NUL 结尾的路径与可写计数器在整个调用期间有效，其他输出可为空。
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        "可用空间未知".into()
    } else {
        format!("可用 {:.1} GiB", bytes as f64 / 1073741824.)
    }
}
#[cfg(not(windows))]
fn free_space(_: &Path) -> String {
    "未检测可用空间".into()
}

fn workspace(path: &Path) -> String {
    if !path.is_dir() {
        return "工作目录 · 未设置或不存在".into();
    }
    let tmp = path.join(format!(".qagent-probe-{}", crate::run_store::unique_id()));
    let result = std::fs::File::create_new(&tmp).and_then(|file| {
        drop(file);
        std::fs::remove_file(&tmp)
    });
    let status = result.map_or_else(|e| format!("写入或清理失败：{e}"), |_| "可写".into());
    format!(
        "工作目录 · {} · {status} · {}",
        path.display(),
        free_space(path)
    )
}

pub fn report(cfg: &Config, mut tools: Vec<String>) -> Vec<String> {
    let mut lines = vec![workspace(Path::new(cfg.workspace.trim()))];
    let py = python(&cfg.mesh.gui_python);
    lines.push(probe("网格预览 Python",py,&["-c","import sys,importlib.util as u; print(sys.version.split()[0], 'gmsh:', bool(u.find_spec('gmsh')), 'numpy:', bool(u.find_spec('numpy')))"]));
    for (label, value, names, arg) in [
        (
            "几何工具",
            &cfg.geometry.exe,
            &["FreeCADCmd.exe", "FreeCADCmd", "freecadcmd"][..],
            "--version",
        ),
        (
            "网格工具",
            &cfg.mesh.exe,
            &["gmsh.exe", "gmsh"][..],
            "-version",
        ),
        (
            "MPI",
            &cfg.qflux.mpi,
            &["mpiexec.exe", "mpiexec"][..],
            "-version",
        ),
    ] {
        lines.push(probe(label, resolve(value, names), &[arg]));
    }
    let q = &cfg.qflux;
    for (label, exe) in [
        ("转换", &q.ui_to_core),
        ("分区", &q.partition),
        ("求解", &q.qcore),
        ("合并", &q.recombine),
    ] {
        let found = adapters::resolve_qflux_exe(&q.root, exe)
            .ok()
            .and_then(|p| resolve(&p, &[]))
            .map(|p| p.display().to_string());
        lines.push(format!(
            "QFLUX {label} · {}",
            found.unwrap_or_else(|| format!("未定位 {exe}"))
        ));
    }
    tools.sort();
    lines.push(format!(
        "当前 MCP 已注册 {} 个工具，未测试宿主连接。{}",
        tools.len(),
        tools.join("、")
    ));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_probe_leaves_no_file() {
        let dir = std::env::temp_dir().join(crate::run_store::unique_id());
        assert!(workspace(&dir).contains("不存在"));
        std::fs::create_dir(&dir).unwrap();
        assert!(workspace(&dir).contains("可写"));
        std::fs::remove_dir(dir).unwrap();
    }
}
