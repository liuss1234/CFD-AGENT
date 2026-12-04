//! 随 EXE 内嵌的技能资源清单。
//!
//! 清单由 `build.rs` 在构建期遍历 `assets/skills` 自动生成，
//! 新增技能或文件后无需手工维护，避免资源遗漏。

include!(concat!(env!("OUT_DIR"), "/builtin_skills.rs"));
