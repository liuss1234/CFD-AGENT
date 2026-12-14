//! 可取消的 HTTP 流读取：取消时释放请求/响应，旧请求不能再发布文本或工具调用。
use anyhow::{bail, Context, Result};
use std::{
    future::Future,
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
    time::{Duration, Instant},
};

const CONTROL_POLL_MS: u64 = 80;
const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;

/// 进程内复用 tokio runtime：每次请求重建线程池与计时器会重复付费。
pub(super) fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            // 计时器只在多线程 runtime 下工作：controlled() 每 80 ms 轮询都依赖它。
            .enable_all()
            .build()
            .expect("tokio runtime 初始化失败")
    })
}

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
    idle_message: &str,
) -> Result<F::Output> {
    let mut future = std::pin::pin!(future);
    let start = Instant::now();
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(Cancelled.into());
        }
        if start.elapsed() >= idle {
            bail!("{idle_message}（{} 秒）", idle.as_secs());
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
    first_data_idle: Duration,
    stream_idle: Duration,
    mut on_line: impl FnMut(&str) -> Result<bool>,
) -> Result<()> {
    runtime().block_on(async {
        let first_data_message = "等待模型首段数据超时，已中止本次请求；可精简上下文或检查模型服务";
        let mut response = controlled(request.send(), cancel, first_data_idle, first_data_message)
            .await?
            .context("连接模型接口失败")?;
        if !response.status().is_success() {
            let status = response.status();
            let text = controlled(
                response.text(),
                cancel,
                stream_idle,
                "读取模型错误详情超时，已中止本次请求",
            )
            .await?
            .unwrap_or_default();
            bail!("模型接口返回 {status}：{}", super::truncate(&text, 600));
        }
        let mut buffer = Vec::new();
        let mut waiting_for_first_chunk = true;
        loop {
            let (idle, message) = if waiting_for_first_chunk {
                (first_data_idle, first_data_message)
            } else {
                (stream_idle, "模型输出中断超时，已中止本次请求")
            };
            let Some(chunk) = controlled(response.chunk(), cancel, idle, message).await?? else {
                break;
            };
            if !chunk.is_empty() {
                waiting_for_first_chunk = false;
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// runtime 必须进程内复用：地址相同即证明没有重建线程池与计时器。
    #[test]
    fn runtime_is_reused_across_calls() {
        assert!(std::ptr::eq(runtime(), runtime()));
    }
}
