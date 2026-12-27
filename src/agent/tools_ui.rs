//! 工具调用展示、计划解析和重复失败识别。
use super::*;

pub(super) fn summarize_call(call: &llm::ToolCall) -> String {
    let args: serde_json::Value = serde_json::from_str(&call.arguments).unwrap_or_default();
    match call.name.as_str() {
        "configure" => {
            let keys: Vec<String> = args
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            format!("更新配置：{}", keys.join(", "))
        }
        "qflux_execute" => match args["action"].as_str() {
            Some("inspect") => "核对当前工程、网格与边界",
            Some("init_project") => "初始化单区层流工程并导入验收网格",
            Some("set_material") => "设置恒定物性并回读",
            Some("convert_boundary") => "转换入口、出口和无滑移壁面",
            Some("save_project") => "保存 QFX 和工况清单",
            Some("import_mesh") => "导入已核对的 CGNS 网格",
            Some("open_project") => "打开并核对当前工程",
            Some("set_boundary") => "设置边界并回读",
            Some("start_solver") => "在当前窗口提交首次求解",
            Some("cancel_solver") => "请求取消已绑定的原生任务（需复查状态）",
            Some("solver_status") => "查询求解状态",
            Some("export_slice") => "从原生窗口导出切片与残差曲线",
            _ => "在绑定的 QFLUX GUI 中执行；无后台回退",
        }.into(),
        "star_status" => args["job_id"].as_str().unwrap_or_default().into(),
        "qflux_job" => format!("{} · {}", args["action"].as_str().unwrap_or(""), args["job_id"].as_str().unwrap_or("最近任务")),
        "qflux_run" => format!(
            "阶段：{}",
            args.get("stage").and_then(|v| v.as_str()).unwrap_or("-")
        ),
        "run_geometry" | "run_mesh" => args
            .get("script")
            .or_else(|| args.get("input"))
            .and_then(|v| v.as_str())
            .unwrap_or("自动识别输入")
            .to_string(),
        "run_command" => format!(
            "{}",
            args.get("program").and_then(|v| v.as_str()).unwrap_or("-")
        ),
        "write_file" | "read_file" | "list_files" | "read_pdf" => args
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("-")
            .to_string(),
        _ => String::new(),
    }
}

/// 本次工具调用的目的：优先取模型写的 purpose，缺失时按工具名给出兜底说明。
pub(super) fn call_purpose(call: &llm::ToolCall) -> String {
    let args: serde_json::Value = serde_json::from_str(&call.arguments).unwrap_or_default();
    if let Some(text) = args
        .get("purpose")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return text.chars().take(120).collect();
    }
    default_purpose(&call.name).to_string()
}

/// 缺少 purpose 时的确定性说明，保证界面上永远能看到“在做什么”。
pub(super) fn default_purpose(name: &str) -> &'static str {
    match name {
        "run_geometry" => "建立/转换几何并检查有效性",
        "run_mesh" => "划分网格并检查网格质量",
        "case_flow" => "识别工程并核对求解流程",
        "star_fan_review" => "复核 AxialFan 同工况对照",
        "star_status" => "核查 STAR 末场",
        "qflux_job" => "管理本地求解任务",
        "qflux_run" => "执行求解计算",
        "qflux_check_exe" => "独立回读结果并验收",
        "qflux_validate" => "校验工程与网格结果",
        "qflux_execute" => "在 QFLUX GUI 中执行操作",
        "read_file" => "读取文件内容",
        "read_pdf" => "读取 PDF 文本内容",
        "search_kb" => "检索本地知识库",
        "read_kb" => "读取知识库文档",
        "write_file" => "写入文件",
        "list_files" => "查看目录内容",
        "run_command" => "运行外部命令",
        "get_state" => "查询当前状态与进度",
        "get_output" => "查看命令输出",
        "stop_process" => "停止当前进程",
        "configure" => "修改运行配置",
        "update_plan" => "更新执行计划",
        _ if name.starts_with("mcp__") => "调用外部 MCP 工具",
        _ => "执行工具",
    }
}

/// 剥离仅用于界面展示的 purpose 字段，避免传给普通工具或外部 MCP 服务器。
pub(super) fn strip_purpose(raw: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(raw) else {
        return raw.to_string();
    };
    let Some(obj) = value.as_object_mut() else {
        return raw.to_string();
    };
    if obj.remove("purpose").is_none() {
        return raw.to_string();
    }
    value.to_string()
}

/// 解析 update_plan 的步骤；非法输入返回可读错误交给模型自行纠正。
pub(super) fn parse_plan(raw: &str) -> Result<Vec<PlanStep>, String> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("计划参数不是合法 JSON：{e}"))?;
    let steps = value
        .get("steps")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "缺少 steps 数组；请给出 1-6 个步骤".to_string())?;
    let mut out = Vec::new();
    for step in steps.iter().take(6) {
        let title = step
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if title.is_empty() {
            continue;
        }
        let status = match step
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("pending")
        {
            "active" => PlanStatus::Active,
            "done" => PlanStatus::Done,
            "failed" => PlanStatus::Failed,
            _ => PlanStatus::Pending,
        };
        out.push(PlanStep {
            title: title.chars().take(60).collect(),
            status,
        });
    }
    if out.is_empty() {
        return Err("计划步骤标题不能为空".into());
    }
    Ok(out)
}

pub(super) fn first_line(s: &str, max: usize) -> String {
    let line = s
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let mut out: String = line.chars().take(max).collect();
    if line.chars().count() > max {
        out.push('…');
    }
    out
}

/// 失败签名：用于「同工具同阶段同错误」的熔断计数。
///
/// 旧实现只取首行 120 字，有两个误判来源：
/// 1) MCP 失败首行是固定包装（`MCP 调用失败：MCP 工具 xxx 报告执行失败：`），
///    真实原因在后续行，导致所有失败折叠成同一签名；
/// 2) 命令失败首行是完整命令行，超过 120 字被截断后，不同脚本共享同一前缀。
/// 这里跳过包装行与命令行本身，改用「结果：」和输出末尾的最终异常行作为特征。
pub(super) fn error_signature(content: &str) -> String {
    // 只匹配「工具名 + 报告执行失败」这种不带任何原因的通用包装行
    let is_mcp_wrapper = |line: &str| {
        line.starts_with("MCP 调用失败：MCP 工具 ") && line.ends_with("报告执行失败：")
    };
    let mut result_line: Option<&str> = None;
    let mut final_error: Option<&str> = None;
    let mut in_tail = false;
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line == "（无输出）" {
            continue;
        }
        if line == "--- 输出末尾 ---" {
            in_tail = true;
            continue;
        }
        if is_mcp_wrapper(line) || line.starts_with("提示：") || line.starts_with("命令：") {
            continue;
        }
        // 退出码对同类失败是稳定特征；命令行本身不是（不同脚本会被截成同一前缀）
        if line.starts_with("结果：") {
            if result_line.is_none() {
                result_line = Some(line);
            }
            continue;
        }
        // 输出末尾保留最后一条疑似报错行；产物核验结论同样属于错误特征
        if (in_tail && looks_like_error_line(line)) || line.starts_with("产物核验失败：") {
            final_error = Some(line);
        }
    }
    let mut parts: Vec<&str> = Vec::new();
    if let Some(line) = result_line {
        parts.push(line);
    }
    if let Some(line) = final_error {
        parts.push(line);
    }
    if parts.is_empty() {
        // 没有结构化特征时退回首行（如「启动/执行失败：…」「GUI 代码未执行：…」），
        // 上限放宽到 400 字，避免真实原因被截断后与别的错误合并。
        return first_line(content, 400);
    }
    parts.join("\n").chars().take(400).collect()
}

/// 粗略判断一行是否包含常见错误关键字，用于从输出末尾提取签名特征。
pub(super) fn looks_like_error_line(line: &str) -> bool {
    const MARKERS: [&str; 8] = [
        "error",
        "错误",
        "失败",
        "exception",
        "traceback",
        "not found",
        "no such",
        "cannot",
    ];
    let lower = line.to_ascii_lowercase();
    MARKERS.iter().any(|marker| lower.contains(marker))
}

/// 宿主管理类工具：失败通常意味着环境、监听或许可证问题，重试无意义，
/// 且反复拉起可能产生多个 QFLUX 进程，因此继续使用 2 次硬冻结并收紧本批。
pub(super) fn is_host_admin_tool(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    [
        "ensure_qflux_host",
        "select_qflux_host",
        "get_qflux_host_info",
        "reset_qfx_python_context",
    ]
    .iter()
    .any(|tool| name == *tool || name.ends_with(&format!("__{tool}")))
}

/// 失败熔断阈值：宿主管理操作 2 次；其余工具给模型一次纠正机会，放宽到 3 次，
/// 避免一次参数笔误就把整轮工具冻结。
pub(super) fn failure_limit(name: &str) -> usize {
    if is_host_admin_tool(name) {
        2
    } else {
        3
    }
}

/// 判断 GUI 脚本是否包含求解启动特征；命中时才触发求解准入门禁。
pub(super) fn gui_launches_solver(code: &str) -> bool {
    let lower = code.to_ascii_lowercase();
    [
        "startsolver",
        "start_solver",
        "run_qcore",
        "qcore",
        "qsolver",
        "icmdrun",
        "run_solver",
        "solve_case",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

/// 人类可读的文件大小
pub(super) fn human_size(n: u64) -> String {
    if n >= 1 << 20 {
        format!("{:.1}MB", n as f64 / (1u64 << 20) as f64)
    } else if n >= 1 << 10 {
        format!("{:.1}KB", n as f64 / (1u64 << 10) as f64)
    } else {
        format!("{n}B")
    }
}

/// 截取文本前 max 个字符
pub(super) fn preview(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max).collect();
    format!("{cut}\n…（已截断）")
}
