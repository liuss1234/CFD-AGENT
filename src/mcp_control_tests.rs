//! 本地 stdio 服务验证取消通知与等待原请求结束，不连接实际 QFlux 宿主。
use super::*;
use std::sync::{atomic::AtomicBool, Arc};

#[test]
fn cancellation_notifies_server_and_waits_for_the_original_reply() {
    let directory = std::env::temp_dir().join(format!(
        "qflux-mcp-cancel-{}",
        crate::run_store::unique_id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let script = directory.join("mock.py");
    let started = directory.join("started");
    let notified = directory.join("notified");
    std::fs::write(&script,r#"import json,sys,pathlib
started=pathlib.Path(sys.argv[1]);notified=pathlib.Path(sys.argv[2]);active=None
def reply(i,v): print(json.dumps(dict(jsonrpc='2.0',id=i,result=v)),flush=True)
for line in sys.stdin:
    v=json.loads(line);method=v.get('method')
    if method=='initialize': reply(v['id'],dict(protocolVersion='2024-11-05',capabilities={},serverInfo=dict(name='mock',version='1')))
    elif method=='tools/list': reply(v['id'],dict(tools=[dict(name='wait',description='local test',inputSchema=dict(type='object',properties={}))]))
    elif method=='tools/call': active=v['id'];started.write_text('started')
    elif method=='notifications/cancelled':
        assert v['params']['requestId']==active
        notified.write_text('notification received')
        reply(active,dict(isError=True,content=[dict(type='text',text='cancelled')]))
"#).unwrap();
    let srv = McpServer {
        name: "local-cancel".into(),
        command: crate::test_python(),
        args: vec![
            "-u".into(),
            script.to_string_lossy().into(),
            started.to_string_lossy().into(),
            notified.to_string_lossy().into(),
        ],
        env: vec![],
        enabled: true,
    };
    let client = McpClient::start(&srv).unwrap();
    let flag = Arc::new(AtomicBool::new(false));
    let signal = flag.clone();
    let stopper = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        while !started.is_file() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(started.is_file());
        signal.store(true, Ordering::SeqCst);
    });
    let start = std::time::Instant::now();
    let result = client.call_with_assets(&client.defs[0].name, "{}", None, Some(&flag));
    assert!(result.is_err());
    assert!(notified.is_file());
    assert!(start.elapsed() < Duration::from_secs(3));
    stopper.join().unwrap();
}

#[test]
fn reconnect_replaces_a_stale_qflux_client_with_the_current_config() {
    // mock A：空工具列表（模拟 qflux-mcp.exe 旧路径失效、工具缺失）
    let directory = std::env::temp_dir().join(format!(
        "qflux-mcp-reconnect-{}",
        crate::run_store::unique_id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let script_a = directory.join("mock_a.py");
    let script_b = directory.join("mock_b.py");
    let body = |tools: &str| {
        format!(
            r#"import json,sys
def reply(i,v): print(json.dumps(dict(jsonrpc='2.0',id=i,result=v)),flush=True)
for line in sys.stdin:
 v=json.loads(line);m=v.get('method')
 if m=='initialize': reply(v['id'],dict(protocolVersion='2024-11-05',capabilities={{}},serverInfo=dict(name='mock',version='1')))
 elif m=='tools/list': reply(v['id'],dict(tools=[dict(name=n,description='t',inputSchema=dict(type='object',properties={{}})) for n in {tools}]))
"#
        )
    };
    std::fs::write(&script_a, body("[]")).unwrap();
    std::fs::write(&script_b, body("['list_qflux_hosts','select_qflux_host']")).unwrap();
    let srv_a = McpServer {
        name: "qflux-mcp".into(),
        command: crate::test_python(),
        args: vec!["-u".into(), script_a.to_string_lossy().into()],
        env: vec![],
        enabled: true,
    };
    let mut registry = McpRegistry::new(&[srv_a.clone()]).0;
    assert!(registry.defs().is_empty(), "mock A 应为空工具列表");
    // 配置更新为新路径（mock B 有工具），重连后 defs 恢复
    let srv_b = McpServer {
        args: vec!["-u".into(), script_b.to_string_lossy().into()],
        ..srv_a
    };
    let count = registry.reconnect("qflux-mcp", std::slice::from_ref(&srv_b)).expect("重连应成功");
    assert_eq!(count, 2);
    assert!(registry.defs().iter().any(|d| d.name == "mcp__qflux-mcp__list_qflux_hosts"));
    // 配置中服务器被禁用时不再重连
    let disabled = McpServer { enabled: false, ..srv_b };
    assert!(registry.reconnect("qflux-mcp", std::slice::from_ref(&disabled)).is_none());
    let _ = std::fs::remove_dir_all(&directory);
}
