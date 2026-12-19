//! 技能（Skill）管理
//!
//! - 技能安装目录：%APPDATA%\QFluxAgent\skills\<name>\（目录内含 SKILL.md）
//! - 支持从 GitHub 仓库地址一键安装（git clone --depth 1）
//! - 启用状态保存在 Config::enabled_skills，启用后正文注入系统提示词

use crate::config::{home_dir, Config};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

/// 每个技能正文注入提示词时的最大字符数，避免系统提示词过长
const MAX_BODY_CHARS: usize = 4000;

/// 已安装技能的元信息
#[derive(Clone, Debug)]
pub struct SkillMeta {
    /// 目录名（作为技能标识，也用于 enabled_skills）
    pub name: String,
    /// frontmatter 中的显示名
    pub title: String,
    /// 一句话描述（技能列表展示用）
    #[allow(dead_code)]
    pub description: String,
    /// 技能目录
    pub path: PathBuf,
}

/// 技能根目录
pub fn skills_root() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("QFluxAgent").join("skills");
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"));
    base.join("qflux-agent").join("skills")
}

/// 部署内嵌技能：首次安装全量释放，后续版本只覆盖有变化的程序文件。
///
/// 规则：
/// - 用户自建技能目录不扫描、不覆盖；
/// - `references/agent-experience/` 为运行期积累的经验，已有内容永不覆盖，仅补缺失文件；
/// - 覆盖前把旧技能目录备份到 `%APPDATA%\QFluxAgent\skill-backups\`；
/// - 已关闭的技能不会因升级被重新启用，仅新安装的技能默认启用。
pub fn bootstrap_bundled(cfg: &mut Config) -> Result<()> {
    let root = skills_root();
    std::fs::create_dir_all(&root)?;
    let state_path = root
        .parent()
        .context("无法定位技能配置目录")?
        .join("builtin-skills.json");
    let previous: serde_json::Value = std::fs::read(&state_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(serde_json::Value::Null);
    let previous_version = previous
        .get("version")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown")
        .to_string();

    let mut newly_installed: Vec<&str> = Vec::new();
    let mut deployed: Vec<&str> = Vec::new();
    for skill in crate::builtin_skill::SKILLS {
        let destination = root.join(skill);
        let files: Vec<_> = crate::builtin_skill::FILES
            .iter()
            .filter(|file| file.skill == *skill)
            .collect();
        if files.is_empty() {
            continue;
        }
        if !destination.exists() {
            install_skill(&root, &destination, &files)?;
            newly_installed.push(skill);
        } else {
            upgrade_skill(&root, &destination, skill, &files, &previous_version)?;
        }
        deployed.push(skill);
    }

    if !newly_installed.is_empty() {
        for name in &newly_installed {
            if !cfg.enabled_skills.iter().any(|item| item.as_str() == *name) {
                cfg.enabled_skills.push((*name).into());
            }
        }
        if let Err(error) = cfg.save() {
            // 文件已部署但启用状态未保存：不删除技能，下次启动仍可手动启用。
            return Err(error.context("内嵌技能已部署，但启用状态保存失败"));
        }
    }

    let state = serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "skills": deployed,
        "updated_at": chrono::Local::now().to_rfc3339(),
    });
    std::fs::write(&state_path, serde_json::to_vec_pretty(&state)?)?;
    Ok(())
}

/// 首次安装：写入暂存目录后整体改名，避免中途失败留下半安装技能。
fn install_skill(root: &Path, destination: &Path, files: &[&crate::builtin_skill::BuiltinFile]) -> Result<()> {
    let staging = root.join(format!(
        ".builtin-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::create_dir(&staging)?;
    let copied = (|| -> Result<()> {
        for file in files {
            let path = staging.join(file.path);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, file.bytes)?;
        }
        std::fs::rename(&staging, destination)?;
        Ok(())
    })();
    if copied.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    copied
}

/// 升级：只重写内容变化的程序文件；经验目录只补缺失文件，不覆盖已有内容。
fn upgrade_skill(
    root: &Path,
    destination: &Path,
    skill: &str,
    files: &[&crate::builtin_skill::BuiltinFile],
    previous_version: &str,
) -> Result<()> {
    let mut changed: Vec<&crate::builtin_skill::BuiltinFile> = Vec::new();
    for file in files {
        let installed = std::fs::read(destination.join(file.path)).ok();
        let exists = installed.is_some();
        let same = installed.is_some_and(|bytes| bytes == file.bytes);
        if same {
            continue;
        }
        // 运行期积累的经验文件只补缺，不覆盖
        if exists && is_user_data(file.path) {
            continue;
        }
        changed.push(file);
    }
    if changed.is_empty() {
        return Ok(());
    }
    backup_skill(root, skill, previous_version)?;
    for file in changed {
        let path = destination.join(file.path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, file.bytes)?;
    }
    Ok(())
}

/// 运行期会由 Agent 追加内容的路径，升级时必须保留用户已有内容。
fn is_user_data(relative: &str) -> bool {
    relative.replace('\\', "/").starts_with("references/agent-experience/")
}

/// 覆盖前备份旧技能目录；跳过历史经验备份目录，避免备份套备份。
fn backup_skill(root: &Path, skill: &str, version: &str) -> Result<PathBuf> {
    let base = root
        .parent()
        .context("无法定位技能配置目录")?
        .join("skill-backups");
    std::fs::create_dir_all(&base)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let target = base.join(format!("{skill}-v{version}-{stamp}"));
    copy_dir(&root.join(skill), &target)?;
    Ok(target)
}

/// 递归复制目录，跳过 `.agent-experience-backups`（已有独立备份）。
fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    let Ok(entries) = std::fs::read_dir(from) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name == ".agent-experience-backups" {
            continue;
        }
        let destination = to.join(&name);
        if path.is_dir() {
            copy_dir(&path, &destination)?;
        } else if path.is_file() {
            std::fs::copy(&path, &destination)?;
        }
    }
    Ok(())
}

/// 扫描已安装技能（按目录名排序）
///
/// UI 与提示词注入共用此函数，保证两侧看到同一份清单，
/// 避免出现「提示词已生效、设置页却为空」的不一致。
pub fn list() -> Vec<SkillMeta> {
    list_in(&skills_root())
}

/// 扫描指定根目录下的技能（供测试与自定义目录复用）
pub fn list_in(root: &Path) -> Vec<SkillMeta> {
    let mut out: Vec<SkillMeta> = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    for e in entries.flatten() {
        let path = e.path();
        if !path.is_dir() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        // 与提示词注入保持一致：没有 SKILL.md 的目录不视为技能
        if read_body(&path).is_none() {
            continue;
        }
        let (title, description) = read_frontmatter(&path);
        out.push(SkillMeta {
            title: if title.is_empty() {
                name.clone()
            } else {
                title
            },
            description,
            name,
            path,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// `enabled_skills` 中已启用、但磁盘上找不到对应目录的技能名
///
/// 手工写配置、更换机器或目录迁移后都可能出现这种悬挂项；
/// 设置页需要把它显式列出来，否则用户只看到空白页签，无法定位问题。
pub fn missing_enabled(cfg: &Config) -> Vec<String> {
    missing_in(&skills_root(), &cfg.enabled_skills)
}

/// 在指定根目录下比对启用清单，返回缺失项（保持原顺序、去重）
pub fn missing_in(root: &Path, enabled: &[String]) -> Vec<String> {
    let metas = list_in(root);
    let mut out: Vec<String> = Vec::new();
    for name in enabled {
        let name = name.trim();
        if name.is_empty() || out.iter().any(|n| n == name) {
            continue;
        }
        if !metas.iter().any(|m| m.name == name) {
            out.push(name.to_string());
        }
    }
    out
}

/// 从 GitHub 地址安装技能，返回安装后的技能名（目录名）
///
/// 支持三种地址形态：
/// 1. 仓库根含 `SKILL.md`；
/// 2. 一级子目录含 `SKILL.md`（自动定位）；
/// 3. 多技能仓库中的指定技能：`https://github.com/owner/repo#skills/xxx`，
///    或浏览器地址 `https://github.com/owner/repo/tree/main/skills/xxx`。
pub fn install_github(input: &str) -> Result<String> {
    // 必须先剥离子路径：带 `#` 片段或 `/tree/` 的地址直接交给 git clone 会失败。
    let (url, subpath) = split_repo_url(input);
    let url = url.trim();
    if url.is_empty() {
        bail!("请输入 GitHub 仓库地址，例如 https://github.com/owner/skill-repo");
    }
    // 技能正文会进入系统提示词，明文 http 可被中间人替换成任意指令。
    if !(url.starts_with("https://") || url.starts_with("git@")) {
        bail!("地址需以 https:// 或 git@ 开头（不接受明文 http）：{url}");
    }

    let root = skills_root();
    std::fs::create_dir_all(&root)
        .with_context(|| format!("无法创建技能目录：{}", root.display()))?;

    let stamp = chrono::Local::now().format("%Y%m%d%H%M%S");
    let tmp = std::env::temp_dir().join(format!("qfa-skill-{}-{stamp}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);

    let out = git_command(&["clone", "--depth", "1", url, &tmp.to_string_lossy()])?;
    if !out.status.success() {
        let msg = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let _ = std::fs::remove_dir_all(&tmp);
        bail!("git clone 失败：{}", tail(&msg, 600));
    }

    // 技能定位优先级：地址里显式指定的子路径 > 仓库根/一级子目录 > 递归扫描多技能仓库
    let src = match subpath.as_deref() {
        Some(relative) => resolve_subdir(&tmp, relative)?,
        None => match find_skill_dir(&tmp) {
            Some(dir) => dir,
            None => discover_skill_dir(&tmp)?,
        },
    };
    let dir_name = src
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "skill".into());
    let (title, _) = read_frontmatter(&src);
    let name = sanitize_name(if title.is_empty() { &dir_name } else { &title });
    // 双保险：任何情况下都不允许名字解析到技能根之外。
    if !is_safe_dir_name(&name) {
        bail!("技能名不合法，已拒绝安装：{name}");
    }

    let dest = root.join(&name);
    // 升级会整目录覆盖：先把用户已整理的经验暂存，新技能装好后再合并回去。
    let mut experience_backup: Option<PathBuf> = None;
    if dest.exists() {
        let experience = dest.join("references").join("agent-experience");
        if experience.is_dir() {
            let staging = root.join(format!(
                ".experience-upgrade-{}-{}",
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
            ));
            copy_dir(&experience, &staging).with_context(|| {
                format!("技能升级前备份已有经验失败：{}", experience.display())
            })?;
            experience_backup = Some(staging);
        }
        let _ = std::fs::remove_dir_all(&dest);
    }
    if let Err(error) = copy_dir(&src, &dest) {
        // 复制失败时清理暂存目录，不在技能根留下隐藏残留。
        if let Some(staging) = &experience_backup {
            let _ = std::fs::remove_dir_all(staging);
        }
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(error);
    }
    let _ = std::fs::remove_dir_all(&tmp);
    if let Some(staging) = experience_backup {
        if let Err(error) = crate::experience::restore_on_upgrade(&staging, &dest) {
            // 合并失败不能丢用户经验：原样保留到独立目录，技能本身仍算安装成功。
            let recovered = dest
                .join("references")
                .join(format!("agent-experience.recovered-{stamp}"));
            match copy_dir(&staging, &recovered) {
                Ok(()) => eprintln!(
                    "旧经验合并失败，已原样保留到：{}（{error:#}）",
                    recovered.display()
                ),
                Err(copy_error) => {
                    eprintln!("旧经验合并与保留均失败：{error:#}；{copy_error:#}")
                }
            }
        }
        let _ = std::fs::remove_dir_all(&staging);
    }
    Ok(name)
}

/// 删除已安装技能（同时从配置里移除启用项）
pub fn remove(name: &str) -> Result<()> {
    // 与安装同一套校验：删除同样会 remove_dir_all，必须先拒绝越界名。
    if !is_safe_dir_name(name) {
        bail!("技能名不合法，已拒绝删除：{name}");
    }
    let dir = skills_root().join(name);
    if dir.is_dir() {
        std::fs::remove_dir_all(&dir)
            .with_context(|| format!("删除技能目录失败：{}", dir.display()))?;
    }
    Ok(())
}

/// 速查卡总字符上限（常驻系统提示词，避免每轮把 references 全文带进去）
const MAX_QUICK_CHARS: usize = 2600;
/// 单个 reference 文件最多提取的条目数
const QUICK_LINES_PER_FILE: usize = 6;
/// 单条速查文字的字符上限
const QUICK_LINE_CHARS: usize = 110;

/// 生成启用技能的速查卡：从 references/*.md 中抽取命令行与关键约束
///
/// 只保留可执行命令与「必须/不要」类约束，正文细节仍由模型按需 read_file 原文。
/// 不包含当前环节等易变信息，保证同一配置下输出稳定、可被前缀缓存复用。
pub fn quickref(cfg: &Config) -> String {
    let mut out = String::new();
    for meta in list() {
        if !cfg.enabled_skills.iter().any(|n| n == &meta.name) {
            continue;
        }
        let refs = meta.path.join("references");
        let Ok(rd) = std::fs::read_dir(&refs) else {
            continue;
        };
        let mut files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .map(|x| x.to_string_lossy().eq_ignore_ascii_case("md"))
                    .unwrap_or(false)
            })
            .collect();
        files.sort();
        if files.is_empty() {
            continue;
        }
        out.push_str(&format!("\n## 技能速查：{}\n", meta.title));
        out.push_str(&format!("本地技能目录：{}。下列路径仅用 read_file 拼接该目录，不交给厂商 MCP 的 get_qflux_skill。\n", meta.path.display()));
        for f in files {
            let stem = f
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let Ok(text) = std::fs::read_to_string(&f) else {
                continue;
            };
            let picks = extract_key_lines(&text, QUICK_LINES_PER_FILE);
            let outline = section_outline(&text, 4);
            if picks.is_empty() && outline.is_empty() {
                continue;
            }
            out.push_str(&format!("- references/{stem}.md\n"));
            if !outline.is_empty() {
                out.push_str(&format!("  - 章节：{}\n", outline.join(" / ")));
            }
            for l in picks {
                out.push_str(&format!("  - {l}\n"));
            }
        }
    }
    truncate_chars(&out, MAX_QUICK_CHARS)
}

/// 提取二级标题作为章节索引（帮助模型决定 read_file 哪份文档）
fn section_outline(text: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some(h) = t.strip_prefix("## ") {
            let h = h.trim();
            if !h.is_empty() && !out.iter().any(|x| x == h) {
                out.push(h.to_string());
                if out.len() >= max {
                    break;
                }
            }
        }
    }
    out
}

/// 从 reference 正文中抽取命令行与关键约束（去重、截断）
fn extract_key_lines(text: &str, max: usize) -> Vec<String> {
    // 判定为「可执行命令/文件名」的特征词
    const CMD_MARKS: &[&str] = &[
        "FreeCADCmd", "gmsh", "uiToCore", "qcore", "recombine", "partition", "mpiexec", "python",
        "--lc", ".exe", "qfxPyApi", "ICmdSet", "getActiveModel",
    ];
    // 命令行首词（避免把讲解句误判成命令）
    const CMD_HEADS: &[&str] = &[
        "$", "&", "python", "gmsh", "FreeCADCmd", "Copy-Item", "uiToCore", "qcore", "partition",
        "mpiexec", "recombine",
    ];
    // 判定为「约束/注意事项」的特征词
    const WARN_MARKS: &[&str] = &["必须", "不要", "不能", "不得", "禁止", "避免"];
    let mut seen: Vec<String> = Vec::new();
    let mut warns = 0usize;
    for raw in text.lines() {
        let mut t = raw.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with("```") {
            continue;
        }
        // 表格分隔行、纯表头不取
        if t.starts_with('|') {
            continue;
        }
        if let Some(v) = t.strip_prefix("- ") {
            t = v.trim();
        }
        t = t.trim_matches('*').trim();
        if t.is_empty() {
            continue;
        }
        let is_cmd = CMD_MARKS.iter().any(|m| t.contains(m))
            && CMD_HEADS.iter().any(|h| t.starts_with(h));
        // 约束句只取第一句，超过 120 字符的长段落不留
        let is_warn = warns < 3
            && WARN_MARKS.iter().any(|m| t.contains(m))
            && t.chars().count() <= 120;
        if !is_cmd && !is_warn {
            continue;
        }
        if is_warn && !is_cmd {
            warns += 1;
        }
        let one = t.split('。').next().unwrap_or(t).trim();
        let line = truncate_chars(one, QUICK_LINE_CHARS);
        if seen.iter().any(|s| s == &line) {
            continue;
        }
        seen.push(line);
        if seen.len() >= max {
            break;
        }
    }
    seen
}

/// 全部启用技能正文的总字符预算，避免启用多个技能时每轮固定开销过大
const MAX_TOTAL_BODY_CHARS: usize = 8000;

pub fn enabled_prompt(cfg: &Config) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for meta in list() {
        if !cfg.enabled_skills.iter().any(|n| n == &meta.name) {
            continue;
        }
        let Some(body) = read_body(&meta.path) else {
            continue;
        };
        let room = MAX_TOTAL_BODY_CHARS.saturating_sub(used);
        if room < 200 {
            out.push_str("\n（技能正文已达总预算，其余技能的细节请按需 read_file 原文）\n");
            break;
        }
        let body = truncate_chars(&body, MAX_BODY_CHARS.min(room));
        used += body.chars().count();
        out.push_str(&format!(
            "\n## 技能：{}（{}）\n{}\n",
            meta.title, meta.name, body
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// 文件与文本辅助
// ---------------------------------------------------------------------------
/// 读取 SKILL.md 的 frontmatter（name / description），失败返回空串
fn read_frontmatter(dir: &Path) -> (String, String) {
    let Some(text) = read_body(dir) else {
        return (String::new(), String::new());
    };
    let mut lines = text.lines();
    let mut title = String::new();
    let mut desc = String::new();
    if !matches!(lines.next().map(str::trim), Some("---")) {
        return (String::new(), String::new());
    }
    let mut in_desc_block = false;
    for line in lines {
        let t = line.trim();
        if t == "---" {
            break;
        }
        if in_desc_block {
            // description: | 或 > 形式的续行
            if line.starts_with(' ') || line.starts_with('\t') {
                desc.push(' ');
                desc.push_str(t);
                continue;
            }
            in_desc_block = false;
        }
        if let Some(v) = t.strip_prefix("name:") {
            title = v.trim().trim_matches('"').trim_matches('\'').to_string();
        } else if let Some(v) = t.strip_prefix("description:") {
            let v = v.trim();
            if v == "|" || v == ">" || v.is_empty() {
                in_desc_block = true;
            } else {
                desc = v.trim_matches('"').trim_matches('\'').to_string();
            }
        }
    }
    (title, desc)
}

/// 读取 SKILL.md 全文（优先根目录，其次任意一级子目录）
fn read_body(dir: &Path) -> Option<String> {
    let p = dir.join("SKILL.md");
    if p.is_file() {
        return std::fs::read_to_string(p).ok();
    }
    let lower = dir.join("skill.md");
    if lower.is_file() {
        return std::fs::read_to_string(lower).ok();
    }
    None
}

/// 在克隆结果中定位技能目录（仓库根或一级子目录包含 SKILL.md）
fn find_skill_dir(root: &Path) -> Option<PathBuf> {
    if read_body(root).is_some() {
        return Some(root.to_path_buf());
    }
    let entries = std::fs::read_dir(root).ok()?;
    let mut subs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    subs.sort();
    subs.into_iter().find(|p| read_body(p).is_some())
}

/// 把用户粘贴的地址拆成「clone 地址」与「仓库内技能子路径」。
///
/// 多技能仓库（如 `skills/<name>/SKILL.md`）需要子路径才能定位到单个技能。
/// 支持两种常见写法：`...#skills/xxx` 片段，以及从浏览器复制的
/// `https://github.com/<owner>/<repo>/tree/<branch>/<path>` 目录地址。
fn split_repo_url(input: &str) -> (String, Option<String>) {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return (String::new(), None);
    }
    // 形式一：# 片段
    if let Some((base, fragment)) = trimmed.split_once('#') {
        let path = fragment.trim().trim_matches('/');
        if path.is_empty() {
            return (base.trim().to_string(), None);
        }
        return (base.trim().to_string(), Some(path.to_string()));
    }
    // 形式二：GitHub 网页目录地址 /tree/<branch>/<path...>
    const HOST: &str = "github.com/";
    let Some(pos) = trimmed.find(HOST) else {
        return (trimmed.to_string(), None);
    };
    let head_end = pos + HOST.len();
    let mut segs = trimmed[head_end..].split('/').filter(|s| !s.is_empty());
    let (Some(owner), Some(repo), Some(kind), Some(_branch)) =
        (segs.next(), segs.next(), segs.next(), segs.next())
    else {
        return (trimmed.to_string(), None);
    };
    if kind != "tree" && kind != "blob" {
        return (trimmed.to_string(), None);
    }
    let mut path: Vec<&str> = segs.collect();
    // blob 地址指向文件，取其所在目录
    if kind == "blob" {
        path.pop();
    }
    let base = format!("{}{owner}/{repo}", &trimmed[..head_end]);
    if path.is_empty() {
        return (base, None);
    }
    (base, Some(path.join("/")))
}

/// 校验并解析仓库内的技能子路径，拒绝 `..` 与符号链接越界。
fn resolve_subdir(repo: &Path, relative: &str) -> Result<PathBuf> {
    if relative.split(['/', '\\']).any(|seg| seg == "..") {
        bail!("技能子路径不能包含 ..：{relative}");
    }
    let candidate = repo.join(relative.replace(['/', '\\'], std::path::MAIN_SEPARATOR_STR));
    if read_body(&candidate).is_none() {
        bail!("仓库内该目录没有 SKILL.md：{relative}");
    }
    let root_real = std::fs::canonicalize(repo)?;
    let real = std::fs::canonicalize(&candidate)?;
    if !real.starts_with(&root_real) {
        bail!("技能子路径越界，已拒绝安装：{relative}");
    }
    Ok(candidate)
}

/// 递归扫描多技能仓库（深度 ≤ 3）定位 SKILL.md。
///
/// 只找到一个时直接安装；找到多个时不做猜测，而是给出可选清单，
/// 避免一仓多技能时默默装错其中一个。
fn discover_skill_dir(root: &Path) -> Result<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if depth > 3 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut subs: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        subs.sort();
        for sub in subs {
            let name = sub
                .file_name()
                .map(|value| value.to_string_lossy().to_string())
                .unwrap_or_default();
            if name.starts_with('.') || name == "__pycache__" {
                continue;
            }
            if read_body(&sub).is_some() {
                out.push(sub);
            } else {
                walk(&sub, depth + 1, out);
            }
        }
    }
    let mut found: Vec<PathBuf> = Vec::new();
    walk(root, 1, &mut found);
    match found.len() {
        0 => bail!("仓库内未找到含 SKILL.md 的技能目录"),
        1 => Ok(found.remove(0)),
        _ => {
            let names: Vec<String> = found
                .iter()
                .filter_map(|path| path.strip_prefix(root).ok())
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .collect();
            bail!(
                "该仓库含 {} 个技能，请在地址后用 # 指定其一，例如 https://github.com/owner/repo#{}",
                names.len(),
                names[0]
            )
        }
    }
}

/// 目录名合法化：只保留字母数字与少量符号
fn sanitize_name(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
            out.push(c);
        } else if c.is_whitespace() {
            out.push('-');
        }
    }
    // '.' 在 Windows 文件名里本就非法；同时 "." / ".." 会让 root.join(&name)
    // 逃逸到父目录，安装流程随后会对该路径执行 remove_dir_all，
    // 直接删掉 skills/ 甚至整个 QFluxAgent 数据目录。
    let out = out.trim_matches(|c| c == '-' || c == '.').to_string();
    if out.is_empty() {
        "skill".into()
    } else {
        out
    }
}

/// 目录名是否可安全拼接到技能根：拒绝空名、`.`、`..`、路径分隔符与盘符。
/// `sanitize_name` 已过滤大部分字符，这里是落盘前的最后一道断言。
fn is_safe_dir_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':'])
}

/// 调用 git（Windows 下不弹控制台）
fn git_command(args: &[&str]) -> Result<std::process::Output> {
    let mut cmd = std::process::Command::new("git");
    cmd.args(args);
    // 后台安装：禁止 git 在缺少凭据时弹交互提示，否则线程会一直挂住
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.output()
        .context("未找到 git，请先安装 Git 并加入 PATH")
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max).collect();
    format!("{cut}\n…（技能正文已截断）")
}

fn tail(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    let start = chars.len().saturating_sub(max);
    chars[start..].iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize() {
        assert_eq!(sanitize_name("My Skill!"), "My-Skill");
        assert_eq!(sanitize_name("  "), "skill");
    }

    #[test]
    fn sanitize_name_rejects_parent_directory_escape() {
        // "." / ".." 会让 root.join(name) 逃逸到父目录，安装流程随后会 remove_dir_all。
        assert_eq!(sanitize_name("."), "skill");
        assert_eq!(sanitize_name(".."), "skill");
        assert_eq!(sanitize_name("..."), "skill");
        // 名字内部的点属于正常版本号，不应被误伤。
        assert_eq!(sanitize_name("v1.0"), "v1.0");
        assert!(!is_safe_dir_name(".."));
        assert!(!is_safe_dir_name("."));
        assert!(!is_safe_dir_name("a/b"));
        assert!(is_safe_dir_name("v1.0"));
    }

    /// 明文 http 在 git 校验前就应被拒绝：技能正文会进入系统提示词。
    #[test]
    fn install_rejects_plain_http_before_clone() {
        let error = install_github("http://example.com/skill").unwrap_err().to_string();
        assert!(error.contains("不接受明文 http"), "{error}");
        // 非 http 的非法地址同样应被挡住。
        assert!(install_github("ftp://example.com/skill").is_err());
    }

    /// 多技能仓库地址：`#` 片段与 GitHub 网页目录地址都要能拆成 clone 地址 + 子路径。
    #[test]
    fn split_repo_url_supports_subdirectory_and_web_url() {
        let (url, sub) = split_repo_url("https://github.com/liuss1234/cae-workflows");
        assert_eq!(url, "https://github.com/liuss1234/cae-workflows");
        assert!(sub.is_none());

        let (url, sub) =
            split_repo_url("https://github.com/liuss1234/cae-workflows#skills/ceiling-fan-cfd");
        assert_eq!(url, "https://github.com/liuss1234/cae-workflows");
        assert_eq!(sub.as_deref(), Some("skills/ceiling-fan-cfd"));

        let (url, sub) = split_repo_url(
            "https://github.com/liuss1234/cae-workflows/tree/main/skills/ceiling-fan-cfd",
        );
        assert_eq!(url, "https://github.com/liuss1234/cae-workflows");
        assert_eq!(sub.as_deref(), Some("skills/ceiling-fan-cfd"));

        // blob 指向文件时取所在目录
        let (url, sub) = split_repo_url(
            "https://github.com/liuss1234/cae-workflows/blob/main/skills/ceiling-fan-cfd/SKILL.md",
        );
        assert_eq!(url, "https://github.com/liuss1234/cae-workflows");
        assert_eq!(sub.as_deref(), Some("skills/ceiling-fan-cfd"));
    }

    /// 子路径必须留在克隆目录内，且目标目录确实含 SKILL.md。
    #[test]
    fn resolve_subdir_rejects_escape_and_missing() {
        let repo = std::env::temp_dir().join(format!("qfa-repo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(repo.join("skills/demo")).unwrap();
        std::fs::write(repo.join("skills/demo/SKILL.md"), "---\nname: demo\n---\n").unwrap();
        assert!(resolve_subdir(&repo, "skills/demo").is_ok());
        assert!(resolve_subdir(&repo, "../outside").is_err());
        assert!(resolve_subdir(&repo, "skills/missing").is_err());
        let _ = std::fs::remove_dir_all(&repo);
    }

    /// 一仓多技能时不猜测，要求用 # 指定；只剩一个技能时自动定位。
    #[test]
    fn discover_skill_dir_requires_subpath_when_multiple() {
        let repo = std::env::temp_dir().join(format!("qfa-multi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        for name in ["alpha", "beta"] {
            let dir = repo.join("skills").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("SKILL.md"), "---\nname: x\n---\n").unwrap();
        }
        let error = discover_skill_dir(&repo).unwrap_err().to_string();
        assert!(error.contains("请在地址后用 # 指定"), "{error}");
        std::fs::remove_dir_all(repo.join("skills/beta")).unwrap();
        assert!(discover_skill_dir(&repo).is_ok());
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn frontmatter_parse() {
        let dir = std::env::temp_dir().join(format!("qfa-skill-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            "---\nname: mesh-helper\ndescription: 网格脚本助手\n---\n正文\n",
        )
        .unwrap();
        let (t, d) = read_frontmatter(&dir);
        assert_eq!(t, "mesh-helper");
        assert_eq!(d, "网格脚本助手");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quickref_extracts_commands_and_limits() {
        let text = "# 标题\n\n\
            这是一段普通说明，不包含命令。\n\n\
            | 名称 | 值 |\n|---|---|\n| a | b |\n\n\
            FreeCADCmd -c geo.py\n\n\
            gmsh mesh.geo -3 -o mesh.msh\n\n\
            多区网格必须显式声明网格区名称。\n\n\
            不要为了显示多个网格区而创建多个求解计算域。\n";
        let picks = extract_key_lines(text, 4);
        assert!(picks.iter().any(|l| l.contains("FreeCADCmd")));
        assert!(picks.iter().any(|l| l.contains("gmsh")));
        assert!(picks.iter().any(|l| l.contains("必须")));
        assert!(!picks.iter().any(|l| l.starts_with('|')));
        assert!(picks.len() <= 4);
    }

    /// 扫描只认含 SKILL.md 的目录，标题取自 frontmatter
    #[test]
    fn list_in_scans_skill_dirs() {
        let root = std::env::temp_dir().join(format!("qfa-skill-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("alpha")).unwrap();
        std::fs::create_dir_all(root.join("beta")).unwrap();
        std::fs::create_dir_all(root.join("plain")).unwrap();
        std::fs::write(
            root.join("alpha").join("SKILL.md"),
            "---\nname: Alpha Skill\ndescription: a\n---\n正文\n",
        )
        .unwrap();
        // 小写 skill.md 也应被识别
        std::fs::write(
            root.join("beta").join("skill.md"),
            "---\nname: Beta Skill\ndescription: b\n---\n正文\n",
        )
        .unwrap();

        let metas = list_in(&root);
        assert_eq!(metas.len(), 2, "无 SKILL.md 的目录不应计入");
        assert_eq!(metas[0].name, "alpha");
        assert_eq!(metas[0].title, "Alpha Skill");
        assert_eq!(metas[1].name, "beta");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 启用清单里磁盘上不存在的项要能报出来，否则设置页只能显示空白
    #[test]
    fn missing_in_reports_dangling_enabled() {
        let root = std::env::temp_dir().join(format!("qfa-skill-miss-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("alpha")).unwrap();
        std::fs::write(root.join("alpha").join("SKILL.md"), "---\nname: A\n---\n").unwrap();

        let enabled: Vec<String> = ["alpha", "ghost", "ghost", " alpha ", ""]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let missing = missing_in(&root, &enabled);
        assert_eq!(missing, vec!["ghost".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
