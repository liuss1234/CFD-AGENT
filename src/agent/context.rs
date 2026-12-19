//! 会话恢复、上下文压缩和工具结果清洗。
use super::*;

impl Agent {
    /// 组装用户消息：图片转 Data URI；附件复制到案例交付目录并附上摘要
    pub(super) fn compose_message(
        &mut self,
        text: &str,
        images: &[PathBuf],
        files: &[PathBuf],
    ) -> (String, Vec<String>) {
        let mut body = text.trim().to_string();
        let mut uris: Vec<String> = Vec::new();

        for p in images {
            match crate::media::data_uri(p) {
                Ok(u) => uris.push(u),
                Err(e) => body.push_str(&format!("\n（图片读取失败：{e:#}）")),
            }
        }
        if !uris.is_empty() {
            body.push_str(&format!(
                "\n\n[本轮附带 {} 张图片（截图/图像），请直接查看图像内容]",
                uris.len()
            ));
        }

        if files.is_empty() {
            return (body, uris);
        }

        body.push_str("\n\n# 用户附件\n");
        let case = self.wf.case_dir.trim().to_string();
        for p in files {
            let name = p
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "附件".into());
            let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);

            // 图片类附件同样作为多模态输入
            if crate::media::is_image(p) {
                match crate::media::data_uri(p) {
                    Ok(u) => {
                        uris.push(u);
                        body.push_str(&format!("- {name}：已作为图像输入\n"));
                    }
                    Err(e) => body.push_str(&format!("- {name}：图片读取失败：{e:#}\n")),
                }
                continue;
            }

            body.push_str(&format!("- {name}（{}）\n", human_size(size)));
            let mut placed: Option<PathBuf> = None;
            if !case.is_empty() {
                let root = PathBuf::from(&case);
                if root.is_dir() {
                    match tools::import_attachment(&root, p) {
                        Ok(dest) => {
                            crate::reuse::written(&mut self.wf, &dest);
                            placed = Some(dest);
                        }
                        Err(e) => body.push_str(&format!("  复制到案例目录失败：{e:#}\n")),
                    }
                }
            }
            match &placed {
                Some(dest) => {
                    let rel = dest
                        .strip_prefix(&case)
                        .map(|r| r.display().to_string())
                        .unwrap_or_else(|_| dest.display().to_string());
                    body.push_str(&format!(
                        "  已放入交付目录：{rel}（原路径：{}）\n",
                        p.display()
                    ));
                }
                None => body.push_str(&format!(
                    "  原路径：{}（尚未创建案例，创建后请让我导入到对应交付目录）\n",
                    p.display()
                )),
            }
            // PDF 附件：从导入后的副本抽取前几页作为预览；失败只给结论，不阻断发送。
            if p.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
            {
                let source = placed.clone().unwrap_or_else(|| p.clone());
                let cache = crate::pdf::preview_cache_root(&case, &self.cfg.workspace);
                body.push_str(&crate::pdf::preview(
                    &source,
                    &cache,
                    crate::pdf::PREVIEW_PAGES,
                    crate::pdf::PREVIEW_BYTES,
                ));
                continue;
            }
            // 文本类附件（含 STEP/IGES 等文本几何）附上前段内容，便于模型理解
            if crate::media::is_text_like(p) && size <= 4 * 1024 * 1024 {
                if let Ok(t) = std::fs::read_to_string(p) {
                    body.push_str("  内容预览（截断）：\n```\n");
                    body.push_str(&preview(&t, 4000));
                    body.push_str("\n```\n");
                }
            }
        }
        body.push_str(
            "\n（已创建案例的附件按类型归入 01_geometry / 02_mesh / 03_project / 04_results）\n",
        );
        (body, uris)
    }

    /// 控制上下文体积：按估算 token 预算裁剪早期消息，保留摘要与最近若干条
    pub(super) fn trim_history(&mut self) {
        trim_messages(&mut self.history);
    }
}

/// 合并相邻同角色消息，保证恢复后的历史满足 user/assistant 交替。
///
/// 会话记录里可能连续出现多条 assistant（工具结果图片各记一条），直接回填
/// 会让部分 OpenAI 兼容服务拒绝请求。恢复路径只回填纯文本，因此这里不保留
/// tool_calls，避免出现没有对应 tool 响应的孤儿调用。
pub(super) fn normalize_roles(history: &mut Vec<Msg>) {
    if history.len() < 3 {
        return;
    }
    let mut merged: Vec<Msg> = Vec::with_capacity(history.len());
    for message in history.drain(..) {
        match merged.last_mut() {
            Some(last) if last.role == message.role && message.role != "system" => {
                match (&mut last.content, message.content) {
                    (Some(text), Some(extra)) => {
                        if !text.is_empty() && !extra.is_empty() {
                            text.push_str("\n\n");
                        }
                        text.push_str(&extra);
                    }
                    (slot @ None, Some(extra)) => *slot = Some(extra),
                    _ => {}
                }
            }
            _ => merged.push(message),
        }
    }
    *history = merged;
}

/// 按 token 预算裁剪消息列表（抽成自由函数便于单测）
pub(super) fn trim_messages(history: &mut Vec<Msg>) {
    if history.len() <= 1 {
        return;
    }
    // 历史图片只保留最近一条消息，其余先换成占位文字
    compact_old_images(history);
    let total: usize = history.iter().map(msg_tokens).sum();
    if total <= HISTORY_TOKEN_BUDGET && history.len() <= 60 {
        return;
    }
    // 从尾部向前累计到预算以内，且至少保留最近若干条
    let mut keep = msg_tokens(&history[0]);
    let mut start = history.len();
    while start > 1 {
        let next = start - 1;
        let t = msg_tokens(&history[next]);
        if history.len() - next > HISTORY_KEEP_MIN && keep + t > HISTORY_TOKEN_BUDGET {
            break;
        }
        keep += t;
        start = next;
    }
    // 起点不能落在 tool 结果上，否则它的 assistant tool_call 会被切掉
    while start < history.len() && history[start].role == "tool" {
        start += 1;
    }
    // 原始消息在裁剪窗口内全部是 tool，说明整段无可用文本，直接放弃压缩
    if start >= history.len() {
        return;
    }
    let digest = summarize_dropped(&history[1..start]);
    let mut new_hist = vec![history[0].clone()];
    if !digest.is_empty() {
        new_hist.push(Msg::system(format!(
            "（早前对话已压缩，摘要如下，供你保持连续性）\n{digest}"
        )));
    }
    new_hist.extend_from_slice(&history[start..]);
    *history = new_hist;
    // 窗口内较早的工具结果再压一次，避免大段日志长期占用预算
    compact_old_tool_results(history);
}

/// 历史图片只保留最近一条，其余替换为占位说明
pub(super) fn compact_old_images(history: &mut [Msg]) {
    let Some(last) = history.iter().rposition(|m| !m.images.is_empty()) else {
        return;
    };
    for (i, m) in history.iter_mut().enumerate() {
        if i == last || m.images.is_empty() {
            continue;
        }
        let n = m.images.len();
        m.images.clear();
        if let Some(c) = &mut m.content {
            c.push_str(&format!("\n（此前 {n} 张图片已省略，需要时请重新发送）"));
        }
    }
}

/// 较早的工具结果只保留头尾，中段压缩并提示完整内容位置
pub(super) fn compact_old_tool_results(history: &mut [Msg]) {
    let cutoff = history.len().saturating_sub(6);
    for m in history.iter_mut().take(cutoff) {
        if m.role != "tool" {
            continue;
        }
        let Some(text) = m.content.clone() else {
            continue;
        };
        if text.chars().count() <= HISTORY_TOOL_CHARS * 2 {
            continue;
        }
        let head: String = text.chars().take(HISTORY_TOOL_CHARS).collect();
        let tail: String = text
            .chars()
            .rev()
            .take(HISTORY_TOOL_CHARS / 2)
            .collect::<Vec<char>>()
            .into_iter()
            .rev()
            .collect();
        m.content = Some(format!(
            "{head}\n…（中段已压缩，完整内容见日志或结果文件）…\n{tail}"
        ));
    }
}

/// 上下文预算（估算 token）：超过后压缩早期消息
pub(super) const HISTORY_TOKEN_BUDGET: usize = 40_000;
/// 至少保留的最近消息条数，避免预算过小时把整轮对话裁掉
pub(super) const HISTORY_KEEP_MIN: usize = 8;
/// 历史窗口内旧工具结果保留的字符数（头 + 尾）
pub(super) const HISTORY_TOOL_CHARS: usize = 1200;

/// 粗略估算 token：ASCII 约 4 字节/token，中文约 1 字/token
pub(super) fn estimate_tokens(text: &str) -> usize {
    let ascii = text.bytes().filter(|b| *b < 0x80).count();
    let non_ascii = text.len() - ascii;
    ascii / 4 + non_ascii / 3 + 1
}

/// 单条消息的 token 估算；图片按 800 token/张计
pub(super) fn msg_tokens(m: &Msg) -> usize {
    let content = m.content.as_deref().map(estimate_tokens).unwrap_or(0);
    let calls: usize = m
        .tool_calls
        .iter()
        .map(|c| estimate_tokens(&c.arguments))
        .sum();
    content + calls + m.images.len() * 800
}

/// 工具结果上限：超过后保留头尾、省略中段（单条约 8 KB）
pub(super) const TOOL_RESULT_MAX_BYTES: usize = 8 * 1024;
/// 截断时保留的头部字节数，剩余额度分配给尾部
pub(super) const TOOL_RESULT_HEAD_BYTES: usize = 5 * 1024;
/// 清洗阶段最多保留的字节数，防止超大日志撑爆内存
pub(super) const TOOL_SCAN_LIMIT: usize = 256 * 1024;

/// 清洗工具输出：去掉 ANSI 转义与控制字符，并限制总字节数
pub(super) fn sanitize_tool_output(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::new();
    let mut i = 0usize;
    let mut total = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        // ANSI CSI 序列：ESC '[' ... 终止字节
        if b == 0x1b {
            i += 1;
            if i < bytes.len() && bytes[i] == b'[' {
                i += 1;
                while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
            }
            continue;
        }
        // 控制字符（保留换行、制表、回车）
        if (b < 0x20 && b != b'\n' && b != b'\t' && b != b'\r') || b == 0x7f {
            i += 1;
            continue;
        }
        let step = utf8_step(b);
        let end = (i + step).min(bytes.len());
        if total + (end - i) > TOOL_SCAN_LIMIT {
            break;
        }
        out.push_str(&String::from_utf8_lossy(&bytes[i..end]));
        total += end - i;
        i = end;
    }
    // 分级截断：保留头部与尾部，中间省略；完整内容仍在日志/结果文件中
    if out.len() > TOOL_RESULT_MAX_BYTES {
        let head = floor_boundary(&out, TOOL_RESULT_HEAD_BYTES);
        let tail_from = floor_boundary(
            &out,
            out.len() - (TOOL_RESULT_MAX_BYTES - TOOL_RESULT_HEAD_BYTES),
        );
        out = format!(
            "{}\n…（结果已截断：中段已省略，原始 {} 字节；完整输出见执行日志或结果文件）…\n{}",
            &out[..head],
            raw.len(),
            &out[tail_from..]
        );
    }
    out
}

/// 返回不超过 `max` 的 UTF-8 字符边界，避免切在半个汉字上
pub(super) fn floor_boundary(s: &str, max: usize) -> usize {
    if max >= s.len() {
        return s.len();
    }
    let mut i = max;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// 依据 UTF-8 首字节判断字符长度
pub(super) fn utf8_step(b: u8) -> usize {
    if b < 0x80 {
        1
    } else if b >> 5 == 0b110 {
        2
    } else if b >> 4 == 0b1110 {
        3
    } else if b >> 3 == 0b11110 {
        4
    } else {
        1
    }
}

/// 压缩前把被裁掉的消息拼成确定性摘要（不额外调用模型）
pub(super) fn summarize_dropped(msgs: &[Msg]) -> String {
    let mut users: Vec<String> = Vec::new();
    let mut tools: Vec<String> = Vec::new();
    let mut fails = 0usize;
    for m in msgs {
        match m.role.as_str() {
            "user" => {
                if let Some(c) = &m.content {
                    if !c.trim().is_empty() {
                        users.push(first_line(c, 60));
                    }
                }
            }
            "tool" => {
                let name = m.tool_name.clone().unwrap_or_else(|| "工具".into());
                let head = m
                    .content
                    .as_deref()
                    .map(|c| first_line(c, 40))
                    .unwrap_or_default();
                let failed =
                    head.contains("失败") || head.contains("错误") || head.contains("Error");
                if failed {
                    fails += 1;
                }
                let entry = format!("{name}：{head}");
                if !tools.contains(&entry) {
                    tools.push(entry);
                }
            }
            _ => {}
        }
    }
    let mut lines: Vec<String> = Vec::new();
    if !users.is_empty() {
        let take = users.len().saturating_sub(6);
        let tail: Vec<String> = users[take..].to_vec();
        lines.push(format!("- 用户此前的需求：{}", tail.join("；")));
    }
    if !tools.is_empty() {
        let take = tools.len().saturating_sub(10);
        let tail: Vec<String> = tools[take..].to_vec();
        lines.push(format!("- 已执行工具及结果：{}", tail.join("；")));
    }
    if fails > 0 {
        lines.push(format!("- 期间失败 {fails} 次，失败原因需在后续操作中规避"));
    }
    lines.join("\n")
}

/// 仅压缩已独立验收的 CAD/网格命令输出；原始日志、报告和用户界面完全保留。
/// 工具失败、缺失验收摘要或带警告/异常时不折叠，避免掩盖诊断信息。
pub(super) fn model_receipt<'a>(name: &str, ok: bool, text: &'a str) -> std::borrow::Cow<'a, str> {
    use std::borrow::Cow;
    if !ok || text.len() < 900 || !matches!(name, "run_geometry" | "run_mesh") {
        return Cow::Borrowed(text);
    }
    let Some((header, tail)) = text.split_once("\n--- 输出末尾 ---\n") else {
        return Cow::Borrowed(text);
    };
    if header.contains("进程诊断：") {
        return Cow::Borrowed(text);
    }
    let required = if name == "run_mesh" {
        "\n网格独立回读："
    } else {
        "\n几何独立回读："
    };
    let Some(end) = tail.rfind(required) else {
        return Cow::Borrowed(text);
    };
    let prefix = &tail[..end];
    let start = [
        "\n已归集几何产物到 ",
        "\n几何独立回读：",
        "\n已独立核实全部 HEX8",
        "\n单位提示",
        "\n下一步：",
        "\n米制 CGNS：",
        "\n如需米制 CGNS：",
    ]
    .iter()
    .filter_map(|marker| prefix.find(marker))
    .min()
    .unwrap_or(end);
    let log = tail[..start].to_lowercase();
    if start < 500
        || [
            "warning",
            "error",
            "exception",
            "traceback",
            "failed",
            "警告",
            "异常",
            "失败",
            "错误",
        ]
        .iter()
        .any(|key| log.contains(key))
    {
        return Cow::Borrowed(text);
    }
    Cow::Owned(format!(
        "{header}\n已折叠成功日志，必要时用 get_output。{}",
        &tail[start..]
    ))
}
