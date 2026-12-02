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

/// 新电脑首次运行时部署内嵌技能。已有同名技能及用户关闭状态不覆盖。
pub fn bootstrap_bundled(cfg: &mut Config) -> Result<()> {
    let root = skills_root();
    let marker = root.parent().context("无法定位技能配置目录")?.join("builtin-skill-v1.installed");
    if marker.is_file() {
        return Ok(());
    }
    let name = "freecad-gmsh-qflux";
    let destination = root.join(name);
    std::fs::create_dir_all(&root)?;
    if !destination.exists() {
        let previous_enabled = cfg.enabled_skills.clone();
        let staging = root.join(format!(".builtin-{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()));
        std::fs::create_dir(&staging)?;
        let copied = (|| -> Result<()> {
            for (relative, bytes) in crate::builtin_skill::FILES {
                let path = staging.join(relative);
                if let Some(parent) = path.parent() { std::fs::create_dir_all(parent)?; }
                std::fs::write(path, bytes)?;
            }
            std::fs::rename(&staging, &destination)?;
            Ok(())
        })();
        if copied.is_err() { let _ = std::fs::remove_dir_all(&staging); }
        copied?;
        if !cfg.enabled_skills.iter().any(|item| item == name) {
            cfg.enabled_skills.push(name.into());
        }
        // 保存失败不能把新安装状态误记为已完成，下次启动仍会明确提示。
        if let Err(error) = cfg.save() {
            let _ = std::fs::remove_dir_all(&destination);
            cfg.enabled_skills = previous_enabled;
            return Err(error);
        }
    }
    std::fs::write(marker, b"freecad-gmsh-qflux 1.1.0\n")?;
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
pub fn install_github(url: &str) -> Result<String> {
    let url = url.trim();
    if url.is_empty() {
        bail!("请输入 GitHub 仓库地址，例如 https://github.com/owner/skill-repo");
    }
    if !(url.starts_with("https://") || url.starts_with("git@") || url.starts_with("http://")) {
        bail!("地址需以 https:// 或 git@ 开头：{url}");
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

    // 仓库根目录或一级子目录中的 SKILL.md 即为技能内容
    let src = find_skill_dir(&tmp).unwrap_or_else(|| tmp.clone());
    let dir_name = src
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "skill".into());
    let (title, _) = read_frontmatter(&src);
    let name = sanitize_name(if title.is_empty() { &dir_name } else { &title });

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
        out.push_str("以下为命令与约束摘要，细节以 references 原文为准，需要时用 read_file 读取。\n");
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
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "skill".into()
    } else {
        out
    }
}

/// 递归复制目录
fn copy_dir(src: &Path, dest: &Path) -> Result<()> {
    std::fs::create_dir_all(dest)?;
    for e in std::fs::read_dir(src)?.flatten() {
        let from = e.path();
        let to = dest.join(e.file_name());
        if from.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)
                .with_context(|| format!("复制失败：{}", from.display()))?;
        }
    }
    Ok(())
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
