//! 本地 HTTP 服务复现首字等待、流式输出和工具分片期间中断，不访问真实模型。
use super::*;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};

fn request(stream: &mut TcpStream) -> serde_json::Value {
    // 并发回归时构建/调度会拉长客户端就绪时间，读超时放宽并允许重试，
    // 避免把「对端还没写完」误判为测试失败。
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let mut bytes = Vec::new();
    loop {
        let mut buffer = [0u8; 4096];
        let n = match stream.read(&mut buffer) {
            Ok(0) => panic!("mock 连接在请求完成前关闭"),
            Ok(n) => n,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue
            }
            Err(error) => panic!("读取 mock 请求失败：{error}"),
        };
        bytes.extend_from_slice(&buffer[..n]);
        if let Some(end) = bytes.windows(4).position(|p| p == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..end]).to_lowercase();
            let count = head
                .lines()
                .find_map(|line| {
                    line.strip_prefix("content-length:")
                        .and_then(|s| s.trim().parse::<usize>().ok())
                })
                .unwrap();
            if bytes.len() >= end + 4 + count {
                return serde_json::from_slice(&bytes[end + 4..end + 4 + count]).unwrap();
            }
        }
    }
}

#[test]
fn agent_interrupt_keeps_partial_context_and_never_executes_old_tool_calls() {
    use crate::{
        agent::{self, AgentCmd, AgentEv},
        config::Config,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    // 给监听 socket 设超时，避免并发其他测试时 accept 永久阻塞。
    listener
        .set_nonblocking(false)
        .unwrap();
    let server = std::thread::spawn(move || {
        for round in 0..2 {
            listener
                .set_nonblocking(false)
                .unwrap();
            // Windows 上 accept 超时用 SO_RCVTIMEO 实现，通过 read_timeout 设置。
            // 这里直接用阻塞 accept + 外部截止时间做简单保护。
            let deadline = Instant::now() + Duration::from_secs(20);
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(conn) => break conn,
                    Err(e)
                        if (e.kind() == std::io::ErrorKind::WouldBlock
                            || e.raw_os_error() == Some(10035)
                            || e.raw_os_error() == Some(11))
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => panic!("mock server round {round} accept 失败：{e}"),
                }
            };
            let body = request(&mut stream);
            if round == 0 {
                stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
                let chunk = serde_json::json!({"choices":[{"delta":{"content":"旧回答片段","tool_calls":[{"index":0,"id":"old-tool","function":{"name":"write_file","arguments":"{\"path\":\"must-not-run.txt\",\"content\":\"bad\"}"}}]}}]});
                writeln!(stream, "data: {chunk}\n").unwrap();
                stream.flush().unwrap();
                let mut byte = [0u8; 1];
                let _ = stream.read(&mut byte);
            } else {
                let messages = body["messages"].as_array().unwrap();
                assert!(messages.iter().any(|m| m["role"] == "assistant"
                    && m["content"]
                        .as_str()
                        .is_some_and(|s| s.contains("旧回答片段") && s.contains("中断"))));
                assert_eq!(messages.iter().filter(|m| m["role"] == "user").count(), 2);
                assert!(messages.last().unwrap()["content"]
                    .as_str()
                    .unwrap()
                    .contains("改为 1 mm"));
                assert!(
                    !messages.iter().any(|m| m.get("tool_calls").is_some()),
                    "未完成的工具分片不能成为有效调用"
                );
                let data="data: {\"choices\":[{\"delta\":{\"content\":\"已按新指令继续\"}}]}\n\ndata: [DONE]\n\n";
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",data.len()).unwrap();
            }
        }
    });
    let root = std::env::temp_dir().join(format!("qflux-steer-{}", crate::run_store::unique_id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::default();
    cfg.workspace = root.to_string_lossy().into();
    cfg.llm.base_url = format!("http://{address}/v1");
    cfg.llm.model = "mock-steer".into();
    cfg.llm.api_key = "test".into();
    let (tx, rx, cancel) = agent::spawn(cfg);
    let send = |text: &str| {
        tx.send(AgentCmd::User {
            text: text.into(),
            preview: None,
            images: vec![],
            files: vec![],
        })
        .unwrap()
    };
    send("先处理原任务");
    let mut inserted = false;
    let mut output = String::new();
    let mut cancelled_at = None;
    // 总期限：单步都有 30 秒上限，但事件序列异常时也要让测试失败而不是挂住整套回归。
    let hard_deadline = Instant::now() + Duration::from_secs(90);
    loop {
        assert!(
            Instant::now() < hard_deadline,
            "取消用例超过总期限（90 秒），疑似卡在等待事件"
        );
        match rx.recv_timeout(Duration::from_secs(30)).unwrap() {
            AgentEv::Delta(text) => {
                output.push_str(&text);
                if !inserted && text.contains("旧回答") {
                    cancel.store(true, Ordering::SeqCst);
                    cancelled_at = Some(Instant::now());
                }
            }
            AgentEv::Busy(false) if !inserted => {
                assert!(cancelled_at.unwrap().elapsed() < Duration::from_secs(2));
                send("入口尺寸改为 1 mm，继续原任务");
                inserted = true;
            }
            AgentEv::Busy(false) => break,
            AgentEv::ToolStart { .. } => panic!("旧工具调用不应执行"),
            AgentEv::Error(error) => panic!("{error}"),
            _ => {}
        }
    }
    assert!(output.contains("已按新指令继续"));
    assert!(!root.join("must-not-run.txt").exists());
    server.join().unwrap();
}

#[test]
fn cancellation_closes_http_during_headers_text_and_tool_fragments() {
    let hard_deadline = Instant::now() + Duration::from_secs(120);
    for provider in [Provider::OpenAi, Provider::Ollama] {
        for phase in ["headers", "text", "tools"] {
            assert!(
                Instant::now() < hard_deadline,
                "HTTP 中断用例超过总期限（120 秒），疑似卡在 mock server 或客户端"
            );
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let (ready_tx, ready_rx) = mpsc::channel();
            let server = std::thread::spawn(move || {
                // accept 超时 20 秒，防止并发下其他测试卡住时永久阻塞。
                let deadline = Instant::now() + Duration::from_secs(20);
                let (mut stream, _) = loop {
                    match listener.accept() {
                        Ok(conn) => break conn,
                        Err(e)
                            if (e.kind() == std::io::ErrorKind::WouldBlock
                                || e.raw_os_error() == Some(10035)
                                || e.raw_os_error() == Some(11))
                                && Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => panic!("mock server accept 失败 ({provider:?}/{phase}): {e}"),
                    }
                };
                request(&mut stream);
                if phase != "headers" {
                    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
                    let fragment=match (provider,phase) {
                        (Provider::OpenAi,"text")=>"data: {\"choices\":[{\"delta\":{\"content\":\"正在处理\"}}]}\n\n",
                        (Provider::OpenAi,_)=>"data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"old\",\"function\":{\"name\":\"run_command\",\"arguments\":\"{\"}}]}}]}\n\n",
                        (Provider::Ollama,"text")=>"{\"message\":{\"content\":\"正在处理\"},\"done\":false}\n",
                        _=>"{\"message\":{\"tool_calls\":[{\"function\":{\"name\":\"run_command\",\"arguments\":{}}}]},\"done\":false}\n",
                    };
                    stream.write_all(fragment.as_bytes()).unwrap();
                    stream.flush().unwrap();
                }
                ready_tx.send(()).unwrap();
                // 客户端取消必须关闭本地请求，而不是遗留仍在等待服务端的读线程。
                let mut byte = [0u8; 1];
                match stream.read(&mut byte) {
                    Ok(0) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
                    other => panic!("取消后 HTTP 连接仍未关闭：{other:?}"),
                }
            });
            let flag = Arc::new(AtomicBool::new(false));
            let signal = flag.clone();
            let stopper = std::thread::spawn(move || {
                // 15 秒等首个请求到达，覆盖并发 + TLS 初始化延迟。
                ready_rx.recv_timeout(Duration::from_secs(15)).unwrap();
                std::thread::sleep(Duration::from_millis(150));
                signal.store(true, Ordering::SeqCst);
            });
            let mut cfg = LlmConfig::default();
            cfg.provider = provider;
            cfg.base_url = format!("http://{address}/v1");
            cfg.ollama_base_url = format!("http://{address}");
            let start = Instant::now();
            let result = chat_with_cancel(&cfg, &[Msg::user("测试取消")], &[], &flag, &mut |_| {});
            assert!(
                result
                    .as_ref()
                    .err()
                    .is_some_and(|error| error.is::<Cancelled>()),
                "{provider:?}/{phase}: {result:?}"
            );
            // 覆盖 reqwest 初始化 + 15 秒就绪等待，属于取消语义而非超时语义。
            assert!(start.elapsed() < Duration::from_secs(20));
            stopper.join().unwrap();
            server.join().unwrap();
        }
    }
}
