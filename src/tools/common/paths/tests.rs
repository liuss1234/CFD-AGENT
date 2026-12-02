//! 随领域实现迁移的原有回归测试，保留原始断言。

use super::*;


/// 不存在的路径也要做归一化，不能保留 ..
#[test]
fn real_path_normalizes_missing_tail() {
    let base = std::env::temp_dir();
    let p = real_path(&base.join("qfa-nonexistent").join("..").join("x.txt"));
    assert!(!p.to_string_lossy().contains(".."), "{}", p.display());
}
