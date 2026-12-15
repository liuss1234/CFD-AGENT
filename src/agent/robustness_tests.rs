use super::*;

/// ANSI 转义与控制字符必须去掉，避免污染模型上下文与日志
#[test]
fn sanitize_strips_ansi_and_controls() {
    let raw = "\x1b[1m\x1b[93mwarn\x1b[0m ok\u{0007}";
    assert_eq!(sanitize_tool_output(raw), "warn ok");
}

/// 超过 8 KB 的结果必须截断，并保留头尾关键信息
#[test]
fn sanitize_caps_oversized_output() {
    let big = format!("HEAD{}TAIL", "a".repeat(60_000));
    let out = sanitize_tool_output(&big);
    assert!(out.contains("结果已截断"), "应带截断标注");
    assert!(out.starts_with("HEAD"), "应保留头部");
    assert!(out.ends_with("TAIL"), "应保留尾部");
    assert!(out.len() < 9_000, "截断后长度应受控，实际 {}", out.len());
}

/// 历史图片只保留最近一条，其余换成占位说明
#[test]
fn old_images_are_compacted() {
    let mut history = vec![
        Msg::system("sys"),
        Msg::user_with_images("第一张", vec!["data:image/png;base64,AAA".into()]),
        Msg::user_with_images("第二张", vec!["data:image/png;base64,BBB".into()]),
    ];
    compact_old_images(&mut history);
    assert!(history[1].images.is_empty());
    assert!(history[1].content.as_deref().unwrap().contains("已省略"));
    assert_eq!(history[2].images.len(), 1);
}

/// 超过 token 预算时压缩早期消息，并保留最近若干条
#[test]
fn trim_keeps_recent_messages_within_budget() {
    let mut history = vec![Msg::system("sys")];
    for i in 0..20 {
        history.push(Msg::user(format!("需求 {i}")));
        history.push(Msg::assistant("x".repeat(20_000)));
    }
    trim_messages(&mut history);
    assert!(history.len() >= HISTORY_KEEP_MIN + 1);
    let total: usize = history.iter().map(msg_tokens).sum();
    assert!(total <= HISTORY_TOKEN_BUDGET + 8_000, "实际 {total}");
    // 最近一条必须保住，且摘要消息存在
    assert_eq!(history.last().unwrap().role, "assistant");
    assert!(history.iter().any(|m| m
        .content
        .as_deref()
        .is_some_and(|c| c.contains("早前对话已压缩"))));
}

/// 压缩摘要要保留用户诉求与失败信号
#[test]
fn dropped_summary_keeps_intent_and_failures() {
    let call = crate::llm::ToolCall {
        name: "gmsh".into(),
        arguments: "{}".into(),
        ..Default::default()
    };
    let msgs = vec![
        Msg::user("先划分网格再做前处理"),
        Msg::tool(&call, "网格划分失败：未找到 Physical Volume"),
    ];
    let digest = summarize_dropped(&msgs);
    assert!(digest.contains("网格"));
    assert!(digest.contains("失败"));
}

/// MCP 失败首行是固定包装，签名必须落到真实原因上，不能把不同错误合并
#[test]
fn error_signature_separates_mcp_failures() {
    let a = "MCP 调用失败：MCP 工具 run_qfx_python 报告执行失败：连接超时";
    let b = "MCP 调用失败：MCP 工具 run_qfx_python 报告执行失败：未绑定宿主";
    assert_ne!(error_signature(a), error_signature(b));
    assert!(error_signature(a).contains("连接超时"));
}

/// 命令失败签名不能用可能被截断的命令行，必须用退出码 + 最终异常行区分
#[test]
fn error_signature_uses_result_and_final_error() {
    let prefix = "命令：D:\\CFD_Tools\\qflux_py38\\python.exe C:\\Users\\liuss\\Desktop\\QFluxAICases\\some-very-long-case-directory\\script";
    let a = format!("{prefix}_a.py\n结果：退出码 1\n输出行数：10\n--- 输出末尾 ---\nTraceback (most recent call last):\nValueError: mesh not found");
    let b = format!("{prefix}_b.py\n结果：退出码 1\n输出行数：10\n--- 输出末尾 ---\nTraceback (most recent call last):\nRuntimeError: license expired");
    let sa = error_signature(&a);
    let sb = error_signature(&b);
    assert_ne!(sa, sb, "不同异常不应合并为同一签名");
    assert!(!sa.contains("python.exe"), "命令行不应进入签名");
    assert!(sa.contains("ValueError"));
    assert!(sb.contains("RuntimeError"));
}

/// 宿主管理操作（含 ensure/select）保持 2 次硬冻结，其余工具放宽到 3 次
#[test]
fn failure_limit_is_stricter_for_host_admin() {
    assert_eq!(failure_limit("ensure_qflux_host"), 2);
    assert_eq!(failure_limit("mcp__qflux-mcp__select_qflux_host"), 2);
    assert_eq!(failure_limit("run_qfx_python"), 3);
    assert_eq!(failure_limit("run_command"), 3);
}
