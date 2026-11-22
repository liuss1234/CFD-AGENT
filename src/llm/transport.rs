//! 可取消的 HTTP 流读取：取消时释放请求/响应，旧请求不能再发布文本或工具调用。
use anyhow::{bail, Context, Result};
use std::{
    future::Future,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const CONTROL_POLL_MS: u64 = 80;
const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;

/// 取消与网络故障分别处理，用户中断不触发自动重试。
#[derive(Debug)]
pub struct Cancelled;
impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "用户已中断本次请求")
    }
}
impl std::error::Error for Cancelled {}

async fn controlled<F: Future>(
    future: F,
    cancel: &AtomicBool,
    idle: Duration,
) -> Result<F::Output> {
    let mut future = std::pin::pin!(future);
    let start = Instant::now();
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(Cancelled.into());
        }
        if start.elapsed() >= idle {
            bail!("LLM 流空闲超时，已中止本次请求");
        }
        match tokio::time::timeout(Duration::from_millis(CONTROL_POLL_MS), &mut future).await {
            Ok(value) => {
                if cancel.load(Ordering::SeqCst) {
                    return Err(Cancelled.into());
                }
                return Ok(value);
            }
            Err(_) => {}
        }
    }
}

/// 独立 I/O 工作线程驱动异步网络；丢弃 future 会真正停止本地读取，不遗留后台读线程。
pub fn lines(
    request: reqwest::RequestBuilder,
    cancel: &AtomicBool,
    idle: Duration,
    mut on_line: impl FnMut(&str) -> Result<bool>,
) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let mut response = controlled(request.send(), cancel, idle)
            .await?
            .context("连接模型接口失败")?;
        if !response.status().is_success() {
            let status = response.status();
            let text = controlled(response.text(), cancel, idle)
                .await?
                .unwrap_or_default();
            bail!("模型接口返回 {status}：{}", super::truncate(&text, 600));
        }
        let mut buffer = Vec::new();
        while let Some(chunk) = controlled(response.chunk(), cancel, idle).await?? {
            buffer.extend_from_slice(&chunk);
            while let Some(end) = buffer.iter().position(|b| *b == b'\n') {
                if end > MAX_LINE_BYTES {
                    bail!("模型流单行超过 8 MB");
                }
                let line = String::from_utf8_lossy(&buffer[..end]);
                if !on_line(&line)? {
                    return Ok(());
                }
                buffer.drain(..=end);
            }
            if buffer.len() > MAX_LINE_BYTES {
                bail!("模型流单行超过 8 MB");
            }
        }
        if !buffer.is_empty() {
            on_line(&String::from_utf8_lossy(&buffer))?;
        }
        Ok(())
    })
}
