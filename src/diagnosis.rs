//! v0.1.59 A2 失败诊断：按日志、残差与任务状态给出根因候选、证据、建议与置信度。
//!
//! QFLUX 没有正式错误码，因此这里只做“诊断助手”：模式库 + 证据片段 + 置信度，
//! 不宣称已定位根因，不自动改工程；重跑最多一次且必须由用户确认。

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const SCHEMA: u32 = 1;
const MAX_CANDIDATES: usize = 3;
const MAX_EVIDENCE_LINES: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    InputPath,
    License,
    Mpi,
    Memory,
    Mesh,
    Boundary,
    Divergence,
    SolverVersion,
    GuiHost,
    Unknown,
}

impl Category {
    /// 报告与对话里使用的中文类别名；输入是 `as_str` 的稳定标识。
    pub fn label_of(value: &str) -> &'static str {
        match value {
            "input_path" => "输入/路径",
            "license" => "许可/环境",
            "mpi" => "MPI/并行",
            "memory" => "内存/资源",
            "mesh" => "网格/区域",
            "boundary" => "边界/命名",
            "divergence" => "数值发散",
            "solver_version" => "求解器/版本",
            "gui_host" => "GUI/宿主",
            _ => "未知",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Category::InputPath => "input_path",
            Category::License => "license",
            Category::Mpi => "mpi",
            Category::Memory => "memory",
            Category::Mesh => "mesh",
            Category::Boundary => "boundary",
            Category::Divergence => "divergence",
            Category::SolverVersion => "solver_version",
            Category::GuiHost => "gui_host",
            Category::Unknown => "unknown",
        }
    }
}

/// 根因候选；`confidence` 是规则权重归一化后的相对可信度，不是概率。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Candidate {
    pub category: String,
    pub rule: String,
    pub title: String,
    pub confidence: f64,
    pub evidence: Vec<String>,
    pub suggestions: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Diagnosis {
    pub schema: u32,
    pub id: String,
    pub generated_at: String,
    pub stage: String,
    pub beta: bool,
    pub summary: String,
    pub candidates: Vec<Candidate>,
    pub disclaimer: String,
    /// 证据来源与规模，写入报告与复现卡时便于追溯。
    pub sources: Value,
}

impl Diagnosis {
    #[cfg(test)]
    pub fn top(&self) -> Option<&Candidate> {
        self.candidates.first()
    }

    pub fn hit(&self, category: Category) -> bool {
        self.candidates.iter().any(|candidate| candidate.category == category.as_str())
    }
}

struct Rule {
    id: &'static str,
    category: Category,
    title: &'static str,
    keywords: &'static [&'static str],
    suggestions: &'static [&'static str],
    weight: f64,
}

/// 模式库：关键词全部按小写子串匹配；顺序不影响排序，权重决定候选顺序。
const RULES: &[Rule] = &[
    Rule {
        id: "D1_INPUT_MISSING", category: Category::InputPath, title: "输入文件或路径不存在",
        keywords: &["no such file", "cannot open", "can't open", "not found", "找不到", "无法打开", "路径不存在", "file not exist"],
        suggestions: &["核对 qfx/网格/核心 CASE 的实际路径大小写与工作目录", "在 qflux_validate 的回读证据中确认输入哈希与当前文件一致"],
        weight: 0.85,
    },
    Rule {
        id: "D2_LICENSE", category: Category::License, title: "许可证或环境不可用",
        keywords: &["license", "licence", "许可证", "lmgrd", "feature not available", "checkout", "license server"],
        suggestions: &["检查许可证服务器地址与端口，并确认本机环境变量", "在独立进程重跑一次许可证探测；仍失败时不要反复重试求解"],
        weight: 0.9,
    },
    Rule {
        id: "D3_MPI", category: Category::Mpi, title: "MPI 启动或并行通信失败",
        keywords: &["mpiexec", "mpi", "hydra", "unable to init", "connect refused", "connection refused", "端口", "并行", "hostfile", "rank"],
        suggestions: &["核对核数、主机文件与防火墙设置，先用 1 核串行验证算例", "确认求解器与 MPI 运行时来自同一安装目录"],
        weight: 0.8,
    },
    Rule {
        id: "D4_MEMORY", category: Category::Memory, title: "内存或磁盘资源不足",
        keywords: &["out of memory", "bad_alloc", "insufficient memory", "内存不足", "allocation failed", "no space left", "磁盘空间"],
        suggestions: &["降低网格规模或核数后重试，并检查工作目录剩余空间", "确认 32 位进程未被用于大网格算例"],
        weight: 0.85,
    },
    Rule {
        id: "D5_MESH", category: Category::Mesh, title: "网格质量或区域拓扑异常",
        keywords: &["negative volume", "non-positive", "nonpositive", "degenerate", "inverted", "minSICN", "zero volume", "网格质量", "负体积", "non-manifold"],
        suggestions: &["查看网格独立回读报告中的 minSICN 与最差单元位置，局部加密后重新回读", "确认每个网格区只包含一类流体域，接口面没有被重复归类"],
        weight: 0.8,
    },
    Rule {
        id: "D6_BOUNDARY", category: Category::Boundary, title: "边界条件、命名或交界面配对不成立",
        keywords: &["boundary", "bc-", "interface", "paired", "边界", "interfacegroup", "energy equation is off", "target boundary condition"],
        suggestions: &["按 v0.1.59 命名表核对 inlet/outlet/interface_*/Wall，确认交界面两侧成对", "先运行 qflux_precheck 查看边界与参考系结论，再改设置"],
        weight: 0.75,
    },
    Rule {
        id: "D7_DIVERGENCE", category: Category::Divergence, title: "数值发散或出现非有限值",
        keywords: &["diverg", "nan", "inf", "发散", "floating point exception", "table overflow", "residual increased", "残差上升"],
        suggestions: &["降低松弛因子或先做一阶迎风，再逐项恢复二阶格式", "检查初始场、湍流入口量与网格尺寸跨度是否合理"],
        weight: 0.8,
    },
    Rule {
        id: "D8_VERSION", category: Category::SolverVersion, title: "求解器/API 版本或 ABI 不匹配",
        keywords: &["version", "abi", "symbol", "dll", "pyqflux", "attributeerror", "typeerror", "reflection", "api not"],
        suggestions: &["核对 qfxPyApi 与求解器安装是否同版本，确认 Python ABI 匹配", "用 qflux_verify 的只读回读确认工程可被当前版本打开"],
        weight: 0.7,
    },
    Rule {
        id: "D9_GUI_HOST", category: Category::GuiHost, title: "GUI 宿主或会话不可用",
        keywords: &["gui", "host", "session", "窗口", "宿主", "not connected", "绑定失败"],
        suggestions: &["先确认 QFLUX GUI 已启动并选中宿主，再执行实时操作", "实时通道异常时改用后台 qflux_run，或先做最小探测指令"],
        weight: 0.7,
    },
    Rule {
        id: "D10_PERMISSION", category: Category::InputPath, title: "权限不足或文件被占用",
        keywords: &["permission denied", "access is denied", "拒绝访问", "being used by another process", "占用"],
        suggestions: &["关闭占用该案例文件的程序（含求解器/杀毒扫描）后重试", "把案例放在可写目录，避免系统盘受保护路径"],
        weight: 0.75,
    },
    Rule {
        id: "D11_TIMEOUT", category: Category::Memory, title: "进程超时或资源等待",
        keywords: &["timed out", "timeout", "超时", "hang"],
        suggestions: &["确认算例规模与核数匹配，必要时先缩短步数验证链路", "检查是否有残留进程占用许可证或计算核"],
        weight: 0.6,
    },
];

#[derive(Clone, Debug, Default)]
pub struct Input {
    pub stage: String,
    pub log: String,
    /// 末段残差历史（迭代号, 该步最大残差）。
    pub residuals: Vec<(u64, f64)>,
    pub state: Option<Value>,
}

pub fn dir(root: &Path) -> PathBuf {
    root.join(crate::store::DIR_AGENT).join("diagnosis")
}

/// 模式匹配和证据行筛选必须使用同一规则。Inf/NaN 只匹配完整数值标记，
/// 不能把 EqnSolveInfo、initialization 或文件名里的单词片段当成残差。
fn matches_keyword(lower: &str, keyword: &str) -> bool {
    if matches!(keyword, "inf" | "nan") {
        return lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|word| word == keyword || (keyword == "inf" && word == "infinity"));
    }
    lower.contains(keyword)
}

fn evidence_lines(log: &str, keyword: &str) -> Vec<String> {
    log.lines()
        .enumerate()
        .filter(|(_, line)| matches_keyword(&line.to_lowercase(), &keyword.to_lowercase()))
        .take(MAX_EVIDENCE_LINES)
        .map(|(index, line)| {
            let text = truncate_chars(&redact(line.trim()), 240);
            format!("第 {} 行：{text}", index + 1)
        })
        .collect()
}

/// 按字符边界截断，避免中英混排日志被按字节切开而 panic。
fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut output = text.chars().take(max).collect::<String>();
    output.push('…');
    output
}

/// 发送给模型前脱敏：用户目录、邮箱、IPv4、长令牌、端口@主机。
/// 原始日志仍保留在 `00_agent/diagnosis/source.log`，只在本地可查。
pub fn redact(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for (index, line) in text.lines().enumerate() {
        if index > 0 {
            output.push('\n');
        }
        output.push_str(&redact_line(line));
    }
    output
}

fn redact_line(line: &str) -> String {
    let mut result = String::with_capacity(line.len());
    let mut token = String::new();
    for ch in line.chars() {
        if ch.is_whitespace() {
            if !token.is_empty() {
                result.push_str(&redact_token(&token));
                token.clear();
            }
            result.push(ch);
        } else {
            token.push(ch);
        }
    }
    if !token.is_empty() {
        result.push_str(&redact_token(&token));
    }
    result
}

fn redact_token(token: &str) -> String {
    // S2-09：路径、主机名、许可证、环境变量、密钥与长令牌统一脱敏；正常文本不误伤。
    let mut value = token.to_string();
    // 1) 用户目录路径：/home/<user>/…、/Users/<user>/…、C:\Users\<user>\…
    for marker in ["/home/", "/Users/", "\\Users\\", "Users\\"] {
        while let Some(start) = value.find(marker) {
            let rest = start + marker.len();
            let end = value[rest..]
                .find(['/', '\\'])
                .map(|offset| rest + offset)
                .unwrap_or(value.len());
            if end > rest && &value[rest..end] != "<user>" {
                value.replace_range(rest..end, "<user>");
            } else {
                break;
            }
        }
    }
    // 2) 系统级安装/许可证路径：/opt/、/data/、/mnt/ 与 *.lic。
    if ["/opt/", "/data/", "/mnt/", "/srv/", "/var/"]
        .iter()
        .any(|prefix| value.starts_with(prefix))
        || value.to_ascii_lowercase().ends_with(".lic")
    {
        return "<path>".into();
    }
    // 3) URL 内嵌凭证（必须先于邮箱判断，避免把 scheme 当成本地部分）。
    if value.contains("://") && value.contains('@') {
        return "<url>".into();
    }
    // 4) 邮箱：保留域名，隐去本地部分。
    if let Some(at) = value.find('@') {
        let local = value[..at].trim_matches(|c: char| !c.is_alphanumeric() && c != '.' && c != '_' && c != '-');
        if !local.is_empty() && local.len() >= 2 && value[at + 1..].contains('.') {
            value = value.replacen(local, "<email>", 1);
        }
    }
    // 5) IPv4。
    if value.matches('.').count() == 3
        && value
            .split('.')
            .all(|part| part.chars().all(|ch| ch.is_ascii_digit()) && !part.is_empty())
    {
        return "<ip>".into();
    }
    // 6) IPv6：至少两个冒号且全部为十六进制分组。
    if value.matches(':').count() >= 2
        && value
            .split(':')
            .all(|part| part.len() <= 4 && part.chars().all(|ch| ch.is_ascii_hexdigit()))
        && !value.is_empty()
    {
        return "<ip6>".into();
    }
    // 7) 环境变量：KEY=VALUE，键名命中敏感词时整段替换。
    if let Some((name, _)) = value.split_once('=') {
        let key = name.to_ascii_lowercase();
        if ["key", "token", "secret", "password", "passwd", "license", "api", "credential"]
            .iter()
            .any(|marker| key.contains(marker))
        {
            return "<env>".into();
        }
    }
    // 8) API Key / Bearer / JWT。
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("sk-")
        || lower.starts_with("ghp_")
        || lower.starts_with("github_pat_")
        || lower.starts_with("aiza")
        || lower == "bearer"
    {
        return "<key>".into();
    }
    if value.matches('.').count() == 2 && value.len() >= 40 {
        return "<token>".into();
    }
    // 9) 许可证服务器/主机名：host=、server:port、*.local / *.corp 等。
    if let Some((name, _)) = value.split_once(['=', ':']) {
        if ["host", "hostname", "server", "computer", "machine"]
            .iter()
            .any(|marker| name.eq_ignore_ascii_case(marker))
        {
            return "<host>".into();
        }
    }
    if lower.ends_with(".local")
        || lower.ends_with(".lan")
        || lower.ends_with(".corp")
        || lower.ends_with(".internal")
        || lower.contains("-server")
        || lower.contains("-pc")
    {
        return "<host>".into();
    }
    // 10) 端口@主机 或 host:port 形式的本机地址。
    if let Some(index) = value.find("@localhost").or_else(|| value.find("@127.")) {
        value.replace_range(..index, "***");
    }
    // 11) 长令牌：连续 >=24 位的十六进制/Base64 片段。
    let hex_like = value.len() >= 24
        && value.chars().filter(|ch| ch.is_ascii_hexdigit()).count() * 100 / value.len() >= 90;
    if hex_like {
        value = "<token>".into();
    }
    value
}

fn residual_candidates(input: &Input, candidates: &mut Vec<Candidate>) {
    let finite = input.residuals.iter().filter(|(_, value)| value.is_finite()).collect::<Vec<_>>();
    if input.residuals.iter().any(|(_, value)| !value.is_finite()) {
        candidates.push(Candidate {
            category: Category::Divergence.as_str().into(),
            rule: "D12_RESIDUAL_NAN".into(),
            title: "残差出现非有限值".into(),
            confidence: 0.9,
            evidence: vec![format!("残差序列含 NaN/Inf（共 {} 步）", input.residuals.len())],
            suggestions: vec!["从最后一次有限残差步回退，缩小时间步/松弛因子后重算".into(), "检查网格最差单元与初始场量级".into()],
        });
        return;
    }
    let (Some((first_iter, first)), Some((last_iter, last))) = (finite.first(), finite.last()) else { return };
    if finite.len() >= 5 && *last > first * 5.0 && last > first {
        candidates.push(Candidate {
            category: Category::Divergence.as_str().into(),
            rule: "D13_RESIDUAL_RISING".into(),
            title: "残差持续上升".into(),
            confidence: 0.8,
            evidence: vec![format!("残差由 {first:.3e}（第 {first_iter} 步）升至 {last:.3e}（第 {last_iter} 步）")],
            suggestions: vec!["降低松弛因子到 0.3/0.5 并先跑一阶迎风，稳定后再恢复".into(), "核对边界流量与初始场是否自洽".into()],
        });
    } else if finite.len() >= 20 && *last > first * 0.9 && *last < first * 1.1 && *last > 1.0e-4 {
        candidates.push(Candidate {
            category: Category::Divergence.as_str().into(),
            rule: "D14_RESIDUAL_PLATEAU".into(),
            title: "残差进入平台期".into(),
            confidence: 0.55,
            evidence: vec![format!("末段残差基本不变（第 {first_iter} 步 {first:.3e} → 第 {last_iter} 步 {last:.3e}）")],
            suggestions: vec!["先核对监测面/流量是否稳定，再判断是否需要更严格收敛或网格改进".into()],
        });
    }
}

/// 主入口：只读取传入证据，不启动任何进程。
pub fn diagnose(input: &Input) -> Diagnosis {
    let log = input.log.to_lowercase();
    let mut candidates = Vec::new();
    for rule in RULES {
        // S2-08：关键词与日志都按小写匹配，minSICN/minSicn/minsicn 均能命中。
        let matched = rule
            .keywords
            .iter()
            .filter(|keyword| matches_keyword(&log, &keyword.to_lowercase()))
            .collect::<Vec<_>>();
        if matched.is_empty() {
            continue;
        }
        let mut evidence = Vec::new();
        for keyword in &matched {
            evidence.extend(evidence_lines(&input.log, keyword));
        }
        evidence.truncate(MAX_EVIDENCE_LINES);
        let strength = (matched.len() as f64).min(3.0) / 3.0;
        candidates.push(Candidate {
            category: rule.category.as_str().into(),
            rule: rule.id.into(),
            title: rule.title.into(),
            confidence: rule.weight * (0.7 + 0.3 * strength),
            evidence,
            suggestions: rule.suggestions.iter().map(|item| item.to_string()).collect(),
        });
    }
    residual_candidates(input, &mut candidates);
    // 同一类别只保留权重最高的一条，避免 top-3 被同一根因占满。
    candidates.sort_by(|a, b| b.confidence.partial_cmp(&a.confidence).unwrap_or(std::cmp::Ordering::Equal));
    let mut seen = Vec::new();
    candidates.retain(|candidate| {
        if seen.contains(&candidate.category) {
            false
        } else {
            seen.push(candidate.category.clone());
            true
        }
    });
    candidates.truncate(MAX_CANDIDATES);
    if candidates.is_empty() {
        candidates.push(Candidate {
            category: Category::Unknown.as_str().into(),
            rule: "D0_UNKNOWN".into(),
            title: "现有证据不足以定位根因".into(),
            confidence: 0.2,
            evidence: vec!["日志与残差中没有命中已知模式".into()],
            suggestions: vec![
                "保留完整 stdout/stderr 与任务记录，先把算例缩到最小可复现规模".into(),
                "用 qflux_verify 的只读回读确认失败发生在读取、求解还是后处理阶段".into(),
            ],
        });
    }
    // 归一化置信度，避免多条规则叠加后出现 >1。
    let total = candidates.iter().map(|candidate| candidate.confidence).sum::<f64>();
    for candidate in &mut candidates {
        let value = if total > 0.0 { candidate.confidence / total.max(0.9) } else { 0.2 };
        candidate.confidence = (value.clamp(0.05, 0.95) * 100.0).round() / 100.0;
    }
    let id = crate::run_store::unique_id();
    let summary = candidates
        .first()
        .map(|candidate| format!("最可能：{}（{}，置信度 {:.2}）", candidate.title, candidate.category, candidate.confidence))
        .unwrap_or_else(|| "未能形成候选".into());
    Diagnosis {
        schema: SCHEMA,
        id,
        generated_at: crate::store::now_text(),
        stage: stage_key(&input.stage),
        beta: true,
        summary,
        candidates,
        disclaimer: "本结论是诊断助手基于日志/残差/任务状态的模式匹配，不是根因证明；未自动修改工程，重跑需人工确认且最多一次。".into(),
        sources: json!({
            "stage": input.stage,
            "log_lines": input.log.lines().count(),
            "residual_steps": input.residuals.len(),
            "state": input.state,
        }),
    }
}

pub fn render(diagnosis: &Diagnosis) -> String {
    let mut lines = vec![
        format!("失败诊断（beta，{}）：{}", diagnosis.stage, diagnosis.summary),
        format!("- 说明：{}", diagnosis.disclaimer),
    ];
    for (index, candidate) in diagnosis.candidates.iter().enumerate() {
        lines.push(format!(
            "{}. [{}] {}（{}，置信度 {:.2}，规则 {}）",
            index + 1,
            candidate.category,
            Category::label_of(&candidate.category),
            candidate.title,
            candidate.confidence,
            candidate.rule
        ));
        for evidence in &candidate.evidence {
            lines.push(format!("   证据：{evidence}"));
        }
        for suggestion in &candidate.suggestions {
            lines.push(format!("   建议：{suggestion}"));
        }
    }
    lines.push("- 重跑：需由用户在界面确认并写入人工申请后授权一次；模型不能自签 confirm_rerun。".into());
    lines.join("\n")
}

/// 证据签名：同一失败重复出现时复用同一重跑额度。
pub fn signature(input: &Input) -> String {
    let tail = input.log.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
    let residual = input.residuals.iter().rev().take(10).map(|(iter, value)| format!("{iter}:{value:.6e}")).collect::<Vec<_>>().join(",");
    let mut digest = Sha256::new();
    digest.update(input.stage.as_bytes());
    digest.update([0u8]);
    if let Some(state) = input.state.as_ref() {
        let job = state["job_id"].as_str().or_else(|| state["id"].as_str()).unwrap_or("");
        digest.update(job.as_bytes());
        digest.update([0u8]);
    }
    digest.update(tail.as_bytes());
    digest.update([0u8]);
    digest.update(residual.as_bytes());
    format!("{:x}", digest.finalize())[..16].to_string()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RerunState {
    pub signature: String,
    pub diagnosis_id: String,
    /// 失败所属阶段；重跑额度只约束同一阶段，不能因分区失败拦住首次求解。
    #[serde(default)]
    pub stage: String,
    pub reruns: u32,
    /// 同一失败签名连续出现的次数；仅用于提示，不再据此免确认。
    pub streak: u32,
    pub authorized: bool,
    /// 人工确认留痕：由界面写入的重跑申请决定，模型不能自签。
    #[serde(default)]
    pub confirmed_by: Option<String>,
    #[serde(default)]
    pub confirmed_at: Option<String>,
    pub updated_at: String,
}

/// 界面写入的人工重跑申请；只有该文件存在且与诊断匹配时才允许授权一次。
/// S2-07：审批详情必须含理由、证据、预检编号、操作者与时间。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RerunRequest {
    pub diagnosis_id: String,
    pub operator: String,
    pub requested_at: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub evidence: Vec<String>,
    #[serde(default)]
    pub precheck_id: String,
}

/// 额度状态也只放应用配置目录：案例内 `00_agent/diagnosis/rerun.json` 一律不读，
/// 避免模型通过写案例文件清零额度。
fn state_path(root: &Path) -> PathBuf {
    control_dir().join(format!("{}.state.json", case_key(root)))
}

/// 人工申请目录：放在应用配置目录，不在案例内，模型无法通过 write_file 写入。
pub(crate) fn control_dir() -> PathBuf {
    crate::config::Config::path()
        .parent()
        .map(|parent| parent.join("rerun-requests"))
        .unwrap_or_else(|| std::env::temp_dir().join("qflux-agent-rerun-requests"))
}

/// 用案例绝对路径哈希做键，同一案例固定对应一份申请与额度状态，避免多个案例互相覆盖。
fn case_key(root: &Path) -> String {
    let path = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut digest = Sha256::new();
    digest.update(path.to_string_lossy().as_bytes());
    format!("{:x}", digest.finalize())[..32].to_string()
}

fn request_path(root: &Path) -> PathBuf {
    control_dir().join(format!("{}.json", case_key(root)))
}

/// 统一阶段标识：工具名与阶段名归一，重跑额度与诊断落盘使用同一键。
pub fn stage_key(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "qflux_run" | "qflux_validate" | "solve" | "solver" | "validate" | "求解" => "solve".into(),
        "run_mesh" | "mesh" | "网格" => "mesh".into(),
        "run_geometry" | "geometry" | "几何" => "geometry".into(),
        "qflux_verify" | "post" | "postprocess" | "后处理" => "post".into(),
        other => other.into(),
    }
}

pub fn rerun_state(root: &Path) -> RerunState {
    std::fs::read(state_path(root))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// 界面确认重跑：写入申请文件，随后由 [`authorize`] 校验并授权。
pub fn request_rerun(root: &Path, diagnosis_id: &str, operator: Option<String>) -> Result<RerunRequest> {
    let state = rerun_state(root);
    if state.signature.is_empty() {
        bail!("当前没有待处理的失败诊断，无需申请重跑");
    }
    if !diagnosis_id.is_empty() && diagnosis_id != state.diagnosis_id {
        bail!("诊断编号不匹配：当前待处理诊断为 {}，请确认后再申请", state.diagnosis_id);
    }
    let operator = operator
        .or_else(crate::precheck::current_operator)
        .filter(|value| !value.trim().is_empty())
        .context("确认重跑必须记录操作者")?;
    // 从最近诊断与预检报告补齐审批详情；字段来自落盘证据，模型不能伪造。
    let latest = std::fs::read(dir(root).join("latest.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Diagnosis>(&bytes).ok());
    let top = latest.as_ref().and_then(|diagnosis| diagnosis.candidates.first());
    let reason = top
        .map(|candidate| format!("{}：{}", candidate.title, candidate.suggestions.first().cloned().unwrap_or_default()))
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "用户确认重跑".into());
    let mut evidence = top.map(|candidate| candidate.evidence.clone()).unwrap_or_default();
    if evidence.is_empty() {
        // 证据字段必须完整：优先取已脱敏的失败日志片段，避免空证据审批。
        let source = dir(root).join("source.log");
        if let Ok(bytes) = std::fs::read(source) {
            let snippet = redact(&crate::textdecode::decode(&bytes))
                .lines()
                .take(3)
                .collect::<Vec<_>>()
                .join("\n");
            if !snippet.trim().is_empty() {
                evidence.push(snippet);
            }
        }
        if evidence.is_empty() {
            evidence.push("00_agent/diagnosis/source.log".into());
        }
    }
    let precheck_id = std::fs::read(root.join(crate::store::DIR_AGENT).join("precheck/latest.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|report| report["id"].as_str().map(str::to_string))
        .unwrap_or_else(|| "未记录".into());
    let request = RerunRequest {
        diagnosis_id: state.diagnosis_id.clone(),
        operator: operator.trim().into(),
        requested_at: crate::store::now_text(),
        reason,
        evidence,
        precheck_id,
    };
    let path = request_path(root);
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    crate::run_store::write_json(&path, &serde_json::to_value(&request)?)?;
    Ok(request)
}

fn save_state(root: &Path, state: &RerunState) -> Result<()> {
    let directory = dir(root);
    std::fs::create_dir_all(&directory)?;
    crate::run_store::write_json(&state_path(root), &serde_json::to_value(state)?)
}

/// 落盘：诊断正文 + latest.json + 重跑额度状态。
pub fn record(root: &Path, diagnosis: &Diagnosis, input: &Input) -> Result<PathBuf> {
    let directory = dir(root);
    std::fs::create_dir_all(&directory)?;
    let signature = signature(input);
    let mut state = rerun_state(root);
    // 签名变化说明是新的一次失败：重置额度；同一失败重复诊断不清零。
    if state.signature != signature {
        state = RerunState { signature: signature.clone(), diagnosis_id: diagnosis.id.clone(), stage: stage_key(&input.stage), reruns: 0, streak: 1, authorized: false, confirmed_by: None, confirmed_at: None, updated_at: crate::store::now_text() };
    } else {
        state.streak += 1;
        state.diagnosis_id = diagnosis.id.clone();
        state.updated_at = crate::store::now_text();
    }
    save_state(root, &state)?;
    let value = serde_json::to_value(diagnosis)?;
    crate::run_store::write_json(&directory.join(format!("{}.json", diagnosis.id)), &value)?;
    crate::run_store::write_json(&directory.join("latest.json"), &value)?;
    // source.log 保留原始日志（可能含本机路径），只在本地可查，不进入模型。
    if !input.log.trim().is_empty() {
        std::fs::write(directory.join("source.log"), &input.log)?;
    }
    Ok(directory.join(format!("{}.json", diagnosis.id)))
}

/// 授权一次重跑：必须存在界面写入的申请文件，且操作者、诊断编号匹配。
/// 模型调用 `confirm_rerun=true` 不能自签；没有人工申请一律拒绝。
pub fn authorize(root: &Path, diagnosis_id: &str, confirmed: bool) -> Result<()> {
    if !confirmed {
        bail!("重跑需要用户确认；请由用户在界面确认后再授权");
    }
    let request: RerunRequest = std::fs::read(request_path(root))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .context("缺少人工重跑申请：请由用户在界面「预检与证据」卡片确认重跑，模型不能自行授权")?;
    if request.operator.trim().is_empty() {
        bail!("重跑申请缺少操作者，请由用户重新确认");
    }
    let mut state = rerun_state(root);
    if state.signature.is_empty() {
        bail!("当前没有待处理的失败诊断，无需授权重跑");
    }
    if !diagnosis_id.is_empty() && diagnosis_id != state.diagnosis_id {
        bail!("诊断编号不匹配：当前待处理诊断为 {}，请确认后再授权", state.diagnosis_id);
    }
    if request.diagnosis_id != state.diagnosis_id {
        bail!("重跑申请对应的诊断已过期（申请 {}，当前 {}），请由用户重新确认", request.diagnosis_id, state.diagnosis_id);
    }
    if state.reruns >= 1 {
        bail!("本次失败已重跑过一次；请人工复核根因并修改工程后再继续，不要再次自动重跑");
    }
    if request.reason.trim().is_empty() || request.precheck_id.trim().is_empty() {
        bail!("重跑审批详情不完整：必须包含理由与预检编号，请由用户重新确认");
    }
    state.authorized = true;
    state.confirmed_by = Some(request.operator.clone());
    state.confirmed_at = Some(request.requested_at.clone());
    state.updated_at = crate::store::now_text();
    save_state(root, &state)?;
    let record = json!({
        "kind": "rerun_authorized", "at": state.updated_at,
        "operator": state.confirmed_by, "diagnosis_id": state.diagnosis_id,
        "reason": request.reason, "evidence": request.evidence,
        "precheck_id": request.precheck_id, "requested_at": request.requested_at,
    });
    let _ = append_audit(root, &record);
    Ok(())
}

/// S2-07：审计导出为 JSONL；只写重跑申请与授权，字段先脱敏。
pub fn audit_export(root: &Path) -> Result<PathBuf> {
    let directory = root.join(crate::store::DIR_AGENT).join("audit");
    std::fs::create_dir_all(&directory)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f").to_string();
    let path = directory.join(format!("rerun-audit-{stamp}.jsonl"));
    let mut lines = Vec::new();
    if let Ok(bytes) = std::fs::read(request_path(root)) {
        if let Ok(request) = serde_json::from_slice::<RerunRequest>(&bytes) {
            lines.push(json!({
                "kind": "rerun_request", "at": request.requested_at,
                "operator": request.operator, "diagnosis_id": request.diagnosis_id,
                "reason": request.reason, "evidence": request.evidence,
                "precheck_id": request.precheck_id,
            }));
        }
    }
    let state = rerun_state(root);
    if !state.signature.is_empty() {
        lines.push(json!({
            "kind": "rerun_state", "at": state.updated_at, "operator": state.confirmed_by,
            "diagnosis_id": state.diagnosis_id, "reruns": state.reruns,
            "authorized": state.authorized, "stage": state.stage,
        }));
    }
    let text = lines
        .into_iter()
        .map(|value| redact(&value.to_string()))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&path, if text.is_empty() { String::new() } else { format!("{text}\n") })?;
    Ok(path)
}

fn append_audit(root: &Path, record: &Value) -> Result<()> {
    let directory = root.join(crate::store::DIR_AGENT).join("audit");
    std::fs::create_dir_all(&directory)?;
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join("rerun.jsonl"))?;
    writeln!(file, "{}", redact(&record.to_string()))?;
    Ok(())
}

/// 求解阶段闸门：出现运行期失败诊断后，任何重跑都必须先有人工确认。
/// 只约束同一阶段：其它阶段的首次尝试不因历史失败被误拦。
pub fn rerun_gate(root: &Path, stage: &str) -> Result<()> {
    let state = rerun_state(root);
    if state.signature.is_empty() || (!state.stage.is_empty() && state.stage != stage_key(stage)) {
        return Ok(());
    }
    if state.reruns >= 1 {
        bail!(
            "同一失败已按诊断重跑过一次（诊断 {}），已停止自动重跑。请人工复核根因（00_agent/diagnosis/latest.json）并修改工程后再继续。",
            state.diagnosis_id
        );
    }
    if state.authorized {
        return Ok(());
    }
    bail!(
        "存在未处理的失败诊断 {}（同一失败已连续 {} 次）。重跑必须由用户在界面确认并写入人工申请后授权一次；模型不能自签 confirm_rerun。",
        state.diagnosis_id,
        state.streak.max(1)
    )
}

/// 求解开始时消耗授权并计一次重跑额度。
pub fn consume(root: &Path) {
    let mut state = rerun_state(root);
    if state.signature.is_empty() {
        return;
    }
    if state.authorized {
        state.reruns += 1;
        state.authorized = false;
        state.updated_at = crate::store::now_text();
        let _ = save_state(root, &state);
    }
}

/// 成功进入求解后清除失败状态，避免长期阻断后续正常重算。
pub fn clear(root: &Path) {
    let path = state_path(root);
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    let _ = std::fs::remove_file(request_path(root));
}

/// 失败里是否包含运行期证据（进程/许可/残差等）；纯契约拒绝不进入诊断，
/// 避免把“参数不对/预检拦截”误记成求解失败并占用重跑额度。
pub fn looks_runtime(text: &str) -> bool {
    let text = text.to_lowercase();
    // 契约拒绝与用户取消不是求解失败，不生成诊断、不占用重跑额度。
    let contract = [
        "拒绝沿用旧结果", "已取消", "取消等待", "不在允许清单", "策略拒绝",
        "求解前预检未通过", "预检未通过", "会话已结束",
    ];
    if contract.iter().any(|marker| text.contains(marker)) {
        return false;
    }
    [
        "退出码", "exit code", "exit status", "license", "许可证", "mpi", "hydra",
        "out of memory", "内存不足", "bad_alloc", "no space left", "磁盘空间",
        "残差", "residual", "diverg", "nan", "timeout", "超时",
        "negative volume", "floating point", "segmentation", "core dumped",
        "failed to open", "无法打开", "permission denied", "access is denied",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}

/// 从工具失败入口调用：装配证据、诊断、落盘并返回可追加到工具消息的文本。
pub fn from_failure(root: &Path, stage: &str, log: &str) -> Option<(Diagnosis, String)> {
    let residuals = residual_history(root);
    let state = crate::solver_job::latest_status(root);
    let input = Input { stage: stage.into(), log: log.into(), residuals, state };
    let diagnosis = diagnose(&input);
    if let Err(error) = record(root, &diagnosis, &input) {
        return Some((diagnosis.clone(), format!("失败诊断未能落盘：{error:#}")));
    }
    // 只把脱敏后的文本交给模型；原始日志留在 00_agent/diagnosis/source.log。
    let text = redact(&render(&diagnosis));
    Some((diagnosis, text))
}

/// 从案例内最近的残差文件提取末段历史；只读。
fn residual_history(root: &Path) -> Vec<(u64, f64)> {
    let mut files = Vec::new();
    find_residual_files(root, 0, &mut files);
    files.sort();
    let Some(path) = files.pop() else { return Vec::new() };
    let Some(parent) = path.parent() else { return Vec::new() };
    crate::tools::solver::residual_history(parent)
}

fn find_residual_files(dir: &Path, depth: usize, output: &mut Vec<PathBuf>) {
    // 只读扫描，限制深度与数量，避免大案例拖慢失败路径。
    if depth > 6 || output.len() > 16 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            find_residual_files(&path, depth + 1, output);
        } else if path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().to_ascii_lowercase().ends_with("-residual.dat"))
        {
            output.push(path);
        }
    }
}

/// `qflux_diagnose` 工具入口。
pub fn tool(args: &Value, ctx: &mut crate::tools::ToolCtx) -> Result<String> {
    use crate::tools::common::{get_str, paths::case_root};
    let root = case_root(ctx);
    if args["audit_export"].as_bool() == Some(true) {
        let path = audit_export(&root)?;
        return Ok(format!(
            "重跑审计已导出：{}（JSONL；字段含理由、证据、预检编号、操作者与时间，已脱敏）",
            path.strip_prefix(&root).unwrap_or(&path).display()
        ));
    }
    if args["confirm_rerun"].as_bool() == Some(true) {
        let id = get_str(args, "diagnosis_id").unwrap_or_default();
        authorize(&root, &id, true)?;
        return Ok(format!(
            "已授权一次重跑（诊断 {}）。下一次 qflux_run solve 会消耗该授权；仍失败时不得再次自动重跑。",
            if id.is_empty() { "最近诊断" } else { &id }
        ));
    }
    let stage = get_str(args, "stage").unwrap_or_else(|| "unknown".into());
    let log = match get_str(args, "log") {
        Some(path) => crate::textdecode::decode(
            &std::fs::read(root.join(&path)).with_context(|| format!("读取失败日志失败：{path}"))?,
        ),
        None => {
            let source = dir(&root).join("source.log");
            match std::fs::read(&source) {
                Ok(bytes) => crate::textdecode::decode(&bytes),
                Err(_) => ctx.wf.tail(120),
            }
        }
    };
    let residuals = residual_history(&root);
    let state = crate::solver_job::latest_status(&root);
    let input = Input { stage, log, residuals, state };
    let diagnosis = diagnose(&input);
    // 手动诊断只返回结论，不写 rerun 状态：否则换 stage/log 参数即可清零重跑额度。
    // 自动诊断（工具真实失败）才由 from_failure 落盘并计数。
    let relative = format!("{}/diagnosis/{}.json", crate::store::DIR_AGENT, diagnosis.id);
    let value = serde_json::to_value(&diagnosis)?;
    std::fs::create_dir_all(dir(&root))?;
    crate::run_store::write_json(&dir(&root).join(format!("{}.json", diagnosis.id)), &value)?;
    Ok(format!("{}\n- 诊断记录：{relative}（未改变重跑额度）", render(&diagnosis)))
}

#[cfg(test)]
mod tests;
