//! 内嵌测试桩：语义 ID 注册表、RawInput 事件注入、状态树与截图。
//!
//! 设计边界（与方案一致）：
//! 1. 仅由 `--test-harness` 显式开启，未开启时 `on/on_val` 只做一次原子读，零布局影响。
//! 2. 事件注入走 `eframe::App::raw_input_hook`，在 `begin_pass` 之前写入 RawInput，
//!    这样 PointerState / Scroll 状态与真实鼠标一致；在 `update` 里推 Event 不会更新指针状态。
//! 3. 状态树来自每个控件显式注册，不依赖 AccessKit；同帧重复 ID 会被记录并让测试失败。

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};

use eframe::egui;
use serde_json::{json, Value};

mod capture;
pub mod mcp;
pub mod mock;

static ENABLED: AtomicBool = AtomicBool::new(false);
static ALLOW_DESTRUCTIVE: AtomicBool = AtomicBool::new(false);
static UI_CTX: OnceLock<egui::Context> = OnceLock::new();
static QUEUE: Mutex<Vec<Req>> = Mutex::new(Vec::new());
static MOCK: Mutex<Option<MockCfg>> = Mutex::new(None);

/// 控件角色：只用于状态树标注，不参与布局。
#[derive(Clone, Copy)]
pub enum Role {
    Label,
    Button,
    Toggle,
    Radio,
    Combo,
    Input,
    Slider,
    Collapse,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Label => "label",
            Role::Button => "button",
            Role::Toggle => "toggle",
            Role::Radio => "radio",
            Role::Combo => "combo",
            Role::Input => "input",
            Role::Slider => "slider",
            Role::Collapse => "collapse",
        }
    }
}

#[derive(Clone)]
pub struct Node {
    pub id: String,
    pub role: &'static str,
    pub label: String,
    pub rect: [f32; 4],
    pub enabled: bool,
    pub focused: bool,
    pub value: Option<String>,
    /// 控件真实的 egui Id：点击输入框后主动请求焦点，
    /// 避免后台窗口下指针事件不足以让 TextEdit 进入编辑态。
    pub egui_id: egui::Id,
}

struct FrameBuf {
    nodes: Vec<Node>,
    seen: HashSet<String>,
    dup: Vec<String>,
    frame: u64,
}

impl FrameBuf {
    fn new() -> Self {
        Self {
            nodes: Vec::new(),
            seen: HashSet::new(),
            dup: Vec::new(),
            frame: 0,
        }
    }

    fn push(&mut self, node: Node) {
        // 同帧重复 ID 说明命名冲突，记下来交给状态树，测试侧据此判失败。
        if !self.seen.insert(node.id.clone()) {
            if !self.dup.contains(&node.id) {
                self.dup.push(node.id.clone());
            }
        }
        self.nodes.push(node);
    }

    /// 进入新一帧：帧号递增并清空上一帧的收集结果。
    fn reset(&mut self) {
        self.frame += 1;
        self.nodes.clear();
        self.seen.clear();
        self.dup.clear();
    }
}

thread_local! {
    static BUF: RefCell<FrameBuf> = RefCell::new(FrameBuf::new());
    /// 下一次截图请求：路径、缩放、裁剪（points，可空）、回执。
    static SHOT: RefCell<Option<ShotReq>> = RefCell::new(None);
    static SHOT_SENT: Cell<bool> = const { Cell::new(false) };
    /// 延迟到第 N 帧后再回执的等待请求。
    static WAITS: RefCell<Vec<(u32, Req)>> = RefCell::new(Vec::new());
    /// 延迟到帧末回执的状态查询。
    static STATES: RefCell<Vec<Req>> = RefCell::new(Vec::new());
}

/// 一次 MCP 工具调用的回执通道。
pub struct Req {
    pub tool: String,
    pub args: Value,
    pub reply: mpsc::Sender<Result<Value, String>>,
}

struct ShotReq {
    path: String,
    scale: f32,
    crop: Option<[f32; 4]>,
    reply: mpsc::Sender<Result<Value, String>>,
}

/// 由 main 在启动时调用；profile 只记录在 mock 配置里。
pub fn enable(allow_destructive: bool) {
    ALLOW_DESTRUCTIVE.store(allow_destructive, Ordering::SeqCst);
    ENABLED.store(true, Ordering::SeqCst);
}

pub fn active() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn allow_destructive() -> bool {
    ALLOW_DESTRUCTIVE.load(Ordering::Relaxed)
}

pub struct MockCfg {
    pub base_url: String,
    pub model: String,
}

/// ui profile 把 Mock LLM 地址登记进来，供状态树与工具返回展示。
pub fn set_mock(cfg: MockCfg) {
    *MOCK.lock().unwrap() = Some(cfg);
}

pub fn mock_base_url() -> Option<String> {
    MOCK.lock().unwrap().as_ref().map(|m| m.base_url.clone())
}

/// 注册一个可交互控件。未开启测试桩时立即返回，不分配字符串。
#[inline]
pub fn on(id: &str, role: Role, resp: &egui::Response, label: &str) {
    if !active() {
        return;
    }
    push_node(id, role, resp, label, None);
}

/// 注册带值的控件（输入框 / 下拉 / 滑条）。
#[inline]
pub fn on_val(id: &str, role: Role, resp: &egui::Response, label: &str, value: &str) {
    if !active() {
        return;
    }
    push_node(id, role, resp, label, Some(value.to_string()));
}

fn push_node(id: &str, role: Role, resp: &egui::Response, label: &str, value: Option<String>) {
    let rect = resp.rect;
    let node = Node {
        id: id.to_string(),
        role: role.as_str(),
        label: label.to_string(),
        rect: [rect.min.x, rect.min.y, rect.width(), rect.height()],
        enabled: resp.enabled(),
        focused: resp.has_focus(),
        value,
        egui_id: resp.id,
    };
    BUF.with(|buf| buf.borrow_mut().push(node));
}

/// 每帧 update 开始时调用：上一帧的注册表就此定格（raw_input_hook 已用它解析坐标），
/// 本帧重新收集，避免跨帧累积造成"重复 ID"误报。
pub fn frame_begin() {
    if !active() {
        return;
    }
    BUF.with(|buf| {
        let mut b = buf.borrow_mut();
        b.reset();
    });
}

/// App::update 末尾调用：生成状态树、处理延迟回执与截图。
pub fn frame_end(ctx: &egui::Context, view: &str, alive: bool, busy: bool, collapsed: bool) {
    if !active() {
        return;
    }
    // Hidden WGL windows stop receiving paint events. Keep only test
    // viewports off the desktop after eframe's first paint instead.
    if BUF.with(|buf| buf.borrow().frame == 2)
        && std::env::args_os().any(|arg| arg == "--hidden")
    {
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(-16000., -16000.)));
    }
    if UI_CTX.get().is_none() {
        let _ = UI_CTX.set(ctx.clone());
    }
    let snapshot = snapshot(ctx, view, alive, busy, collapsed);
    for req in STATES.with(|s| s.borrow_mut().drain(..).collect::<Vec<_>>()) {
        let _ = req.reply.send(Ok(snapshot.clone()));
    }
    // 等待类请求按帧递减，到点后回执同一份状态树。
    let ready: Vec<Req> = WAITS.with(|w| {
        let mut list = w.borrow_mut();
        let mut done = Vec::new();
        let mut keep = Vec::new();
        for (frames, req) in list.drain(..) {
            let left = frames.saturating_sub(1);
            if left == 0 {
                done.push(req);
            } else {
                keep.push((left, req));
            }
        }
        *list = keep;
        done
    });
    for req in ready {
        let _ = req.reply.send(Ok(snapshot.clone()));
    }
    handle_shot(ctx);
}

/// 处理截图请求：先发视口命令，下一帧从 Event::Screenshot 收图并落盘。
fn handle_shot(ctx: &egui::Context) {
    let pending = SHOT.with(|s| s.borrow().is_some());
    if !pending {
        return;
    }
    if !SHOT_SENT.with(|s| s.get()) {
        let ppp = ctx.pixels_per_point();
        let size = ctx.screen_rect().size() * ppp;
        let pixels = [size.x.round() as u32, size.y.round() as u32];
        let denied = SHOT.with(|slot| {
            let mut pending = slot.borrow_mut();
            let request = pending.as_ref()?;
            let err = capture::check(pixels, request.scale, request.crop, ppp, capture::available()).err()?;
            Some((pending.take()?, err))
        });
        if let Some((request, error)) = denied {
            let _ = request.reply.send(Err(error));
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(())));
        SHOT_SENT.with(|s| s.set(true));
        ctx.request_repaint();
        return;
    }
    let image = ctx.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Screenshot { image, .. } => Some(image.clone()),
            _ => None,
        })
    });
    let Some(image) = image else {
        ctx.request_repaint();
        return;
    };
    let Some(req) = SHOT.with(|s| s.borrow_mut().take()) else {
        return;
    };
    SHOT_SENT.with(|s| s.set(false));
    let _ = req.reply.send(save_shot(ctx, &image, &req));
}

fn save_shot(
    ctx: &egui::Context,
    image: &egui::ColorImage,
    req: &ShotReq,
) -> Result<Value, String> {
    let ppp = ctx.pixels_per_point();
    let (full_w, full_h) = (image.size[0], image.size[1]);
    capture::check([full_w as u32, full_h as u32], req.scale, req.crop, ppp, capture::available())?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(image.pixels.len() * 4)
        .map_err(|_| "截图内存不足，请缩小窗口后重试".to_owned())?;
    for px in &image.pixels {
        rgba.extend_from_slice(&[px.r(), px.g(), px.b(), px.a()]);
    }
    let mut img = image::RgbaImage::from_raw(full_w as u32, full_h as u32, rgba)
        .ok_or_else(|| "截图缓冲尺寸不匹配".to_string())?;
    // 裁剪按 points 给出，乘缩放系数换到像素坐标；越界直接报错，不静默截断。
    if let Some([x, y, w, h]) = req.crop {
        let (x0, y0) = ((x * ppp).round().max(0.0) as u32, (y * ppp).round().max(0.0) as u32);
        let (cw, ch) = ((w * ppp).round() as u32, (h * ppp).round() as u32);
        if cw == 0 || ch == 0 || x0 + cw > full_w as u32 || y0 + ch > full_h as u32 {
            return Err(format!(
                "裁剪区域越界：crop=({x},{y},{w},{h}) 像素={x0},{y0},{cw},{ch} 整图={full_w}x{full_h}"
            ));
        }
        img = image::imageops::crop_imm(&img, x0, y0, cw, ch).to_image();
    }
    if req.scale > 0.0 && (req.scale - 1.0).abs() > f32::EPSILON {
        let nw = ((img.width() as f32 * req.scale).round() as u32).max(1);
        let nh = ((img.height() as f32 * req.scale).round() as u32).max(1);
        img = image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Nearest);
    }
    let path = std::path::Path::new(&req.path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建截图目录失败：{e}"))?;
    }
    img.save(path).map_err(|e| format!("写入截图失败：{e}"))?;
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let digest = crate::validation::sha256(path).map_err(|e| format!("计算截图校验和失败：{e}"))?;
    Ok(json!({
        "path": path.display().to_string(),
        "px": [img.width(), img.height()],
        "bytes": bytes,
        "sha256": digest,
    }))
}

fn snapshot(ctx: &egui::Context, view: &str, alive: bool, busy: bool, collapsed: bool) -> Value {
    let size = ctx.screen_rect().size();
    let (minimized, maximized, focused) = ctx.input(|i| (i.viewport().minimized, i.viewport().maximized, i.focused));
    BUF.with(|buf| {
        let b = buf.borrow();
        let nodes: Vec<Value> = b
            .nodes
            .iter()
            .map(|n| {
                json!({
                    "id": n.id,
                    "role": n.role,
                    "label": n.label,
                    "rect": n.rect,
                    "enabled": n.enabled,
                    "focused": n.focused,
                    "value": n.value,
                })
            })
            .collect();
        json!({
            "frame": b.frame,
            "view": view,
            "alive": alive,
            // 运行状态与布局无关：收起、切换页签后输入栏和停止按钮都不在节点树中。
            "busy": busy,
            "collapsed": collapsed,
            "window": {"w": size.x, "h": size.y, "scale": ctx.pixels_per_point(),
                "minimized":minimized, "maximized":maximized, "focused":focused,
                "layout_suspended":crate::ui::layout_suspended(ctx)},
            "duplicate_ids": b.dup,
            "nodes": nodes,
            "mock_llm": mock_base_url(),
            "mock_model": MOCK.lock().unwrap().as_ref().map(|m| m.model.clone()),
        })
    })
}

/// 上一帧节点（raw_input_hook 在 frame_begin 之前执行，此时 BUF 仍是上一帧）。
fn last_nodes() -> Vec<Node> {
    BUF.with(|b| b.borrow().nodes.clone())
}

fn find(id: &str) -> Option<Node> {
    last_nodes().into_iter().find(|n| n.id == id)
}

/// 提交一条工具请求；MCP 线程阻塞等待回执。
pub fn submit(tool: &str, args: Value) -> mpsc::Receiver<Result<Value, String>> {
    let (tx, rx) = mpsc::channel();
    QUEUE.lock().unwrap().push(Req {
        tool: tool.to_string(),
        args,
        reply: tx,
    });
    if let Some(ctx) = UI_CTX.get() {
        ctx.request_repaint();
    }
    rx
}

/// 由 App::raw_input_hook 调用：把排队命令转换成 RawInput 事件。
pub fn raw_input_hook(ctx: &egui::Context, raw: &mut egui::RawInput) {
    if !active() {
        return;
    }
    // 测试桩把窗口视为已聚焦：egui 在 RawInput.focused=false 时会清除
    // 键盘焦点，后台窗口因此永远无法向 TextEdit 输入文本。
    raw.focused = true;
    let queued: Vec<Req> = {
        let mut q = QUEUE.lock().unwrap();
        std::mem::take(&mut *q)
    };
    for req in queued {
        match req.tool.as_str() {
            "harness_state" => STATES.with(|s| s.borrow_mut().push(req)),
            "harness_wait" => {
                let frames = req
                    .args
                    .get("frames")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1)
                    .clamp(1, 600) as u32;
                WAITS.with(|w| w.borrow_mut().push((frames, req)));
            }
            "harness_screenshot" => {
                let path = req
                    .args
                    .get("path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if path.is_empty() {
                    let _ = req.reply.send(Err("缺少 path 参数".into()));
                    continue;
                }
                let scale = req.args.get("scale").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
                let crop = req.args.get("crop").and_then(|v| v.as_array()).and_then(|a| {
                    (a.len() == 4).then(|| {
                        [
                            a[0].as_f64().unwrap_or(0.0) as f32,
                            a[1].as_f64().unwrap_or(0.0) as f32,
                            a[2].as_f64().unwrap_or(0.0) as f32,
                            a[3].as_f64().unwrap_or(0.0) as f32,
                        ]
                    })
                });
                SHOT.with(|s| {
                    *s.borrow_mut() = Some(ShotReq {
                        path,
                        scale,
                        crop,
                        reply: req.reply,
                    })
                });
                SHOT_SENT.with(|s| s.set(false));
                ctx.request_repaint();
            }
            "harness_click" => handle_click(ctx, raw, req),
            "harness_wheel" => handle_wheel(raw, req),
            "harness_type" => handle_type(raw, req),
            "harness_key" => handle_key(raw, req),
            "harness_resize" => handle_resize(ctx, req),
            other => {
                let _ = req.reply.send(Err(format!("未知工具：{other}")));
            }
        }
    }
}

fn guard_destructive(id: &str, reply: &mpsc::Sender<Result<Value, String>>) -> bool {
    if allow_destructive() {
        return true;
    }
    // 破坏性控件按 ID 关键词拦截，避免测试脚本误触停止/删除/清空。
    let lower = id.to_ascii_lowercase();
    let hit = ["delete", "remove", "clear", "stop", "cancel", "reset", "resolve"]
        .iter()
        .any(|k| lower.contains(k));
    if hit {
        let _ = reply.send(Err(format!(
            "拒绝点击破坏性控件 {id}：需要 --allow-destructive 显式授权"
        )));
        return false;
    }
    true
}

fn resolve_target(args: &Value) -> Result<(egui::Pos2, Option<String>), String> {
    if let Some(id) = args.get("id").and_then(|v| v.as_str()) {
        let node = find(id).ok_or_else(|| format!("未找到控件 {id}；先调用 harness_state 查看当前页可用 ID"))?;
        if !node.enabled {
            return Err(format!("控件 {id} 当前不可用（disabled）"));
        }
        let rect = egui::Rect::from_min_size(
            egui::pos2(node.rect[0], node.rect[1]),
            egui::vec2(node.rect[2], node.rect[3]),
        );
        return Ok((rect.center(), Some(id.to_string())));
    }
    let x = args.get("x").and_then(|v| v.as_f64()).ok_or("缺少 id 或 x,y")?;
    let y = args.get("y").and_then(|v| v.as_f64()).ok_or("缺少 id 或 x,y")?;
    Ok((egui::pos2(x as f32, y as f32), None))
}

fn handle_click(ctx: &egui::Context, raw: &mut egui::RawInput, req: Req) {
    let target = match resolve_target(&req.args) {
        Ok(v) => v,
        Err(e) => {
            let _ = req.reply.send(Err(e));
            return;
        }
    };
    if let Some(id) = &target.1 {
        if !guard_destructive(id, &req.reply) {
            return;
        }
        // 点击输入框时主动请求键盘焦点：后台窗口的指针事件不足以
        // 让 TextEdit 进入编辑态，自动化输入会卡在「未聚焦」。
        if let Some(node) = find(id) {
            if node.role == "input" {
                ctx.memory_mut(|m| m.request_focus(node.egui_id));
            }
        }
    }
    let button = match req.args.get("button").and_then(|v| v.as_str()).unwrap_or("left") {
        "left" => egui::PointerButton::Primary,
        "right" => egui::PointerButton::Secondary,
        "middle" => egui::PointerButton::Middle,
        other => {
            let _ = req.reply.send(Err(format!("button 只支持 left/right/middle，收到 {other}")));
            return;
        }
    };
    let count = req.args.get("count").and_then(|v| v.as_u64()).unwrap_or(1).clamp(1, 3);
    raw.events.push(egui::Event::PointerMoved(target.0));
    for _ in 0..count {
        raw.events.push(egui::Event::PointerButton {
            pos: target.0,
            button,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });
        raw.events.push(egui::Event::PointerButton {
            pos: target.0,
            button,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        });
    }
    ctx.request_repaint();
    let _ = req.reply.send(Ok(json!({
        "ok": true,
        "hit_id": target.1,
        "pos": [target.0.x, target.0.y],
        "count": count,
    })));
}

fn handle_wheel(raw: &mut egui::RawInput, req: Req) {
    let target = match resolve_target(&req.args) {
        Ok(v) => v,
        Err(e) => {
            let _ = req.reply.send(Err(e));
            return;
        }
    };
    let dx = req.args.get("dx").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    let dy = req.args.get("dy").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    if dx == 0.0 && dy == 0.0 {
        let _ = req.reply.send(Err("dx 与 dy 不能同时为 0".into()));
        return;
    }
    raw.events.push(egui::Event::PointerMoved(target.0));
    raw.events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(dx, dy),
        modifiers: egui::Modifiers::default(),
    });
    let _ = req.reply.send(Ok(json!({
        "ok": true,
        "hit_id": target.1,
        "pos": [target.0.x, target.0.y],
        "delta": [dx, dy],
    })));
}

fn handle_type(raw: &mut egui::RawInput, req: Req) {
    let id = match req.args.get("id").and_then(|v| v.as_str()) {
        Some(v) => v.to_string(),
        None => {
            let _ = req.reply.send(Err("缺少 id".into()));
            return;
        }
    };
    let text = match req.args.get("text").and_then(|v| v.as_str()) {
        Some(v) => v.to_string(),
        None => {
            let _ = req.reply.send(Err("缺少 text".into()));
            return;
        }
    };
    let Some(node) = find(&id) else {
        let _ = req.reply.send(Err(format!("未找到输入控件 {id}")));
        return;
    };
    if !node.focused {
        // 不猜焦点：明确要求先点击目标输入框。
        let _ = req.reply.send(Err(format!(
            "输入控件 {id} 未聚焦：先调用 harness_click(id={id})，再调用 harness_type"
        )));
        return;
    }
    raw.events.push(egui::Event::Text(text.clone()));
    let _ = req.reply.send(Ok(json!({"ok": true, "id": id, "chars": text.chars().count()})));
}

fn handle_key(raw: &mut egui::RawInput, req: Req) {
    let key_name = req.args.get("key").and_then(|v| v.as_str()).unwrap_or("");
    let key = match key_name {
        "enter" | "Enter" => egui::Key::Enter,
        "escape" | "Escape" => egui::Key::Escape,
        "tab" | "Tab" => egui::Key::Tab,
        "backspace" | "Backspace" => egui::Key::Backspace,
        "delete" | "Delete" => egui::Key::Delete,
        "space" | "Space" => egui::Key::Space,
        "arrowup" | "ArrowUp" => egui::Key::ArrowUp,
        "arrowdown" | "ArrowDown" => egui::Key::ArrowDown,
        "a" => egui::Key::A,
        "c" => egui::Key::C,
        "v" => egui::Key::V,
        "z" => egui::Key::Z,
        other => {
            let _ = req
                .reply
                .send(Err(format!("暂不支持的按键 {other}；可扩展 harness::handle_key")));
            return;
        }
    };
    let mut modifiers = egui::Modifiers::default();
    if let Some(list) = req.args.get("modifiers").and_then(|v| v.as_array()) {
        for m in list.iter().filter_map(|v| v.as_str()) {
            match m {
                "ctrl" | "Ctrl" => modifiers.ctrl = true,
                "shift" | "Shift" => modifiers.shift = true,
                "alt" | "Alt" => modifiers.alt = true,
                "cmd" | "Cmd" => modifiers.command = true,
                other => {
                    let _ = req.reply.send(Err(format!("未知修饰键 {other}")));
                    return;
                }
            }
        }
    }
    raw.events.push(egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    });
    raw.events.push(egui::Event::Key {
        key,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers,
    });
    let _ = req.reply.send(Ok(json!({"ok": true, "key": key_name})));
}

fn handle_resize(ctx: &egui::Context, req: Req) {
    let w = req.args.get("w").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    let h = req.args.get("h").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    if w < 320.0 || h < 200.0 {
        let _ = req.reply.send(Err(format!("尺寸过小：{w}x{h}，最小 320x200")));
        return;
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h)));
    ctx.request_repaint();
    let _ = req.reply.send(Ok(json!({"ok": true, "requested": [w, h]})));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str) -> Node {
        Node {
            id: id.into(),
            role: "button",
            label: id.into(),
            rect: [0.0, 0.0, 10.0, 10.0],
            enabled: true,
            focused: false,
            value: None,
            egui_id: egui::Id::new(id),
        }
    }

    #[test]
    fn busy_is_independent_of_window_and_composer_visibility() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            for (view, busy, collapsed) in [
                ("chat", true, true), ("settings", true, false), ("chat", false, true),
            ] {
                let state = snapshot(ctx, view, true, busy, collapsed);
                assert_eq!(state["busy"], busy);
                assert_eq!(state["collapsed"], collapsed);
                assert!(state["nodes"].as_array().unwrap().is_empty());
            }
        });
    }

    /// 同帧重复 ID 只报告一次，且不影响节点本身保留。
    #[test]
    fn duplicate_ids_are_reported_once_per_frame() {
        let mut buf = FrameBuf::new();
        buf.push(node("h:chat.send"));
        buf.push(node("h:chat.send"));
        buf.push(node("h:chat.send"));
        buf.push(node("h:chat.stop"));
        assert_eq!(buf.dup, vec!["h:chat.send".to_string()]);
        assert_eq!(buf.nodes.len(), 4);
    }

    /// 每帧开始时清空注册表，避免跨帧累积造成假重复。
    #[test]
    fn frame_reset_clears_previous_registry() {
        let mut buf = FrameBuf::new();
        buf.push(node("h:a"));
        buf.push(node("h:a"));
        buf.reset();
        assert!(buf.nodes.is_empty());
        assert!(buf.dup.is_empty());
        assert_eq!(buf.frame, 1);
    }

    /// 找不到 ID 时给出可操作的错误，而不是点到坐标 (0,0)。
    #[test]
    fn unknown_target_is_rejected_with_hint() {
        let err = resolve_target(&json!({"id": "h:missing"})).unwrap_err();
        assert!(err.contains("harness_state"), "{err}");
        let err = resolve_target(&json!({})).unwrap_err();
        assert!(err.contains("id 或 x,y"), "{err}");
    }

    /// 破坏性控件默认拦截，防止测试脚本误触停止/删除。
    #[test]
    fn destructive_controls_require_explicit_flag() {
        let (tx, rx) = mpsc::channel();
        assert!(!guard_destructive("h:chat.composer.stop", &tx));
        assert!(rx.recv().unwrap().is_err());
        let (tx, rx) = mpsc::channel();
        assert!(guard_destructive("h:chat.composer.send", &tx));
        assert!(rx.try_recv().is_err());
    }

    /// Mock LLM 的 SSE 契约必须与 openai.rs 的解析一致：data: 行 + [DONE]。
    #[test]
    fn mock_llm_streams_openai_compatible_chunks() {
        mock::set_scenario("text");
        let base = mock::start_llm().unwrap();
        let body = json!({
            "model": "harness",
            "stream": true,
            "messages": [{"role": "user", "content": "你好"}]
        });
        let text = reqwest::blocking::Client::new()
            .post(format!("{base}/chat/completions"))
            .json(&body)
            .send()
            .unwrap()
            .text()
            .unwrap();
        assert!(text.contains("测试桩回放"), "{text}");
        assert!(text.contains("data: [DONE]"), "{text}");
        assert!(text.contains("\"choices\""), "{text}");
    }

    /// 假宿主至少暴露真实调用路径里用到的工具名。
    #[test]
    fn fake_host_lists_expected_tools() {
        let names: Vec<String> = mock::fake_tools()
            .iter()
            .filter_map(|tool| tool.get("name").and_then(|v| v.as_str()).map(str::to_string))
            .collect();
        for required in ["run_qfx_python", "get_case_info", "run_solver", "get_solver_status"] {
            assert!(names.iter().any(|n| n == required), "缺少 {required}");
        }
    }
}
