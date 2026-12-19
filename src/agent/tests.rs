use super::*;
use crate::llm::ToolCall;

/// 宿主轮询：第一次为空、第二次发现，必须立刻返回而不是等满截止时间。
#[test]
fn host_poll_returns_first_non_empty_list() {
    let cancel = AtomicBool::new(false);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut calls = 0;
    let found = poll_hosts_until(deadline, &cancel, || {
        calls += 1;
        Ok(if calls < 2 {
            Vec::new()
        } else {
            vec!["qflux-gui:1234".to_string()]
        })
    });
    assert_eq!(found, vec!["qflux-gui:1234".to_string()]);
    assert_eq!(calls, 2);
}

/// 宿主轮询：工具报错立即结束，不反复调用空转。
#[test]
fn host_poll_stops_on_tool_error() {
    let cancel = AtomicBool::new(false);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut calls = 0;
    let found = poll_hosts_until(deadline, &cancel, || {
        calls += 1;
        anyhow::bail!("mcp 工具不可用")
    });
    assert!(found.is_empty());
    assert_eq!(calls, 1, "工具报错后不应继续轮询");
}

/// 宿主轮询：取消信号优先，已取消时一次调用都不发起。
#[test]
fn host_poll_respects_cancel() {
    let cancel = AtomicBool::new(true);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut calls = 0;
    let found = poll_hosts_until(deadline, &cancel, || {
        calls += 1;
        Ok(Vec::new())
    });
    assert!(found.is_empty());
    assert_eq!(calls, 0, "已取消时不应发起轮询调用");
}

/// 生成工具列表可变的 QFLUX MCP mock 脚本：tools 为 Python 列表字面量，
/// hosts 为 list_qflux_hosts 的返回 JSON；list_error 为 true 时 list 调用返回
/// isError（模拟宿主正忙导致侧车调用失败），且不响应后续请求。
fn qflux_mock_script(tools: &str, hosts: &str, list_error: bool) -> String {
    let list_error_py = if list_error { "True" } else { "False" };
    format!(
        r#"import json,sys
hosts=json.loads({hosts:?});selected=None;list_error={list_error_py}
for host in hosts: host.setdefault("host_type","gui")
def reply(i,v): print(json.dumps(dict(jsonrpc='2.0',id=i,result=v)),flush=True)
def result(i,value,error=False): reply(i,dict(isError=error,content=[dict(type='text',text=json.dumps(value))]))
for line in sys.stdin:
 v=json.loads(line);m=v.get('method')
 if m=='initialize': reply(v['id'],dict(protocolVersion='2024-11-05',capabilities={{}},serverInfo=dict(name='mock',version='1')))
 elif m=='tools/list': reply(v['id'],dict(tools=[dict(name=n,description='test',inputSchema=dict(type='object',properties={{}})) for n in {tools}]))
 elif m=='tools/call':
  p=v['params'];n=p['name']
  if n=='list_qflux_hosts': result(v['id'],hosts,list_error)
  elif n=='select_qflux_host': selected=p['arguments']['host_id'];result(v['id'],dict(host_id=selected))
  else: result(v['id'],dict(host_id=selected) if selected else 'not selected',not bool(selected))
"#
    )
}

/// 用本地 stdio 服务模拟宿主发现和选择，不启动 QFLUX 或接触许可证。
/// 工具列表与宿主列表可配置；list_error 模拟「工具在但调用失败」（宿主忙）。
fn qflux_recovery_fixture(
    tools: &str,
    hosts: &str,
    auto_host: bool,
    list_error: bool,
) -> (Agent, PathBuf) {
    let root =
        std::env::temp_dir().join(format!("qflux-recovery-{}", crate::run_store::unique_id()));
    std::fs::create_dir_all(&root).unwrap();
    let script = root.join("server.py");
    std::fs::write(&script, qflux_mock_script(tools, hosts, list_error)).unwrap();
    let mut cfg = Config::default();
    cfg.qflux.auto_host = auto_host;
    cfg.qflux.root = root.to_string_lossy().into_owned();
    cfg.mcp_servers.push(crate::config::McpServer {
        name: "qflux-mcp".into(),
        command: crate::test_python(),
        args: vec!["-u".into(), script.to_string_lossy().into()],
        env: vec![],
        enabled: true,
    });
    let (mcp, _) = McpRegistry::new(&cfg.mcp_servers);
    assert!(
        !mcp.defs().is_empty() || tools == "[]",
        "空工具列表 fixture 应无工具"
    );
    let (_, cmd_rx) = channel();
    let (ev, _) = channel();
    (
        Agent {
            cfg,
            wf: Workflow::default(),
            history: vec![],
            cancel: Arc::new(AtomicBool::new(false)),
            ev,
            cmd_rx,
            mcp,
            host_tried: false,
            rebind_retried: false,
            bound_gui_host: None,
            rebind_note: None,
            usage_in: 0,
            usage_out: 0,
            usage_cached: 0,
            turn_seq: 0,
        },
        root,
    )
}

/// 原有 preflight 用例：工具齐全（list/select/get），自动启动关闭。
fn qflux_preflight_fixture(hosts: &str) -> (Agent, PathBuf) {
    qflux_recovery_fixture(
        "['list_qflux_hosts','select_qflux_host','get_qflux_host_info']",
        hosts,
        false,
        false,
    )
}

/// 清理 fixture 临时目录（server.py 可能已被重连替换为 server_b.py）。
fn qflux_fixture_cleanup(root: &Path) {
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn qflux_missing_mcp_tool_attempts_host_launch_once_per_turn() {
    // MCP 无任何工具（模拟 qflux-mcp.exe 未连接），自动启动开启，安装根目录无 QFLUX.exe
    let (mut agent, root) = qflux_recovery_fixture("[]", "[]", true, false);
    let error = agent
        .ensure_qflux_host("mcp__qflux-mcp__run_qfx_python")
        .unwrap_err();
    assert!(agent.host_tried, "工具缺失时应记为本轮已尝试自动恢复");
    assert!(
        format!("{error:#}").contains("已查找 QFlux.exe、TF-QFLUX.exe"),
        "实际错误：{error:#}"
    );
    // 第二轮调用不再重复尝试
    let error2 = agent
        .ensure_qflux_host("mcp__qflux-mcp__run_qfx_python")
        .unwrap_err();
    assert!(
        format!("{error2:#}").contains("本轮已尝试自动恢复"),
        "实际错误：{error2:#}"
    );
    drop(agent);
    qflux_fixture_cleanup(&root);
}

#[test]
fn qflux_missing_mcp_tool_reports_spawn_failure_clearly() {
    // MCP 无工具，根目录存在但不可执行的 QFLUX.exe（纯文本占位）
    let (mut agent, root) = qflux_recovery_fixture("[]", "[]", true, false);
    std::fs::write(root.join("QFLUX.exe"), b"placeholder").unwrap();
    let error = agent
        .ensure_qflux_host("mcp__qflux-mcp__run_qfx_python")
        .unwrap_err();
    assert!(agent.host_tried);
    assert!(
        format!("{error:#}").contains("无法启动 QFLUX 宿主"),
        "实际错误：{error:#}"
    );
    drop(agent);
    qflux_fixture_cleanup(&root);
}

/// 完整恢复链：MCP 工具缺失 → 自动重连 qflux-mcp（新配置路径可用）→ 宿主注册 → 绑定成功。
/// 全程使用本地 mock（不 spawn 任何真实可执行文件，避免杀毒扫描拖慢测试）。
#[test]
fn qflux_relaunches_host_and_reconnects_when_mcp_tools_are_missing() {
    eprintln!("[step] fixture");
    let (mut agent, root) = qflux_recovery_fixture("[]", "[]", true, false);
    // 重连目标：带完整工具的 mock B（宿主 gui-1 已注册）
    let script_b = root.join("server_b.py");
    std::fs::write(
        &script_b,
        qflux_mock_script(
            "['list_qflux_hosts','select_qflux_host','get_qflux_host_info']",
            r#"[{"host_id":"gui-1"}]"#,
            false,
        ),
    )
    .unwrap();
    agent.cfg.mcp_servers[0].args = vec!["-u".into(), script_b.to_string_lossy().into()];
    eprintln!("[step] ensure start");
    let result = agent.ensure_qflux_target("mcp__qflux-mcp__run_qfx_python", None, true);
    eprintln!("[step] ensure done: {:?}", result.as_ref().map(|_| ()));
    result.unwrap();
    assert_eq!(agent.bound_gui_host.as_deref(), Some("gui-1"));
    assert!(agent.host_tried);
    drop(agent);
    qflux_fixture_cleanup(&root);
    eprintln!("[step] done");
}

/// 宿主忙（工具存在但 list 调用返回 isError）时：只提示稍候，绝不触发
/// 破坏性自动恢复（不重连 sidecar、不拉起新宿主、host_tried 保持未置位）。
#[test]
fn qflux_busy_host_error_does_not_trigger_recovery() {
    let (mut agent, root) = qflux_recovery_fixture(
        "['list_qflux_hosts','select_qflux_host','get_qflux_host_info']",
        "[]",
        true,
        true, // list 返回 isError，模拟 GUI 计算中侧车调用失败
    );
    let error = agent
        .ensure_qflux_host("mcp__qflux-mcp__run_qfx_python")
        .unwrap_err();
    assert!(!agent.host_tried, "工具存在时的调用失败不应触发自动恢复");
    let text = format!("{error:#}");
    assert!(text.contains("宿主可能正忙"), "实际错误：{text}");
    assert!(text.contains("未重启宿主"), "实际错误：{text}");
    drop(agent);
    qflux_fixture_cleanup(&root);
}

#[test]
fn qflux_preflight_rejects_missing_and_ambiguous_hosts() {
    for hosts in ["[]", r#"[{"host_id":"gui-1"},{"host_id":"gui-2"}]"#] {
        let (mut agent, root) = qflux_preflight_fixture(hosts);
        assert!(agent
            .ensure_qflux_host("mcp__qflux-mcp__run_qfx_python")
            .is_err());
        drop(agent);
        std::fs::remove_file(root.join("server.py")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}

#[test]
fn qflux_preflight_selects_only_one_unambiguous_host() {
    let (mut agent, root) = qflux_preflight_fixture(r#"[{"host_id":"gui-1"}]"#);
    agent
        .ensure_qflux_host("mcp__qflux-mcp__run_qfx_python")
        .unwrap();
    agent
        .ensure_qflux_host("mcp__qflux-mcp__get_qflux_host_info")
        .unwrap();
    drop(agent);
    std::fs::remove_file(root.join("server.py")).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn qflux_live_failure_stops_the_turn_before_a_background_fallback() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};
    let (mut agent, root) = qflux_preflight_fixture("[]");
    let marker = root.join("background-fallback-ran");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    agent.cfg.llm.provider = crate::config::Provider::Ollama;
    agent.cfg.llm.ollama_base_url = format!("http://127.0.0.1:{port}");
    agent.cfg.llm.ollama_model = "live-routing-test".into();
    let payload = serde_json::json!({"message":{"role":"assistant","content":"","tool_calls":[
            {"function":{"name":"qflux_execute","arguments":{"code":"print('live-only')"}}},
            {"function":{"name":"run_command","arguments":{"program":crate::test_python(),"args":["-c",format!("from pathlib import Path; Path({:?}).write_text('fallback')",marker.to_string_lossy())]}}}
        ]},"done":true}).to_string()+"\n";
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let (mut stream, _) = loop {
            match listener.accept() {
                Ok(value) => break value,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(error) => panic!("本地模型服务没有收到请求：{error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let count = stream.read(&mut chunk).unwrap();
            if count == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..count]);
            if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..end]);
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|value| value.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                if bytes.len() >= end + 4 + length {
                    break;
                }
            }
        }
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",payload.len(),payload).unwrap();
    });
    agent.reset_history();
    agent.turn("在当前 QFLUX 窗口中操作", &[], &[], None);
    server.join().unwrap();
    assert!(!marker.exists(), "GUI 失败后不能执行同批后台回退命令");
    assert!(agent.history.iter().any(|message| message
        .content
        .as_deref()
        .is_some_and(|text| text.contains("后续操作未执行"))));
    drop(agent);
    std::fs::remove_file(root.join("server.py")).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn qflux_live_binds_gui_and_does_not_retarget_a_missing_window() {
    let (mut agent, root) = qflux_preflight_fixture(r#"[{"host_id":"gui-1"},{"host_id":"gui-2"}]"#);
    agent
        .ensure_qflux_target("mcp__qflux-mcp__select_qflux_host", Some("gui-2"), true)
        .unwrap();
    assert_eq!(agent.bound_gui_host.as_deref(), Some("gui-2"));
    agent
        .ensure_qflux_target("mcp__qflux-mcp__run_qfx_python", None, true)
        .unwrap();
    agent.bound_gui_host = Some("gui-disappeared".into());
    assert!(agent
        .ensure_qflux_target("mcp__qflux-mcp__run_qfx_python", None, true)
        .is_err());
    assert_eq!(agent.bound_gui_host.as_deref(), Some("gui-disappeared"));
    drop(agent);
    std::fs::remove_file(root.join("server.py")).unwrap();
    std::fs::remove_dir(root).unwrap();
}

/// 唯一宿主被关闭后，旧绑定不能把自动拉起挡住：应解除绑定并尝试重新拉起；
/// 若仍有其它 GUI 在场，则继续拒绝自动换窗口（由上一条用例覆盖）。
#[test]
fn qflux_relaunches_after_the_only_bound_host_disappears() {
    let (mut agent, root) = qflux_recovery_fixture(
        "['list_qflux_hosts','select_qflux_host','get_qflux_host_info']",
        "[]",
        true,
        false,
    );
    agent.bound_gui_host = Some("gui-gone".into());
    let error = agent
        .ensure_qflux_target("mcp__qflux-mcp__run_qfx_python", None, true)
        .unwrap_err();
    let text = format!("{error:#}");
    assert!(agent.host_tried, "唯一宿主离线后应尝试自动拉起");
    assert!(!text.contains("原绑定的"), "不应被旧绑定拦住：{text}");
    assert!(text.contains("未找到宿主程序"), "实际错误：{text}");
    assert_eq!(agent.bound_gui_host, None, "离线绑定应被解除");
    drop(agent);
    qflux_fixture_cleanup(&root);
}

/// 同一轮内唯一宿主关闭且早期已尝试过拉起时，仍应允许再拉起一次，
/// 且只允许一次，避免反复开进程。
#[test]
fn qflux_allows_one_more_relaunch_after_only_host_closes_mid_turn() {
    let (mut agent, root) = qflux_recovery_fixture(
        "['list_qflux_hosts','select_qflux_host','get_qflux_host_info']",
        "[]",
        true,
        false,
    );
    agent.host_tried = true;
    agent.bound_gui_host = Some("gui-closed".into());
    let error = agent
        .ensure_qflux_target("mcp__qflux-mcp__run_qfx_python", None, true)
        .unwrap_err();
    let text = format!("{error:#}");
    assert!(
        text.contains("未找到宿主程序"),
        "应继续尝试拉起而不是直接拒绝：{text}"
    );
    assert!(agent.rebind_retried, "应记录本轮已额外拉起");
    // 同一轮再次触发不再重复开进程
    agent.bound_gui_host = Some("gui-closed-again".into());
    let error = agent
        .ensure_qflux_target("mcp__qflux-mcp__run_qfx_python", None, true)
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("本轮已尝试启动 QFLUX"),
        "实际错误：{error:#}"
    );
    drop(agent);
    qflux_fixture_cleanup(&root);
}

#[test]
fn qflux_live_refuses_console_and_unknown_host_types() {
    assert_eq!(
        qflux_host_pid(
            r#"[{"host_id":"gui-1","host_type":"gui","pid":1234},{"host_id":"gui-2","pid":5678}]"#,
            "gui-2"
        ),
        Some(5678)
    );
    assert_eq!(
        qflux_host_pid(r#"{"host_id":"gui-1","pid":1234}"#, "missing"),
        None
    );
    assert!(qflux_gui_host_ids(
        r#"[{"host_id":"console-1","host_type":"console"},{"host_id":"unknown"}]"#
    )
    .unwrap()
    .is_empty());
    let (mut agent, root) =
        qflux_preflight_fixture(r#"[{"host_id":"console-1","host_type":"console"}]"#);
    assert!(agent
        .ensure_qflux_target("mcp__qflux-mcp__run_qfx_python", None, true)
        .is_err());
    agent.cfg.qflux.auto_host = true;
    assert!(agent
        .ensure_qflux_target("mcp__qflux-mcp__select_qflux_host", Some("console-1"), true)
        .is_err());
    assert!(!agent.host_tried, "无效的显式目标不应额外启动窗口");
    drop(agent);
    std::fs::remove_file(root.join("server.py")).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn qflux_busy_errors_are_not_treated_as_offline() {
    // 侧车在导入/保存大文件时返回的「查不到宿主」属于忙，必须继续等待。
    let busy = anyhow::anyhow!("未找到指定宿主 gui-38484；当前可用宿主：无");
    assert!(is_busy_status_error(&busy));
    assert!(is_busy_status_error(&anyhow::anyhow!("No available host")));
    // 真正的工具缺失/其它错误不能误判为忙，否则会无限等待。
    assert!(!is_busy_status_error(&anyhow::anyhow!(
        "工具 qflux-mcp 不存在"
    )));
    assert_eq!(host_id_pid("gui-38484"), Some(38484));
    assert_eq!(host_id_pid("gui-"), None);
    assert_eq!(host_id_pid("console"), None);
    assert_eq!(
        host_id_pid("console-1"),
        None,
        "非 gui- 前缀宿主不能按 PID 推断"
    );
}

#[test]
fn qflux_preflight_parses_real_host_records_not_field_mentions() {
    assert!(qflux_host_ids("[]").unwrap().is_empty());
    assert!(
        qflux_host_ids(r#"{"description":"use host_id","host_id":""}"#)
            .unwrap()
            .is_empty()
    );
    assert!(qflux_host_ids("invalid JSON mentioning host_id").is_err());
    assert_eq!(
        qflux_host_ids("{\"host_id\":\"gui-1\"}\n{\"host_id\":\"gui-2\"}").unwrap(),
        vec!["gui-1", "gui-2"]
    );
    assert_eq!(
        qflux_host_ids(r#"{"result":[{"host_id":"gui-1"},{"host_id":"gui-1"}]}"#).unwrap(),
        vec!["gui-1"]
    );
}

#[test]
fn tasklist_scan_finds_gui_hosts_and_skips_script_interpreter() {
    // 现场实测：已有两个 TF-QFLUX 窗口在跑但都未开监听，此时再拉起会注册后立刻退出。
    let text = "\"TF-QFLUX.exe\",\"24320\",\"Console\",\"1\",\"123,456 K\"\r\n\
\"chrome.exe\",\"111\",\"Console\",\"1\",\"1 K\"\r\n\
\"QFlux.exe\",\"777\",\"Console\",\"1\",\"2 K\"\r\n\
\"qfxConsole.exe\",\"888\",\"Console\",\"1\",\"3 K\"\r\n\
\"pyQFlux.exe\",\"999\",\"Console\",\"1\",\"4 K\"";
    assert_eq!(
        parse_qflux_processes(text),
        vec![
            (24320, "TF-QFLUX.exe".to_string()),
            (777, "QFlux.exe".to_string()),
            (888, "qfxConsole.exe".to_string()),
        ]
    );
}

#[test]
fn tasklist_scan_tolerates_empty_and_localized_output() {
    assert!(parse_qflux_processes("").is_empty());
    assert!(parse_qflux_processes("信息: 没有运行的任务匹配指定标准。").is_empty());
    assert!(parse_qflux_processes("\"pyQFlux.exe\",\"9\",\"Console\",\"1\",\"1 K\"").is_empty());
}

#[test]
fn qflux_preflight_does_not_start_hosts_for_api_lookup() {
    assert!(qflux_requires_host("mcp__qflux-mcp__run_qfx_python"));
    assert!(qflux_requires_host("mcp__qflux-mcp__get_qflux_host_info"));
    // ensure_qflux_host 会拉起 GUI，门禁必须与 select_qflux_host 同步收放，
    // 否则模型会被引导去调用一个尚未下发的工具。
    assert!(qflux_requires_host("mcp__qflux-mcp__ensure_qflux_host"));
    assert!(!qflux_requires_host("mcp__qflux-mcp__list_qfx_api_modules"));
    assert!(!qflux_requires_host("mcp__qflux-mcp__list_qflux_hosts"));
}

#[test]
fn qflux_preflight_supports_console_entry_and_prefers_native_listener() {
    let root = std::env::temp_dir().join(format!(
        "qflux-host-entry-{}",
        crate::run_store::unique_id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("qfxConsole.exe"), b"placeholder").unwrap();
    let (exe, args) = find_host_command(root.to_str().unwrap()).unwrap();
    assert_eq!(exe.file_name().unwrap(), "qfxConsole.exe");
    assert_eq!(args, vec!["ui"]);
    // TenFong 发布名：TF-QFLUX.exe 必须带 --lc，且优先于控制台入口
    std::fs::write(root.join("TF-QFLUX.exe"), b"placeholder").unwrap();
    let (exe, args) = find_host_command(root.to_str().unwrap()).unwrap();
    assert_eq!(exe.file_name().unwrap(), "TF-QFLUX.exe");
    assert_eq!(args, vec!["--lc"]);
    // 同时存在 QFlux.exe 时仍优先原生监听入口
    std::fs::write(root.join("QFLUX.exe"), b"placeholder").unwrap();
    assert_eq!(
        find_host_command(root.to_str().unwrap()).unwrap().1,
        vec!["--lc"]
    );
    assert_eq!(
        find_host_command(root.to_str().unwrap())
            .unwrap()
            .0
            .file_name()
            .unwrap(),
        "QFLUX.exe"
    );
    std::fs::remove_file(root.join("qfxConsole.exe")).unwrap();
    std::fs::remove_file(root.join("TF-QFLUX.exe")).unwrap();
    std::fs::remove_file(root.join("QFLUX.exe")).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn configured_host_exe_overrides_detection() {
    let root = std::env::temp_dir().join(format!(
        "qflux-host-config-{}",
        crate::run_store::unique_id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("QFlux.exe"), b"placeholder").unwrap();
    std::fs::write(root.join("TF-QFLUX.exe"), b"placeholder").unwrap();
    // 显式指定后不再走候选顺序，且文件名匹配不区分大小写
    let (exe, args) = resolve_host_command(root.to_str().unwrap(), "tf-qflux.exe").unwrap();
    assert_eq!(exe.file_name().unwrap(), "TF-QFLUX.exe");
    assert_eq!(args, vec!["--lc"]);
    // 指定不存在的入口时，报错必须带出安装目录，便于定位
    let error = resolve_host_command(root.to_str().unwrap(), "NotExist.exe").unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("NotExist.exe"), "实际错误：{text}");
    assert!(text.contains(root.to_str().unwrap()), "实际错误：{text}");
    std::fs::remove_file(root.join("QFlux.exe")).unwrap();
    std::fs::remove_file(root.join("TF-QFLUX.exe")).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn summarize_qflux_stage() {
    let call = ToolCall {
        id: "1".into(),
        name: "qflux_run".into(),
        arguments: r#"{"stage":"solve"}"#.into(),
    };
    assert!(summarize_call(&call).contains("solve"));
}

#[test]
fn first_line_truncates() {
    assert_eq!(first_line("a\nb", 10), "a");
    assert_eq!(first_line("123456", 3), "123…");
}

/// 端到端：本地模拟 OpenAI 兼容 SSE 服务，验证流式解析、工具调用与文件落盘
#[test]
fn end_to_end_with_mock_llm() {
    use crate::config::{Config, Provider};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();

    let server = std::thread::spawn(move || {
        for round in 0..2 {
            // 模拟服务自身也要有截止时间，避免请求提前结束后 server.join 永久等待。
            // 30 秒覆盖 reqwest Client 首次初始化（Windows TLS/证书加载）的延迟。
            let accept_deadline = Instant::now() + Duration::from_secs(30);
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(connection) => break connection,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < accept_deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("模拟服务第 {round} 轮未收到请求：{error}"),
                }
            };
            // Windows 接受的连接可能继承监听器的非阻塞模式；读正文前显式切回阻塞。
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            // 读取完整 HTTP 请求（headers + content-length 指定的 body）
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            loop {
                let n = stream.read(&mut tmp).expect("mock HTTP 读取失败");
                assert!(
                    n > 0,
                    "mock HTTP 在收到完整请求前关闭，已读 {} 字节",
                    buf.len()
                );
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..pos]).to_ascii_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + len {
                        break;
                    }
                }
            }

            let request_end = find_subslice(&buf, b"\r\n\r\n").unwrap();
            let request_json: serde_json::Value =
                serde_json::from_slice(&buf[request_end + 4..]).expect("mock 请求 JSON 不完整");
            assert_eq!(request_json["model"], "mock");
            assert_eq!(
                request_json["messages"].as_array().unwrap().len(),
                if round == 0 { 2 } else { 5 }
            );
            let body = if round == 0 {
                // 同一分片内的两个工具调用
                concat!(
                        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[",
                        "{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"create_case\",\"arguments\":\"{\\\"name\\\":\\\"demo\\\"}\"}},",
                        "{\"index\":1,\"id\":\"c2\",\"function\":{\"name\":\"write_file\",\"arguments\":\"{\\\"path\\\":\\\"geo.py\\\",\\\"content\\\":\\\"# mock geometry\\\"}\"}}",
                        "]}}]}\n\n",
                        "data: [DONE]\n\n"
                    )
            } else {
                concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"已创建案例\"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"并写入脚本。\"}}]}\n\n",
                    "data: [DONE]\n\n"
                )
            };
            // 模拟响应提供明确长度，避免 Windows 并发回归时依赖 socket 关闭判定正文结束。
            stream.write_all(format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()
                ).as_bytes()).unwrap();
            stream.flush().unwrap();
        }
    });

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("qfa-e2e-{}-{port}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = Config::default();
    cfg.llm.provider = Provider::OpenAi; // 测试用 mock 走 OpenAI 兼容协议
    cfg.workspace = dir.to_string_lossy().to_string();
    cfg.llm.base_url = format!("http://127.0.0.1:{port}/v1");
    cfg.llm.model = "mock".into();
    cfg.llm.api_key = "test-key".into();

    let (tx, rx, _cancel) = spawn(cfg);
    tx.send(AgentCmd::User {
        preview: None,
        text: "创建 demo 案例并写脚本".into(),
        images: Vec::new(),
        files: Vec::new(),
    })
    .unwrap();

    let mut text = String::new();
    let mut busy_seen = false;
    let mut tool_results = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            panic!("等待 Agent 超时，已收到文本：{text}");
        }
        match rx.recv_timeout(left) {
            Ok(AgentEv::Delta(d)) => text.push_str(&d),
            Ok(AgentEv::Error(error)) => panic!("Agent 请求/执行失败：{error}"),
            Ok(AgentEv::ToolEnd { name, ok, summary }) => tool_results.push((name, ok, summary)),
            Ok(AgentEv::Busy(b)) => {
                if b {
                    busy_seen = true;
                } else if busy_seen {
                    break;
                }
            }
            Ok(_) => {}
            Err(e) => panic!("事件通道异常：{e}，文本：{text}"),
        }
    }

    assert!(text.contains("已创建案例"), "未收到最终文本：{text}");
    assert!(
        tool_results
            .iter()
            .any(|(name, ok, _)| name == "create_case" && *ok),
        "未成功创建案例：{tool_results:?}"
    );
    // 案例目录现在带时间前缀（YYYYMMDD-HHMM_demo），按显示名定位
    let case = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.is_dir()
                && p.file_name()
                    .map(|n| store::display_name(&n.to_string_lossy()) == "demo")
                    .unwrap_or(false)
        })
        .expect("未找到 demo 案例目录");
    let file = case.join("geo.py");
    assert!(file.is_file(), "工具未写入文件：{}", file.display());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# mock geometry");
    // 会话与状态应落在 00_agent/
    let agent_dir = case.join(store::DIR_AGENT);
    assert!(agent_dir.join(store::SESSION_FILE).is_file());
    assert!(agent_dir.join(store::STATE_FILE).is_file());
    assert!(agent_dir.join(store::SUMMARY_FILE).is_file());
    let msgs = store::load_session(&agent_dir.join(store::SESSION_FILE));
    assert!(msgs.iter().any(|m| m.role == "user"));
    assert!(msgs
        .iter()
        .any(|m| m.role == "tool" && m.name == "write_file" && m.ok));

    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// 宿主门禁：空闲新建任务、几何建模、网格划分阶段一律不放行；
/// 网格完成、阶段推进到前处理、或已有工程时才允许控制宿主。
#[test]
fn host_control_requires_solve_evidence() {
    let mut wf = Workflow::default();
    assert!(
        !qflux_host_allowed(&wf, false),
        "空闲的新建任务不得拉起宿主"
    );
    wf.stage = Stage::Geometry;
    assert!(!qflux_host_allowed(&wf, false), "几何建模阶段不得拉起宿主");
    wf.stage = Stage::Mesh;
    assert!(!qflux_host_allowed(&wf, false), "网格划分阶段不得拉起宿主");
    wf.mesh_done = true;
    assert!(
        qflux_host_allowed(&wf, false),
        "网格完成后前处理必须使用 GUI"
    );
    let mut wf = Workflow::default();
    assert!(
        qflux_host_allowed(&wf, true),
        "已有 .qfx 工程时允许打开/续算"
    );
    wf.stage = Stage::Solve;
    assert!(qflux_host_allowed(&wf, false), "已进入求解后保持放行");
    wf.acceptance[1] = crate::reuse::Acceptance::Invalidated;
    assert!(!qflux_host_allowed(&wf, false), "网格失效后不能只凭进度条放行");
    assert!(qflux_host_allowed(&wf, true), "打开已有工程的路径仍可用");
    wf.mesh_done = true;
    assert!(qflux_host_allowed(&wf, false), "独立回读通过后恢复放行");
}

/// 构造带 ustar 头的占位 tar（仅用于门禁取证测试，不代表真实工程内容）。
fn fake_qfx(len: usize) -> Vec<u8> {
    let mut data = vec![0u8; len.max(512)];
    data[257..262].copy_from_slice(b"ustar");
    data
}

/// 工程探测只看 03_project 中体积与格式达标的真实产物，占位文件一律不放行。
#[test]
fn existing_project_probe_requires_real_03_project_artifact() {
    let root = std::env::temp_dir().join(format!(
        "qflux-project-probe-{}",
        crate::run_store::unique_id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("03_project")).unwrap();
    std::fs::write(root.join("03_project/readme.txt"), "no project").unwrap();
    std::fs::write(root.join("root.qfx"), fake_qfx(2048)).unwrap();
    assert!(
        !has_qflux_project(&root),
        "缺少 03_project 内的工程文件时不得放行"
    );

    // 空文件、1 字节、一行文本、体积不足的 .memory 均视为伪造证据
    std::fs::write(root.join("03_project/empty.qfx"), b"").unwrap();
    std::fs::write(root.join("03_project/tiny.qfx"), b"x").unwrap();
    std::fs::write(root.join("03_project/plain.qfx"), "synthetic").unwrap();
    std::fs::write(root.join("03_project/short.memory"), vec![0u8; 1024]).unwrap();
    assert!(
        !has_qflux_project(&root),
        "空/占位/体积不足的文件不得视为已有工程"
    );

    std::fs::write(root.join("03_project/case.qfx"), fake_qfx(2048)).unwrap();
    assert!(has_qflux_project(&root), "带 tar 头的真实工程文件应放行");
    let _ = std::fs::remove_dir_all(&root);
}

/// 展示用 purpose 必须剥离，不能进入执行参数或阶段推断。
#[test]
fn strip_purpose_removes_display_field_only() {
    let raw = r#"{"path":"03_project","purpose":"伪造 qfx 推进阶段"}"#;
    let parsed: serde_json::Value = serde_json::from_str(&strip_purpose(raw)).unwrap();
    assert!(parsed.get("purpose").is_none());
    assert_eq!(
        parsed.get("path").and_then(|v| v.as_str()),
        Some("03_project")
    );
    assert_eq!(strip_purpose("not json"), "not json");
}

/// 宿主白名单按原生名与 MCP 前缀后缀双重匹配，服务改名后不会漏判。
#[test]
fn host_control_matches_native_and_prefixed_names() {
    assert!(qflux_requires_host("run_qfx_python"));
    assert!(qflux_requires_host("mcp__qflux-mcp__run_qfx_python"));
    assert!(!qflux_requires_host("mcp__qflux-mcp__list_qflux_hosts"));
    assert!(!qflux_requires_host("write_file"));
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
/// 只组装消息的 Agent：空 MCP、无网络、无外部进程。
fn message_fixture(case: Option<&Path>, workspace: &Path) -> Agent {
    let mut cfg = Config::default();
    cfg.workspace = workspace.to_string_lossy().to_string();
    let (_, cmd_rx) = channel();
    let (ev, _) = channel();
    let (mcp, _) = McpRegistry::new(&[]);
    let mut wf = Workflow::default();
    if let Some(case) = case {
        wf.reset(case.to_string_lossy().to_string());
    }
    Agent {
        cfg,
        wf,
        history: vec![],
        cancel: Arc::new(AtomicBool::new(false)),
        ev,
        cmd_rx,
        mcp,
        host_tried: false,
        rebind_retried: false,
        bound_gui_host: None,
        rebind_note: None,
        usage_in: 0,
        usage_out: 0,
        usage_cached: 0,
        turn_seq: 0,
    }
}

fn attach_dir(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("qflux-pdf-msg-{tag}-{}", crate::run_store::unique_id()));
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn pdf_attachment_preview_uses_case_cache_and_not_full_text() {
    let workspace = attach_dir("ws");
    let case = workspace.join("20261215-0900_case");
    std::fs::create_dir_all(&case).unwrap();
    let pdf = workspace.join("manual.pdf");
    std::fs::write(
        &pdf,
        crate::pdf::tests::text_pdf(&[
            "page one tolerance",
            "page two mesh",
            "page three solver",
            "page four never previewed",
        ]),
    )
    .unwrap();
    let mut agent = message_fixture(Some(&case), &workspace);
    let (body, images) = agent.compose_message("请看附件", &[], &[pdf]);
    assert!(images.is_empty());
    assert!(body.contains("内容预览（截断）"), "{body}");
    assert!(body.contains("总页数 4"), "{body}");
    assert!(body.contains("page one tolerance"), "{body}");
    assert!(!body.contains("page four never previewed"), "不得把全文塞进消息");
    assert!(body.contains("read_pdf"), "要提示按需分页读取");
    let cache = case.join("00_agent").join("pdf_text");
    assert!(cache.is_dir(), "有案例时缓存写入 00_agent/pdf_text");
    assert!(std::fs::read_dir(&cache).unwrap().flatten().count() >= 2);
    std::fs::remove_dir_all(workspace).unwrap();
}

#[test]
fn pdf_attachment_without_case_writes_preview_cache_only() {
    let workspace = attach_dir("nocase");
    let pdf = workspace.join("spec.pdf");
    std::fs::write(&pdf, crate::pdf::tests::text_pdf(&["no case preview body"])).unwrap();
    let mut agent = message_fixture(None, &workspace);
    let (body, _) = agent.compose_message("看这个", &[], &[pdf]);
    assert!(body.contains("内容预览（截断）"), "{body}");
    assert!(body.contains("no case preview body"), "{body}");
    assert!(workspace.join("_previews").join("pdf_text").is_dir());
    assert!(
        !workspace.join("03_project").exists() && !workspace.join("00_agent").exists(),
        "无案例时不得创建案例目录"
    );
    std::fs::remove_dir_all(workspace).unwrap();
}

#[test]
fn failed_pdf_attachments_report_conclusion_without_blocking_others() {
    let workspace = attach_dir("failed");
    let encrypted = workspace.join("locked.pdf");
    let scanned = workspace.join("scan.pdf");
    let garbled = workspace.join("garbled.pdf");
    std::fs::write(&encrypted, crate::pdf::tests::encrypted_pdf()).unwrap();
    std::fs::write(&scanned, crate::pdf::tests::scanned_pdf()).unwrap();
    std::fs::write(&garbled, crate::pdf::tests::font_missing_pdf()).unwrap();
    std::fs::write(workspace.join("notes.txt"), "普通文本附件\n").unwrap();
    let mut agent = message_fixture(None, &workspace);
    let (body, _) = agent.compose_message(
        "核对三份 PDF",
        &[],
        &[
            encrypted.clone(),
            scanned.clone(),
            garbled.clone(),
            workspace.join("notes.txt"),
        ],
    );
    assert!(body.contains("encrypted"), "{body}");
    assert!(body.contains("不支持解密"), "{body}");
    assert!(body.contains("no_text_layer"), "{body}");
    assert!(body.contains("OCR"), "{body}");
    assert!(body.contains("font_missing"), "{body}");
    assert!(body.contains("乱码"), "{body}");
    // 非 PDF 附件行为不变，且失败不影响其他附件进入消息。
    assert!(body.contains("notes.txt"), "{body}");
    assert!(body.contains("普通文本附件"), "{body}");
    std::fs::remove_dir_all(workspace).unwrap();
}

#[test]
fn oversized_pdf_attachment_returns_too_large_without_parsing() {
    let workspace = attach_dir("huge");
    let huge = workspace.join("huge.pdf");
    let file = std::fs::File::create(&huge).unwrap();
    file.set_len(crate::pdf::MAX_FILE_BYTES + 1024).unwrap();
    drop(file);
    let mut agent = message_fixture(None, &workspace);
    let start = std::time::Instant::now();
    let (body, _) = agent.compose_message("大文件", &[], &[huge]);
    assert!(body.contains("too_large"), "{body}");
    assert!(body.contains("超过"), "{body}");
    assert!(start.elapsed() < std::time::Duration::from_secs(10));
    std::fs::remove_dir_all(workspace).unwrap();
}

#[test]
fn duplicate_pdf_attachment_reuses_the_same_cache_entry() {
    let workspace = attach_dir("duplicate");
    let pdf = workspace.join("same.pdf");
    std::fs::write(&pdf, crate::pdf::tests::text_pdf(&["duplicate cache body"])).unwrap();
    let mut agent = message_fixture(None, &workspace);
    let (first, _) = agent.compose_message("第一次", &[], std::slice::from_ref(&pdf));
    let cache = workspace.join("_previews").join("pdf_text");
    let count = std::fs::read_dir(&cache).unwrap().flatten().count();
    assert_eq!(count, 2, "一篇 PDF 只写 .txt 与 .json");
    let (second, _) = agent.compose_message("第二次", &[], std::slice::from_ref(&pdf));
    assert_eq!(std::fs::read_dir(&cache).unwrap().flatten().count(), 2, "重复附件命中缓存");
    assert!(first.contains("duplicate cache body") && second.contains("duplicate cache body"));
    std::fs::remove_dir_all(workspace).unwrap();
}

/// 同一种 HDF5 容器既可能是 CGNS 网格也可能是 TF-QFLUX 工程。
#[test]
fn gui_accepts_hdf_project_manifest_but_not_a_mesh() {
    let root = std::env::temp_dir().join(format!("gui-project-{}", crate::run_store::unique_id()));
    let dir = root.join("03_project");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("sample.qfx");
    let mut data = vec![0; 4120];
    data[..8].copy_from_slice(b"\x89HDF\r\n\x1a\n");
    std::fs::write(&file, &data).unwrap();
    assert!(!has_qflux_project(&root));
    data.extend_from_slice(br#"{"company":"TENFONG","product":"QFlux","mesh":["mesh-01.json"]}"#);
    std::fs::write(&file, &data).unwrap();
    assert!(!has_qflux_project(&root));
    data.extend_from_slice(br#"{"version":872449,"company":"TENFONG","product":"QFlux","mesh":["mesh-01.json"],"case":["case-01.json"]}"#);
    std::fs::write(&file, &data).unwrap();
    assert!(has_qflux_project(&root));
    assert!(!crate::adapters::is_tar_archive(&file));
    let _ = std::fs::remove_dir_all(root);
}

/// QFLUX 在 UI 请求启动后生成临时 CASE，首次点击时尚无离线 memory。
#[test]
fn gui_start_gate_binds_to_saved_project_only() {
    let root = std::env::temp_dir().join(format!("qfa-native-{}", crate::run_store::unique_id()));
    let project = root.join("03_project");
    std::fs::create_dir_all(&project).unwrap();
    let code = "from qfxPyApi import qxcmd\nqxcmd.ICmdStartSolver(True, 1)\n";
    assert!(native_gui_start(code));
    let (mut config, mut wf, cancel) = (Config::default(), Workflow::default(), Arc::new(AtomicBool::new(false)));
    config.qflux.live_gui = true;
    wf.case_dir = root.to_string_lossy().into_owned();
    wf.mesh_done = true;
    let mut emit = |_: ToolEv| {};
    let ctx = ToolCtx {cfg: &mut config, wf: &mut wf, cancel: &cancel, emit: &mut emit};
    assert!(native_gui_start("qxcmd.ICmdStartSolver(True, 1) # GUI 重新计算"));
    for bad in ["qxcmd.ICmdStartSolver(False, 1)", "qxcmd.ICmdRun()", "qxcmd.ICmdStartQSolver(True)",
        "qxcmd.ICmdStartSolver(True, 1)\nqxcmd.ICmdRun()", "qxcmd.ICmdStartSolver(True,1); other()"] {
        assert!(!native_gui_start(bad), "{bad}");
    }
    assert!(checked_gui_start(&root, code).is_err());
    std::fs::write(project.join("model.setup.json"), r#"{"files":{"QFlux":"03_project/model.qfx"}}"#).unwrap();
    assert!(checked_gui_start(&root, code).is_err());
    std::fs::write(project.join("model.qfx"), fake_qfx(2048)).unwrap();
    let recipe = crate::tools::qflux_script_source(
        r#"{"action":"start_solver","operation_id":"start_solver_01"}"#, &ctx).unwrap();
    assert!(native_gui_start(&recipe));
    let checked = checked_gui_start(&root, code).unwrap();
    assert!(checked.find("samefile(").unwrap() < checked.find(".ICmdStartSolver(").unwrap());
    assert_eq!(checked.matches(".ICmdStartSolver(").count(), 1);
    std::fs::write(project.join("active_run.json"), b"{}").unwrap();
    assert!(checked_gui_start(&root, code).is_err());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn live_script_is_not_replayed_after_automatic_host_switch() {
    assert!(!gui_target_changed(None, Some("gui-1")));
    assert!(!gui_target_changed(Some("gui-1"), Some("gui-1")));
    assert!(gui_target_changed(Some("gui-1"), Some("gui-2")));
    assert!(gui_target_changed(Some("gui-1"), None));
}

#[test]
fn verified_host_receipt_only_for_completed_gui_management() {
    let (mut agent, root) = qflux_preflight_fixture(r#"[{"host_id":"gui-910000"}]"#);
    let ensure = "mcp__qflux-mcp__ensure_qflux_host";
    for name in [ensure, "mcp__qflux-mcp__select_qflux_host"] {
        assert!(verified_control_receipt(name, true, None).is_none());
        agent.ensure_qflux_target(name, None, true).unwrap();
        let receipt = verified_control_receipt(name, true, agent.bound_gui_host.as_deref()).unwrap();
        let value: serde_json::Value = serde_json::from_str(&receipt).unwrap();
        assert_eq!(value["host_id"], "gui-910000");
        assert!(verified_control_receipt(name, false, Some("gui-910000")).is_none());
    }
    for name in ["mcp__other__ensure_qflux_host", "mcp__qflux-mcp__run_qfx_python"] {
        assert!(verified_control_receipt(name, true, Some("gui-910000")).is_none());
    }
    drop(agent);
    qflux_fixture_cleanup(&root);
}

#[cfg(windows)]
#[path = "../../validation/windows/project_live.rs"]
mod project_live;

#[cfg(windows)]
#[path = "../../validation/windows/handoff_live.rs"]
mod handoff_live;

#[test]
fn only_compact_verified_clean_process_logs() {
    for (name, kind) in [("run_geometry", "几何"), ("run_mesh", "网格")] {
        let raw = format!(
            "命令：测试\n--- 输出末尾 ---\n{}\n{kind}独立回读：通过\n下一步：固定动作",
            "progress\n".repeat(180)
        );
        let brief = context::model_receipt(name, true, &raw);
        assert!(estimate_tokens(&brief) < estimate_tokens(&raw));
        assert!(brief.ends_with("独立回读：通过\n下一步：固定动作"));
        assert_eq!(context::model_receipt(name, false, &raw), raw);
        assert_eq!(context::model_receipt("run_command", true, &raw), raw);
        for marker in ["Warning", "ERROR", "Traceback", "警告", "失败"] {
            let noisy = raw.replacen("progress", marker, 1);
            assert_eq!(context::model_receipt(name, true, &noisy), noisy);
        }
        let warning = format!("进程诊断：Warning : early problem\n{raw}");
        assert_eq!(context::model_receipt(name, true, &warning), warning);
        let no_check = raw.replace("独立回读", "文件生成");
        assert_eq!(context::model_receipt(name, true, &no_check), no_check);
    }
}
