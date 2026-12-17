//! 仅 Windows 设置页可发起的交互式管理员终端。没有模型工具、脚本参数或持久授权。
use super::{App, View};
use crate::harness;
use eframe::egui;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;
use windows_sys::Win32::{
    Foundation::ERROR_CANCELLED,
    System::{
        Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE},
        SystemInformation::GetSystemDirectoryW,
    },
    UI::{
        Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

// 只启动系统自带的交互式终端，不传入用户文本、模型命令、脚本文件或案例路径。
const FLAGS: &str = "-NoLogo -NoProfile";

#[derive(Default)]
pub(super) struct Session {
    review: Option<PathBuf>,
    pending: Option<Receiver<Result<bool, String>>>,
}

impl Session {
    /// 确认动作本身也检查测试桩和忙状态，防止过期弹窗或重复点击发起第二次请求。
    fn take_request(&mut self, busy: bool, automated: bool) -> Option<PathBuf> {
        let reviewed = self.review.take()?;
        (!busy && !automated && self.pending.is_none()).then_some(reviewed)
    }
}

fn system_shell() -> Result<PathBuf, String> {
    let mut buf = vec![0u16; 32768];
    // SAFETY: 传入可写 UTF-16 缓冲区及其真实容量，且只使用 API 返回的有效范围。
    let size = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if size == 0 || size >= buf.len() {
        return Err("无法定位 Windows 系统目录。".into());
    }
    let file = PathBuf::from(std::ffi::OsString::from_wide(&buf[..size]))
        .join(r"WindowsPowerShell\v1.0\powershell.exe");
    if !file.is_file() {
        return Err("未找到系统自带的 Windows PowerShell。".into());
    }
    Ok(file)
}

fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

/// 只调用 Windows 标准授权界面，不保存凭据或进程句柄。false 表示用户取消。
fn request_window(reviewed: &Path) -> Result<bool, String> {
    let executable = system_shell()?;
    if executable != reviewed || harness::active() {
        return Err("启动条件已变化，请重新确认。".into());
    }
    let verb = wide(std::ffi::OsStr::new("runas"));
    let file = wide(executable.as_os_str());
    let args = wide(std::ffi::OsStr::new(FLAGS));
    let directory = wide(executable.parent().ok_or("系统路径无效")?.as_os_str());
    // SAFETY: 仅在此专用线程初始化并配对释放 COM。所有字符串在同步调用返回前保持有效。
    unsafe {
        let mode = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
        let hr = CoInitializeEx(std::ptr::null(), mode);
        if hr < 0 {
            return Err(format!("Windows 初始化失败：0x{hr:08X}"));
        }
        let mut op: SHELLEXECUTEINFOW = std::mem::zeroed();
        op.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        op.fMask = SEE_MASK_NOASYNC;
        op.lpVerb = verb.as_ptr();
        op.lpFile = file.as_ptr();
        op.lpParameters = args.as_ptr();
        op.lpDirectory = directory.as_ptr();
        op.nShow = SW_SHOWNORMAL;
        let result = if ShellExecuteExW(&mut op) != 0 {
            Ok(true)
        } else {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_CANCELLED as i32) {
                Ok(false)
            } else {
                Err(format!("管理员 PowerShell 启动失败：{err}"))
            }
        };
        CoUninitialize();
        result
    }
}

impl App {
    pub(super) fn admin_shell_button(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        let pending = self.admin_shell.pending.is_some();
        let label = if pending {
            "等待 Windows 授权…"
        } else {
            "打开管理员 PowerShell"
        };
        let btn = ui.add_enabled(!pending && !self.busy, egui::Button::new(label));
        harness::on(
            "h:settings.admin.review",
            harness::Role::Button,
            &btn,
            label,
        );
        if btn.clicked() {
            match system_shell() {
                Ok(path) => self.admin_shell.review = Some(path),
                Err(e) => self.toast(e, true),
            }
        }
        ui.label(
            egui::RichText::new("仅新窗口具有管理员权限。命令由你手动输入，关闭窗口即结束。")
                .size(10.0)
                .color(self.pal.muted),
        );
    }

    pub(super) fn admin_shell_confirmation(&mut self, ctx: &egui::Context) {
        let Some(path) = self.admin_shell.review.as_ref() else {
            return;
        };
        let automated = harness::active();
        let mut cancel = false;
        let mut confirm = false;
        let modal = egui::Modal::new(egui::Id::new("admin-terminal-review")).show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 66.0).clamp(240.0, 410.0));
            ui.heading("本次打开管理员终端？");
            ui.label(
                "Windows 将按系统策略请求授权。Agent 不接管终端，不会自动执行命令或记住授权。",
            );
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!("\"{}\" {FLAGS}", path.display())).monospace(),
                )
                .wrap(),
            );
            if automated {
                ui.label("测试模式不允许请求管理员权限。");
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let back = ui.button("取消");
                harness::on(
                    "h:settings.admin.dismiss",
                    harness::Role::Button,
                    &back,
                    "取消",
                );
                cancel = back.clicked();
                let start = ui.add_enabled(
                    !automated && !self.busy,
                    egui::Button::new("向 Windows 申请"),
                );
                harness::on(
                    "h:settings.admin.confirm",
                    harness::Role::Button,
                    &start,
                    "向 Windows 申请",
                );
                confirm = start.clicked();
            });
        });
        if cancel || modal.should_close() {
            self.admin_shell.review = None;
        } else if confirm {
            let Some(path) = self.admin_shell.take_request(self.busy, automated) else {
                return;
            };
            let (tx, rx) = mpsc::channel();
            // 在独立线程等待 UAC，不阻塞界面事件循环，也不启用命令执行工具。
            match std::thread::Builder::new()
                .name("admin-terminal".into())
                .spawn(move || {
                    let _ = tx.send(request_window(&path));
                }) {
                Ok(_) => {
                    self.admin_shell.pending = Some(rx);
                    ctx.request_repaint();
                }
                Err(e) => self.toast(format!("无法发起 Windows 授权：{e}"), true),
            }
        }
    }

    pub(super) fn poll_admin_shell(&mut self, ctx: &egui::Context) {
        if self.view != View::Settings || self.collapsed || self.busy {
            self.admin_shell.review = None;
        }
        let Some(rx) = self.admin_shell.pending.as_ref() else {
            return;
        };
        let result = rx.try_recv();
        if matches!(result, Err(TryRecvError::Empty)) {
            ctx.request_repaint_after(Duration::from_millis(150));
            return;
        }
        self.admin_shell.pending = None;
        match result {
            Ok(Ok(true)) => self.toast("已请求打开独立的管理员 PowerShell。".into(), false),
            Ok(Ok(false)) => self.toast("已取消本次管理员授权。".into(), false),
            Ok(Err(e)) => self.toast(e, true),
            Err(_) => self.toast("授权线程已结束，未收到启动结果。".into(), true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_confirmation_is_consumed_and_never_replayed() {
        let path = PathBuf::from("synthetic");
        let mut state = Session::default();
        assert!(state.take_request(false, false).is_none());
        for (busy, automated) in [(true, false), (false, true)] {
            state.review = Some(path.clone());
            assert!(state.take_request(busy, automated).is_none());
            assert!(state.take_request(false, false).is_none());
        }
        state.review = Some(path.clone());
        assert_eq!(state.take_request(false, false), Some(path.clone()));
        assert!(state.take_request(false, false).is_none());
        state.pending = Some(mpsc::channel().1);
        state.review = Some(path);
        assert!(state.take_request(false, false).is_none());
    }

    #[test]
    fn shell_uses_only_os_directory_and_no_script() {
        let path = system_shell().unwrap();
        assert!(path.is_absolute());
        assert!(path.ends_with(r"WindowsPowerShell\v1.0\powershell.exe"));
        assert_eq!(FLAGS, "-NoLogo -NoProfile");
    }
}
