//! 每轮耗时账本：只记录分段耗时与计数，用于定位「慢在哪一层」。
//!
//! 写入案例目录 `00_agent/timing.jsonl`，一行一轮，便于追加与外部统计。
//! 脱敏约束：不写 API Key、不写提示词/回答全文、不写案例绝对路径；
//! 工具维度只记录内置工具名与耗时，不记录命令参数。

use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

/// 单个工具的分段统计（耗时毫秒 / 调用次数）
#[derive(Clone, Copy, Default)]
struct ToolStat {
    ms: u64,
    calls: usize,
}

/// 一轮对话的耗时与规模统计
pub struct TurnTimer {
    started: Instant,
    /// 模型调用总等待（含流式输出时间）
    model_wait_ms: u64,
    /// 模型生成阶段（首个增量之后到结束），用于区分排队/网络等待与真实生成
    model_gen_ms: u64,
    /// 工具执行总耗时（含宿主等待）
    tool_ms: u64,
    /// 其中宿主就绪检查（拉起/绑定/查询）耗时
    host_ms: u64,
    /// 产物快照、阶段校验与归档耗时
    artifact_ms: u64,
    /// 工具调用次数（含被门禁/冻结拦截的尝试，按实际尝试计）
    tool_calls: usize,
    /// LLM 往返轮数
    rounds: usize,
    tools: BTreeMap<String, ToolStat>,
    /// 输入分开累计：命中缓存的 token 仍属于输入，但不能重复相加。
    usage: crate::llm::Usage,
    reported_rounds: usize,
    failed_attempts: usize,
    /// 仅统计白名单动作名，值为 [成功次数, 失败次数]，不保存模型传入的字段值。
    gui_actions: BTreeMap<&'static str, [usize; 2]>,
}

impl TurnTimer {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            model_wait_ms: 0,
            model_gen_ms: 0,
            tool_ms: 0,
            host_ms: 0,
            artifact_ms: 0,
            tool_calls: 0,
            rounds: 0,
            tools: BTreeMap::new(),
            usage: Default::default(),
            reported_rounds: 0,
            failed_attempts: 0,
            gui_actions: BTreeMap::new(),
        }
    }

    /// 记录一次 LLM 往返：`wait` 为调用总耗时，`first_token` 为首个流式增量的时刻偏移。
    /// 无增量（例如纯工具调用）时 `model_gen_ms` 不计入。
    pub fn llm(&mut self, wait: Duration, first_token: Option<Duration>) {
        self.model_wait_ms += wait.as_millis() as u64;
        if let Some(offset) = first_token {
            self.model_gen_ms += wait.saturating_sub(offset).as_millis() as u64;
        }
    }

    /// 仅累计这一轮响应的服务端用量；缺失时保留覆盖轮数，不能拿字符数估算。
    pub fn usage(&mut self, u: &crate::llm::Usage) {
        self.usage.input += u.input;
        self.usage.output += u.output;
        self.usage.cached += u.cached;
        if u.input != 0 || u.output != 0 || u.cached != 0 {
            self.reported_rounds += 1;
        }
    }

    /// 已完成当前响应的工具后，在下一次请求之前判断；缺失用量时也暂停，不能当零消耗。
    pub fn budget_stop(&self, limit: u64) -> Option<String> {
        if self.reported_rounds < self.rounds {
            return Some("模型未返回本次用量，已暂停测试，未继续发送请求。".into());
        }
        let used = self.usage.input.saturating_add(self.usage.cached).saturating_add(self.usage.output);
        (used >= limit).then(|| format!("测试用量 {used} Token 已达到单轮软上限 {limit}，未继续发送请求。"))
    }

    /// 只统计已返回结果的调用（含门禁拒绝）；没有执行的取消项不算试错。
    pub fn outcome(&mut self, tool: &str, args: &str, ok: bool) {
        self.failed_attempts += usize::from(!ok);
        if tool != "qflux_execute" {
            return;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(args) else { return };
        let Some(action) = value["action"].as_str() else { return };
        if let Some(&known) = crate::tools::GUI_ACTIONS.iter().find(|&&k| action == k) {
            self.gui_actions.entry(known).or_default()[usize::from(!ok)] += 1;
        }
    }

    /// 记一轮 LLM 往返（无论是否包含工具调用）
    pub fn round(&mut self) {
        self.rounds += 1;
    }

    /// 记录一次工具尝试但未实际执行（门禁拦截、冻结、纯界面工具）。
    /// 与 [`TurnTimer::tool`] 共用调用次数口径，便于统计「尝试 vs 执行」。
    pub fn attempt(&mut self, name: &str) {
        self.tool_calls += 1;
        self.tools.entry(name.to_string()).or_default().calls += 1;
    }

    /// 记录一次工具尝试与实际执行耗时（包含宿主等待）
    pub fn tool(&mut self, name: &str, elapsed: Duration) {
        let ms = elapsed.as_millis() as u64;
        self.tool_ms += ms;
        self.tool_calls += 1;
        let stat = self.tools.entry(name.to_string()).or_default();
        stat.ms += ms;
        stat.calls += 1;
    }

    /// 记录宿主就绪检查耗时（已包含在工具耗时内，此处仅用于拆分）
    pub fn host(&mut self, elapsed: Duration) {
        self.host_ms += elapsed.as_millis() as u64;
    }

    /// 记录产物快照 / 校验 / 归档耗时
    pub fn artifact(&mut self, elapsed: Duration) {
        self.artifact_ms += elapsed.as_millis() as u64;
    }

    pub fn total_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// 界面用的一句话分段摘要
    pub fn summary(&self) -> String {
        let secs = |ms: u64| format!("{}:{:02}", ms / 60_000, (ms / 1000) % 60);
        format!(
            "模型等待 {} / 生成 {} / 工具 {}（宿主 {}）/ 产物校验 {}",
            secs(self.model_wait_ms),
            secs(self.model_gen_ms),
            secs(self.tool_ms),
            secs(self.host_ms),
            secs(self.artifact_ms),
        )
    }

    /// 追加一行账本；超过上限时轮转为 `timing.old.jsonl`，避免无限增长。
    pub fn write(&self, root: &Path, turn_id: u64, ctx_chars: usize) -> std::io::Result<()> {
        let dir = root.join(crate::store::DIR_AGENT);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("timing.jsonl");
        // 512 KB 约合数千轮，足够排查且不会让状态目录失控。
        if std::fs::metadata(&path).map(|m| m.len() > 512 * 1024).unwrap_or(false) {
            let _ = std::fs::rename(&path, dir.join("timing.old.jsonl"));
        }
        let tools = self
            .tools
            .iter()
            .map(|(name, stat)| (name.clone(), json!([stat.ms, stat.calls])))
            .collect::<serde_json::Map<_, _>>();
        let line = json!({
            "ts": crate::store::now_text(),
            "turn_id": turn_id,
            "total_ms": self.total_ms(),
            "model_wait_ms": self.model_wait_ms,
            "model_gen_ms": self.model_gen_ms,
            "tool_ms": self.tool_ms,
            "host_ms": self.host_ms,
            "artifact_ms": self.artifact_ms,
            "ctx_chars": ctx_chars,
            "tool_calls": self.tool_calls,
            "rounds": self.rounds,
            "tools": tools,
            "failed_attempts": self.failed_attempts,
            "gui_actions": self.gui_actions,
            "tokens": {
                "reported_rounds": self.reported_rounds,
                "uncached_input": self.usage.input,
                "cached_input": self.usage.cached,
                "output": self.usage.output,
                "total": self.usage.input + self.usage.cached + self.usage.output,
            },
        });
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        writeln!(file, "{line}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_before_next_request_counts_cache_once_and_pauses_on_missing_usage() {
        let mut t = TurnTimer::new();
        assert!(t.budget_stop(35).is_none());
        t.round();
        t.usage(&crate::llm::Usage { input: 22, cached: 9, output: 4 });
        assert!(t.budget_stop(36).is_none());
        assert!(t.budget_stop(35).unwrap().contains("35 Token"));
        assert!(t.budget_stop(34).is_some());
        t.round();
        t.usage(&Default::default());
        assert!(t.budget_stop(100).unwrap().contains("未返回"));
    }

    #[test]
    fn action_counts_do_not_leak_arguments_or_double_count_cache() {
        let root = std::env::temp_dir().join(crate::run_store::unique_id());
        let mut t = TurnTimer::new();
        t.round();
        t.usage(&crate::llm::Usage { input: 22, cached: 9, output: 4 });
        t.round();
        t.usage(&Default::default());
        t.outcome("qflux_execute", r#"{"action":"inspect","purpose":"PRIVATE"}"#, true);
        t.outcome("qflux_execute", r#"{"action":"inspect"}"#, false);
        t.outcome("qflux_execute", r#"{"action":"PRIVATE"}"#, false);
        t.outcome("run_command", r#"{"action":"inspect"}"#, true);
        t.write(&root, 1, 128).unwrap();
        let raw = std::fs::read_to_string(root.join("00_agent/timing.jsonl")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["tokens"]["total"], 35);
        assert_eq!(v["tokens"]["reported_rounds"], 1);
        assert_eq!(v["failed_attempts"], 2);
        assert_eq!(v["gui_actions"]["inspect"], json!([1, 1]));
        assert!(!raw.contains("PRIVATE"));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 账本应按轮追加，并只包含分段耗时与计数，不泄露案例绝对路径。
    #[test]
    fn timing_ledger_appends_desensitized_lines() {
        let root = std::env::temp_dir().join(format!("qfa-timing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let mut timer = TurnTimer::new();
        timer.round();
        timer.llm(Duration::from_millis(1200), Some(Duration::from_millis(400)));
        timer.tool("run_mesh", Duration::from_millis(300));
        timer.host(Duration::from_millis(100));
        timer.artifact(Duration::from_millis(50));
        timer.write(&root, 1, 2048).unwrap();
        timer.write(&root, 2, 4096).unwrap();

        let text = std::fs::read_to_string(root.join("00_agent/timing.jsonl")).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 2, "每轮应追加一行");
        let first: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(first["turn_id"], 1);
        assert_eq!(first["model_wait_ms"], 1200);
        assert_eq!(first["model_gen_ms"], 800);
        assert_eq!(first["tool_ms"], 300);
        assert_eq!(first["host_ms"], 100);
        assert_eq!(first["artifact_ms"], 50);
        assert_eq!(first["tool_calls"], 1);
        assert_eq!(first["ctx_chars"], 2048);
        assert_eq!(first["tools"]["run_mesh"][1], 1);
        assert!(
            !text.contains(&root.display().to_string()),
            "账本不得写入案例绝对路径"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
