//! 非 Agent 目录：只识别同目录或固定 dat/ 子目录中的原始 QSolver 输出。
//! 文件名、非空和同步步号是观察证据，不能创造任务、退出回执或新签收。
use super::*;
use crate::task_view::{public_label, Origin, Task};

fn entries(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut list = vec![];
    for (i, item) in fs::read_dir(dir)?.enumerate() {
        ensure!(i < 4096, "原始输出目录过大");
        let path = item?.path();
        if path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("qfx") || x.eq_ignore_ascii_case("dat"))
        {
            list.push(path);
        }
    }
    Ok(list)
}

fn has_residual(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| {
        p.file_name().is_some_and(|n| {
            n.to_string_lossy()
                .to_ascii_lowercase()
                .ends_with("-residual.dat")
        })
    })
}

fn ordinary(file: &Path) -> bool {
    file.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(public_label)
        && file
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 0)
        && real_path(file) == file
}

pub(crate) fn observe(root: &Path) -> Result<Option<Task>> {
    // 不能在损坏的 Agent 记录旁边寻找“替代”结果，也不跟随它的任何指针。
    for name in [
        crate::store::DIR_AGENT,
        DIR_PROJECT,
        "state.json",
        "run.json",
    ] {
        if !matches!(root.join(name).symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        {
            return Ok(None);
        }
    }
    let top = entries(root)?;
    let projects: Vec<_> = top
        .iter()
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("qfx")))
        .collect();
    if projects.is_empty() {
        return Ok(None);
    }
    let dat = root.join("dat");
    let nested = match dat.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Ok(m) if m.is_dir() && real_path(&dat) == dat => entries(&dat)?,
        _ => bail!("原始数据目录被重定向或不可读"),
    };
    let (files, rel) = match (has_residual(&top), has_residual(&nested)) {
        (true, false) => (&top, Path::new("")),
        (false, true) => (&nested, Path::new("dat")),
        (false, false) => return Ok(None),
        (true, true) => bail!("不能在两组原始输出之间猜测"),
    };
    let [project] = projects.as_slice() else {
        bail!("请选择单工程输出目录")
    };
    ensure!(ordinary(project), "工程不是独立普通文件");
    let mut task = Task::new(root, Origin::Standalone);
    let project_name = project.strip_prefix(root)?;
    task.record(project_name);
    let dir = root.join(rel);
    let progress = monitors(&dir, Tables::Final)?;
    tasks::add_progress(&mut task, rel, &progress);
    let mut fields = std::collections::BTreeMap::new();
    for p in files {
        if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dat")) {
            continue;
        }
        let Some((stem, n)) = p
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.rsplit_once('-'))
        else {
            continue;
        };
        let Ok(n) = n.parse::<u64>() else { continue };
        if n == 0 {
            continue;
        }
        ensure!(
            project.file_stem().and_then(|s| s.to_str()) == Some(stem) && ordinary(p),
            "末场与工程不唯一或不可读"
        );
        ensure!(fields.insert(n, p).is_none(), "同一步多份场文件");
    }
    if let Some((n, p)) = fields.pop_last() {
        let field = p.strip_prefix(root)?;
        task.record(field);
        if task.iteration == Some(n) {
            task.last_ten = monitors::windows(&dir, n);
            task.note =
                Some("末场文件名与残差步号相符。无 Agent 回执，未验场内容、收敛或工程精度。");
        } else {
            task.review(field, "末场文件名和各区残差未能对齐，不能沿用结果");
        }
    } else {
        task.review(project_name, "未发现匹配的非零步末场，不能用初始场代替");
    }
    Ok(Some(task))
}
