//! 随领域实现迁移的原有回归测试，保留原始断言。

use super::*;


/// 不存在的路径也要做归一化，不能保留 ..
#[test]
fn real_path_normalizes_missing_tail() {
    let base = std::env::temp_dir();
    let p = real_path(&base.join("qfa-nonexistent").join("..").join("x.txt"));
    assert!(!p.to_string_lossy().contains(".."), "{}", p.display());
}

/// 受限模式：案例目录与软件安装目录之外的一律拒绝
#[test]
fn restricted_scope_rejects_path_outside_case_and_install_dirs() {
    use crate::config::{Config, ExecScope};
    use crate::tools::{ToolCtx, ToolEv};
    use crate::workflow::Workflow;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let root = std::env::temp_dir().join(format!("qfa-scope-{}", std::process::id()));
    let case = root.join("case");
    let outside = root.join("outside");
    std::fs::create_dir_all(&case).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    let mut cfg = Config::default();
    cfg.workspace = case.to_string_lossy().to_string();
    cfg.exec_scope = ExecScope::Case;
    let mut wf = Workflow::default();
    wf.reset(case.to_string_lossy().to_string());
    let cancel = Arc::new(AtomicBool::new(false));
    let mut emit = |_e: ToolEv| {};
    let ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };

    // 案例目录内可访问，案例外的同级目录被拒绝
    assert!(resolve_path(&ctx, &case.join("a.txt").to_string_lossy()).is_ok());
    assert!(resolve_path(&ctx, &outside.to_string_lossy()).is_err());

    let _ = std::fs::remove_dir_all(&root);
}

/// 全局模式：完全访问所有目录
#[test]
fn global_scope_allows_any_directory() {
    use crate::config::{Config, ExecScope};
    use crate::tools::{ToolCtx, ToolEv};
    use crate::workflow::Workflow;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let root = std::env::temp_dir().join(format!("qfa-scope-global-{}", std::process::id()));
    let case = root.join("case");
    let outside = root.join("outside");
    std::fs::create_dir_all(&case).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    let mut cfg = Config::default();
    cfg.workspace = case.to_string_lossy().to_string();
    cfg.exec_scope = ExecScope::Global;
    let mut wf = Workflow::default();
    wf.reset(case.to_string_lossy().to_string());
    let cancel = Arc::new(AtomicBool::new(false));
    let mut emit = |_e: ToolEv| {};
    let ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };

    assert!(resolve_path(&ctx, &outside.join("b.txt").to_string_lossy()).is_ok());

    let _ = std::fs::remove_dir_all(&root);
}

/// 空白名单必须拒绝：默认语义是 fail-closed，不是放行。
#[test]
fn empty_allowlist_is_fail_closed() {
    assert!(!within_allowed(&[], Path::new("C:/anything.txt")));
    let root = PathBuf::from("C:/case");
    assert!(within_allowed(
        std::slice::from_ref(&root),
        Path::new("C:/case/a.txt")
    ));
    assert!(!within_allowed(
        std::slice::from_ref(&root),
        Path::new("C:/outside/a.txt")
    ));
}
