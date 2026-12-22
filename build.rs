//! 构建期扫描 `assets/skills`，自动生成内嵌技能清单。
//!
//! 目的：新增/更新技能文件时无需手工维护 `builtin_skill.rs` 的清单，
//! 避免「资源已放进去但忘记登记」导致分发缺失。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() {
    // Cargo 不接受四段版本。只映射明确的 hotfix 元数据，不提前占用下一版本。
    let package = std::env::var("CARGO_PKG_VERSION").unwrap();
    let display = package.replace("+hotfix.", ".");
    println!("cargo:rustc-env=QFA_DISPLAY_VERSION={display}");
    // Windows PE 资源：把应用图标嵌入 EXE，供资源管理器、任务栏与快捷方式读取。
    // 仅对 Windows 目标生效，兼容在非 Windows 主机上构建同一份源码。
    println!("cargo:rerun-if-changed=assets/Agent.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resources = winres::WindowsResource::new();
        resources.set_icon("assets/Agent.ico");
        if package.contains("+hotfix.") {
            let parts = display.split('.').map(|v| v.parse::<u16>().unwrap()).collect::<Vec<_>>();
            assert_eq!(parts.len(), 4);
            let packed = parts.into_iter().fold(0u64, |n, x| (n << 16) | u64::from(x));
            resources.set("FileVersion", &display).set("ProductVersion", &display);
            resources.set_version_info(winres::VersionInfo::FILEVERSION, packed);
            resources.set_version_info(winres::VersionInfo::PRODUCTVERSION, packed);
        }
        // 资源管理器「属性 → 详细信息」中体现作者与版权
        resources.set("CompanyName", "liuss");
        resources.set("LegalCopyright", "Copyright (c) liuss");
        resources
            .compile()
            .expect("无法把 assets/Agent.ico 编译进 Windows EXE 资源");
    }

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("缺少 CARGO_MANIFEST_DIR"));
    let skills_root = manifest_dir.join("assets").join("skills");
    println!("cargo:rerun-if-changed={}", skills_root.display());
    if !skills_root.is_dir() {
        panic!("技能资源目录不存在：{}", skills_root.display());
    }

    // (技能名, 技能内相对路径, 绝对路径)，按技能名与相对路径稳定排序
    let mut files: Vec<(String, String, PathBuf)> = Vec::new();
    let mut skills: Vec<String> = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(&skills_root)
        .expect("无法读取技能资源目录")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    entries.sort();
    for dir in entries {
        let Some(name) = dir.file_name().map(|name| name.to_string_lossy().into_owned()) else {
            continue;
        };
        // 隐藏目录（如 .git、.DS_Store 所在目录）不参与分发
        if name.starts_with('.') {
            continue;
        }
        skills.push(name.clone());
        collect(&dir, &dir, &name, &mut files);
    }
    files.sort_by(|a, b| (a.0.as_str(), a.1.as_str()).cmp(&(b.0.as_str(), b.1.as_str())));

    let mut out = String::new();
    out.push_str("/// 一个内嵌技能文件：所属技能、技能内相对路径与文件内容。\n");
    out.push_str("pub(super) struct BuiltinFile {\n    pub skill: &'static str,\n    pub path: &'static str,\n    pub bytes: &'static [u8],\n}\n\n");
    out.push_str("/// 构建期自动生成的技能清单，勿手工编辑。\n");
    let _ = writeln!(
        out,
        "pub(super) const SKILLS: &[&str] = &[{}];\n",
        skills
            .iter()
            .map(|name| format!("{name:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    out.push_str("pub(super) const FILES: &[BuiltinFile] = &[\n");
    for (skill, relative, absolute) in &files {
        let absolute = absolute.to_string_lossy().replace('\\', "/");
        let _ = writeln!(
            out,
            "    BuiltinFile {{ skill: {skill:?}, path: {relative:?}, bytes: include_bytes!({absolute:?}) }},"
        );
    }
    out.push_str("];\n");

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("缺少 OUT_DIR"));
    std::fs::write(out_dir.join("builtin_skills.rs"), out).expect("写入内嵌技能清单失败");
}

/// 递归收集目录中的普通文件，路径统一使用 `/` 分隔。
fn collect(root: &Path, dir: &Path, skill: &str, files: &mut Vec<(String, String, PathBuf)>) {
    let mut entries: Vec<_> = match std::fs::read_dir(dir) {
        Ok(entries) => entries.flatten().map(|entry| entry.path()).collect(),
        Err(_) => return,
    };
    entries.sort();
    for path in entries {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.starts_with('.') || name == "__pycache__" {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, skill, files);
        } else if path.is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
            let relative = path
                .strip_prefix(root)
                .map(|tail| tail.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            files.push((skill.to_string(), relative, path));
        }
    }
}
