//! 非阻塞的原生文件 / 目录选择。
//!
//! 之前直接在 UI 线程调用 `rfd::FileDialog`，对话框打开期间悬浮窗既不能重绘也
//! 不能拖动（Windows 上宿主窗口还会被系统按模态窗口禁用）。这里把对话框放到
//! 后台线程执行，并且不设置 owner（parent），因此系统对话框不再禁用悬浮窗，
//! 选择期间仍可拖动、缩放浮窗；结果通过通道回传给主线程。

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// 选择结果的落点，决定回填到哪个字段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    /// 聊天输入框附件（可多选）
    AttachFiles,
    GeometryExe,
    GeometryGui,
    MeshExe,
    MeshGuiPython,
    GeometryCheck,
    MeshCheck,
    QfluxCheck,
    QfluxRoot,
    /// 临时核查原案例，不改变工作区或对话。
    ReviewCase,
    /// 案例根目录
    Workspace,
}

/// 对话框类型
#[derive(Clone, Copy)]
enum Mode {
    /// 多选文件
    Files,
    /// 单个文件
    File,
    /// 单个目录
    Folder,
}

impl Target {
    fn mode(self) -> Mode {
        match self {
            Target::AttachFiles => Mode::Files,
            Target::QfluxRoot | Target::Workspace | Target::ReviewCase => Mode::Folder,
            _ => Mode::File,
        }
    }
}

/// 一次进行中的选择任务（同一时刻只允许一个对话框）。
pub(super) struct Pending {
    target: Target,
    rx: Receiver<Option<Vec<PathBuf>>>,
}

/// 在后台线程打开系统对话框。
///
/// - 不调用 `set_parent`：对话框不是悬浮窗的模态子窗口，浮窗保持可交互；
/// - `rfd` 的阻塞接口内部会自行初始化 COM，可安全地在工作线程调用。
pub(super) fn start(target: Target) -> Pending {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let dialog = rfd::FileDialog::new();
        let picked = match target.mode() {
            Mode::Files => dialog.pick_files(),
            Mode::File => dialog.pick_file().map(|p| vec![p]),
            Mode::Folder => dialog.pick_folder().map(|p| vec![p]),
        };
        // 主线程已关闭选择状态时接收端可能消失，忽略发送错误即可。
        let _ = tx.send(picked);
    });
    Pending { target, rx }
}

impl Pending {
    pub(super) fn target(&self) -> Target {
        self.target
    }

    /// 每帧轮询：`None` 表示仍在选择，`Some(..)` 表示已结束（`Some(None)` 为用户取消）。
    pub(super) fn poll(&self) -> Option<Option<Vec<PathBuf>>> {
        match self.rx.try_recv() {
            Ok(picked) => Some(picked),
            Err(TryRecvError::Empty) => None,
            // 线程异常退出按“取消”处理，避免选择状态卡死
            Err(TryRecvError::Disconnected) => Some(None),
        }
    }
}
