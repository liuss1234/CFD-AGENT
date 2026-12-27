//! 旧版前处理 / 本机直算：记录只说明当时准备到了哪一步，不授予任何作业控制权。
use super::*;
use crate::task_view::{Origin, Task};

pub(super) fn run_id(name: &str) -> bool {
    if name.len() > 80 {
        return false;
    }
    let mut parts = name.split('-');
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (Some(day), Some(time), Some(stamp)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if day.len() != 8 || time.len() != 6 || !digits(day) || !digits(time) || !digits(stamp) {
        return false;
    }
    match (parts.next(), parts.next(), parts.next()) {
        (None, None, None) => true,
        (Some(pid), Some(seq), None) => digits(pid) && digits(seq),
        _ => false,
    }
}

/// 不使用记录里的绝对路径访问文件。只检查由案例根和目录项构造的固定位置。
fn regular(p: &Path) -> bool {
    real_path(p) == p
        && p.symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn project(root: &Path, rel: &Path, task: &mut Task) -> Result<&'static str> {
    let dir = root.join(rel);
    let file = dir.join("run.json");
    ensure!(real_path(&dir) == dir && regular(&file), "非本批次文件");
    let record = read(&file)?;
    // 同一 Windows 路径可能混用 / 与 \。按路径组件比较，不对记录中的路径做 I/O。
    let matches = |key: &str, expected: &Path| {
        record[key]
            .as_str()
            .is_some_and(|s| Path::new(s) == expected)
    };
    let input = dir.join("input.qfx");
    ensure!(
        matches("directory", &dir) && matches("input", &input),
        "批次路径不符"
    );
    let ready = record["ready"].as_bool().context("未记录准备状态")?;
    task.raw_state = Some(if ready { "ready" } else { "not_ready" }.into());
    ensure!(regular(&input), "输入缺失");
    task.record(rel.join("input.qfx"));
    if !ready {
        return Ok("尚无前处理成功记录，不能沿用其他批次的计算结果");
    }
    let name = Path::new(record["memory"].as_str().context("缺少核心 CASE 记录")?)
        .file_name()
        .context("核心 CASE 文件名缺失")?;
    let memory = rel.join("core/case").join(name);
    ensure!(
        memory.extension().is_some_and(|e| e == "memory")
            && matches("memory", &root.join(&memory))
            && regular(&root.join(&memory)),
        "核心 CASE 路径不匹配"
    );
    task.record(memory);
    let data = rel.join("core/data");
    let path = root.join(&data);
    if path.try_exists()? {
        ensure!(
            real_path(&path) == path && path.symlink_metadata()?.is_dir(),
            "数据目录被重定向"
        );
        let rows = monitors(&path, Tables::Progress)?;
        tasks::add_progress(task, &data, &rows);
    }
    Ok(if task.iteration.is_some() {
        "有残差记录，未核实退出状态和末场；步号仅表示最后一次完整观察"
    } else {
        "只记录了前处理就绪，没有可核对的统一末步与求解签收"
    })
}

pub(super) fn observe(root: &Path, run_id: String) -> (Task, bool) {
    let rel = Path::new(DIR_PROJECT).join("qflux_runs").join(&run_id);
    let mut task = Task::new(root, Origin::Direct { run_id });
    let file = rel.join("run.json");
    task.record(&file);
    let observation = project(root, &rel, &mut task);
    let unreadable = observation.is_err();
    task.review(
        file,
        observation.unwrap_or("直算批次缺件、记录损坏或路径不匹配，请核对原目录"),
    );
    (task, unreadable)
}
