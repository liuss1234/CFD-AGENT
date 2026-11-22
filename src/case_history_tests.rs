//! 只操作临时合成案例，验证历史管理语义与目录边界；不删除用户实际 CFD 数据。
use super::*;

struct Fixture {
    root: PathBuf,
    workspace: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "qflux-case-history-{}",
            crate::run_store::unique_id()
        ));
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        Self { root, workspace }
    }

    fn case(&self, name: &str) -> HistoryItem {
        let dir = self.workspace.join(name);
        std::fs::create_dir_all(dir.join("01_geometry")).unwrap();
        std::fs::create_dir_all(dir.join("04_results")).unwrap();
        std::fs::write(
            dir.join("01_geometry/model.step"),
            "synthetic geometry fixture",
        )
        .unwrap();
        std::fs::write(dir.join("04_results/result.dat"), "synthetic field fixture").unwrap();
        crate::store::append_session(
            &dir,
            &serde_json::json!({"role":"user","text":"管理合成案例"}),
        );
        crate::store::scan_cases(self.workspace.to_str().unwrap())
            .into_iter()
            .find(|item| item.dir == dir)
            .unwrap()
    }

    fn target(&self, item: &HistoryItem) -> Target {
        Target::capture(self.workspace.to_str().unwrap(), item).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // 清理前核对绝对路径，限定为测试创建的临时目录直接子项。
        if let (Ok(root), Ok(temp)) = (
            self.root.canonicalize(),
            std::env::temp_dir().canonicalize(),
        ) {
            if root.parent() == Some(temp.as_path())
                && root
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("qflux-case-history-"))
            {
                let _ = std::fs::remove_dir_all(root);
            }
        }
    }
}

fn contents(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn visit(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(root, &path, out);
            } else {
                out.insert(
                    path.strip_prefix(root).unwrap().into(),
                    std::fs::read(path).unwrap(),
                );
            }
        }
    }
    let mut result = BTreeMap::new();
    visit(root, root, &mut result);
    result
}

#[test]
fn archive_survives_rescan_and_restore_preserves_every_original_file() {
    let fixture = Fixture::new();
    let item = fixture.case("中文案例");
    let target = fixture.target(&item);
    let before = contents(&item.dir);
    archive(&target, true).unwrap();
    assert_eq!(contents(&item.dir), before);
    assert!(crate::store::scan_cases(fixture.workspace.to_str().unwrap()).is_empty());
    assert_eq!(
        crate::store::scan_cases_with_archived(fixture.workspace.to_str().unwrap(), true).len(),
        1
    );
    assert!(load(&fixture.workspace).unwrap().is_archived(&item.dir));
    archive(&target, false).unwrap();
    assert_eq!(contents(&item.dir), before);
    assert_eq!(
        crate::store::scan_cases(fixture.workspace.to_str().unwrap()).len(),
        1
    );
    assert!(
        crate::store::scan_cases_with_archived(fixture.workspace.to_str().unwrap(), true)
            .is_empty()
    );
}

#[test]
fn delete_removes_only_selected_case_and_prunes_its_archive_record() {
    let fixture = Fixture::new();
    let a = fixture.case("删除我");
    let b = fixture.case("保留我");
    let target = fixture.target(&a);
    let before = contents(&b.dir);
    archive(&target, true).unwrap();
    delete(&target).unwrap();
    assert!(!a.dir.exists());
    assert_eq!(contents(&b.dir), before);
    assert!(fixture.workspace.is_dir());
    let catalog = load(&fixture.workspace).unwrap();
    assert!(catalog.archived.is_empty() && catalog.pending_delete.is_empty());
}

#[test]
fn workspace_external_nested_and_unrecognized_directories_are_rejected() {
    let fixture = Fixture::new();
    let item = fixture.case("正常案例");
    for path in [
        fixture.workspace.clone(),
        fixture.root.join("外部目录"),
        item.dir.join("嵌套目录"),
    ] {
        std::fs::create_dir_all(path.join(DIR_AGENT)).unwrap();
        let mut forged = item.clone();
        forged.dir = path.clone();
        assert!(
            Target::capture(fixture.workspace.to_str().unwrap(), &forged).is_err(),
            "{}",
            path.display()
        );
        assert!(path.is_dir());
    }
    let unknown = fixture.workspace.join("普通资料目录");
    std::fs::create_dir(&unknown).unwrap();
    let mut forged = item.clone();
    forged.dir = unknown.clone();
    assert!(Target::capture(fixture.workspace.to_str().unwrap(), &forged).is_err());
    assert!(unknown.is_dir());
}

#[test]
fn confirmation_token_rejects_a_replaced_directory() {
    let fixture = Fixture::new();
    let item = fixture.case("原始案例");
    let target = fixture.target(&item);
    let saved = fixture.workspace.join("原始案例保留");
    let canonical_root = fixture.workspace.canonicalize().unwrap();
    assert_eq!(
        item.dir.canonicalize().unwrap().parent(),
        Some(canonical_root.as_path())
    );
    assert_eq!(
        saved.parent().unwrap().canonicalize().unwrap(),
        canonical_root
    );
    std::fs::rename(&item.dir, &saved).unwrap();
    std::fs::create_dir_all(item.dir.join(DIR_AGENT)).unwrap();
    std::fs::write(item.dir.join("must-survive.txt"), "replacement").unwrap();
    assert!(delete(&target).is_err());
    assert!(archive(&target, true).is_err());
    assert!(item.dir.join("must-survive.txt").is_file() && saved.is_dir());
}

#[test]
fn corrupt_index_prevents_archive_and_delete_without_touching_case_files() {
    let fixture = Fixture::new();
    let item = fixture.case("保留完整");
    let target = fixture.target(&item);
    let before = contents(&item.dir);
    std::fs::write(fixture.workspace.join(INDEX_FILE), "{broken").unwrap();
    assert!(archive(&target, true).is_err());
    assert!(delete(&target).is_err());
    assert_eq!(contents(&item.dir), before);
}

#[cfg(windows)]
#[test]
fn locked_file_failure_remains_visible_and_retry_finishes_cleanup() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::new();
    let item = fixture.case("占用案例");
    let target = fixture.target(&item);
    let locked = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(item.dir.join("04_results/result.dat"))
        .unwrap();
    assert!(delete(&target).is_err());
    assert!(item.dir.is_dir());
    let rows = crate::store::scan_cases(fixture.workspace.to_str().unwrap());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].stage, "删除未完成");
    drop(locked);
    let retry = fixture.target(&rows[0]);
    delete(&retry).unwrap();
    assert!(!item.dir.exists());
}

#[test]
fn directory_links_are_rejected_as_cases_and_nested_links_preserve_their_targets() {
    let fixture = Fixture::new();
    let item = fixture.case("包含链接");
    let external = fixture.root.join("external");
    std::fs::create_dir_all(external.join(DIR_AGENT)).unwrap();
    std::fs::write(external.join("original.txt"), "external data must survive").unwrap();
    let direct = fixture.workspace.join("外部案例链接");
    let nested = item.dir.join("linked-results");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        for path in [&direct, &nested] {
            // mklink 仅创建测试联接，不删除/移动文件，不改变系统脚本执行策略。
            let command = format!(
                r#"/D /V:OFF /S /C "mklink /J "{}" "{}"""#,
                path.display(),
                external.display()
            );
            let output = std::process::Command::new("cmd.exe")
                .raw_arg(command)
                .creation_flags(0x0800_0000)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
    #[cfg(unix)]
    for path in [&direct, &nested] {
        std::os::unix::fs::symlink(&external, path).unwrap();
    }
    let mut forged = item.clone();
    forged.dir = direct;
    assert!(Target::capture(fixture.workspace.to_str().unwrap(), &forged).is_err());
    delete(&fixture.target(&item)).unwrap();
    assert_eq!(
        std::fs::read_to_string(external.join("original.txt")).unwrap(),
        "external data must survive"
    );
}
