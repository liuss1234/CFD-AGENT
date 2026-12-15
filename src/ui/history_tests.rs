//! 真实 egui 绘制与输入事件验证历史卡片、确认窗口及会话失效，不触碰用户案例。
use super::tests::{context, fixture};
use super::*;

struct Workspace {
    root: PathBuf,
    base: PathBuf,
}
impl Workspace {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "qflux-ui-history-{}",
            crate::run_store::unique_id()
        ));
        let base = root.join("workspace");
        std::fs::create_dir_all(&base).unwrap();
        Self { root, base }
    }
    fn case(&self, name: &str, updated: &str) -> crate::store::HistoryItem {
        let directory = self.base.join(name);
        std::fs::create_dir_all(directory.join("04_results")).unwrap();
        std::fs::write(
            directory.join("04_results/field.dat"),
            "synthetic history fixture",
        )
        .unwrap();
        crate::store::append_session(
            &directory,
            &serde_json::json!({"role":"user","text":"查看历史案例"}),
        );
        std::fs::write(
            directory.join("00_agent/case_state.json"),
            serde_json::json!({"updated_at":updated,"stage_label":"求解计算"}).to_string(),
        )
        .unwrap();
        crate::store::scan_cases(self.base.to_str().unwrap())
            .into_iter()
            .find(|item| item.dir == directory)
            .unwrap()
    }
    fn attach(&self, app: &mut App) {
        app.cfg.workspace = self.base.to_string_lossy().into();
        app.view = View::History;
        app.refresh_history();
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        if let (Ok(root), Ok(temp)) = (
            self.root.canonicalize(),
            std::env::temp_dir().canonicalize(),
        ) {
            if root.parent() == Some(temp.as_path())
                && root
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("qflux-ui-history-"))
            {
                let _ = std::fs::remove_dir_all(root);
            }
        }
    }
}

fn render(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    let output = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(440.0, 600.0),
            )),
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                app.history_ui(ui);
            });
            app.history_delete_dialog(ctx);
        },
    );
    fn collect(shape: egui::Shape, result: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(text) => result.push((
                text.galley.job.text.clone(),
                egui::Rect::from_min_size(text.pos, text.galley.size()),
            )),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, result)
                }
            }
            _ => {}
        }
    }
    let mut labels = Vec::new();
    for shape in output.shapes {
        collect(shape.shape, &mut labels);
    }
    labels
}
fn button(labels: &[(String, egui::Rect)], name: &str) -> egui::Rect {
    labels
        .iter()
        .find(|(label, _)| label == name)
        .unwrap_or_else(|| panic!("未显示按钮 {name}"))
        .1
}
fn click(app: &mut App, ctx: &egui::Context, point: egui::Pos2) {
    for pressed in [true, false] {
        render(
            app,
            ctx,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ],
        );
    }
}
fn finish_job(app: &mut App, commands: &Receiver<AgentCmd>) {
    match commands.recv_timeout(Duration::from_secs(2)).unwrap() {
        AgentCmd::ManageHistory {
            target,
            action,
            reply,
        } => {
            let result =
                crate::case_history::apply(&target, action).map_err(|error| format!("{error:#}"));
            assert!(result.is_ok(), "案例管理操作失败：{result:?}");
            reply
                .send(crate::case_history::Reply {
                    result,
                    detached: false,
                })
                .unwrap();
            app.poll_history_job();
        }
        _ => panic!("收到非案例管理命令"),
    }
}

#[test]
fn row_buttons_are_bottom_right_and_delete_requires_confirmation() {
    let workspace = Workspace::new();
    let item = workspace.case("20261122-1600_中文案例", "2026-11-22 16:00:00");
    let (mut app, commands, _) = fixture();
    workspace.attach(&mut app);
    let ctx = context();
    render(&mut app, &ctx, vec![]);
    let labels = render(&mut app, &ctx, vec![]);
    let delete = button(&labels, "删除");
    let archive = button(&labels, "归档");
    let title = button(&labels, "中文案例");
    assert!(delete.center().y > title.bottom() && delete.right() > archive.right());
    assert!(delete.right() <= 440.0 && delete.bottom() < 600.0);
    click(&mut app, &ctx, delete.center());
    assert!(app.history_delete_confirm.is_some());
    assert!(app.history_open.is_none(), "点击删除不能同时打开详情");
    assert!(commands.try_recv().is_err() && item.dir.is_dir());
    let labels = render(&mut app, &ctx, vec![]);
    for name in ["永久删除", "取消"] {
        let rect = button(&labels, name);
        assert!(rect.left() >= 0.0 && rect.right() <= 440.0 && rect.bottom() <= 600.0);
    }
    click(&mut app, &ctx, button(&labels, "取消").center());
    assert!(
        app.history_delete_confirm.is_none() && item.dir.is_dir() && commands.try_recv().is_err()
    );
}

#[test]
fn empty_history_can_switch_to_archive_and_restore_the_case() {
    let workspace = Workspace::new();
    let item = workspace.case("archive", "2026-11-22 16:00:00");
    let (mut app, commands, _) = fixture();
    workspace.attach(&mut app);
    let ctx = context();
    app.request_history_action(&item, HistoryAction::Archive);
    finish_job(&mut app, &commands);
    assert!(app.history.is_empty() && item.dir.join("04_results/field.dat").is_file());
    render(&mut app, &ctx, vec![]);
    let labels = render(&mut app, &ctx, vec![]);
    click(&mut app, &ctx, button(&labels, "已归档").center());
    assert!(app.history_archived && app.history.len() == 1);
    let labels = render(&mut app, &ctx, vec![]);
    click(&mut app, &ctx, button(&labels, "恢复").center());
    assert!(app.history_open.is_none());
    finish_job(&mut app, &commands);
    assert!(app.history.is_empty());
    let labels = render(&mut app, &ctx, vec![]);
    click(&mut app, &ctx, button(&labels, "历史案例").center());
    assert!(!app.history_archived && app.history.len() == 1);
}

#[test]
fn deleting_active_case_detaches_context_and_keeps_queued_work_paused() {
    let workspace = Workspace::new();
    let item = workspace.case("active", "2026-11-22 16:00:00");
    let (mut app, commands, _) = fixture();
    workspace.attach(&mut app);
    let ctx = context();
    app.case_dir = Some(item.dir.clone());
    app.bubbles.push(Bubble::Assistant {
        text: "旧案例上下文".into(),
        process: false,
    });
    app.busy = true;
    app.send_text("稍后继续旧案例".into(), vec![]);
    app.busy = false;
    app.request_history_action(&item, HistoryAction::Delete);
    render(&mut app, &ctx, vec![]);
    let labels = render(&mut app, &ctx, vec![]);
    click(&mut app, &ctx, button(&labels, "永久删除").center());
    finish_job(&mut app, &commands);
    assert!(!item.dir.exists() && app.case_dir.is_none() && app.bubbles.is_empty());
    assert!(app.queue_paused && app.pending.len() == 1);
    app.dispatch_pending();
    assert!(commands.try_recv().is_err());
}

#[test]
fn running_tasks_block_case_operations_and_startup_skips_archived_cases() {
    let workspace = Workspace::new();
    let newest = workspace.case("a-newest", "2026-11-22 18:00:00");
    let old = workspace.case("z-older", "2026-11-22 10:00:00");
    let (mut app, commands, _) = fixture();
    workspace.attach(&mut app);
    app.busy = true;
    app.request_history_action(&newest, HistoryAction::Archive);
    app.request_history_action(&newest, HistoryAction::Delete);
    assert!(
        commands.try_recv().is_err()
            && app.history_delete_confirm.is_none()
            && app.history_job.is_none()
    );
    app.busy = false;
    app.restore_last_case();
    assert!(
        matches!(commands.try_recv().unwrap(),AgentCmd::Resume{case_dir,..} if std::path::Path::new(&case_dir)==newest.dir)
    );
    crate::case_history::archive(
        &crate::case_history::Target::capture(&app.cfg.workspace, &newest).unwrap(),
        true,
    )
    .unwrap();
    app.restore_last_case();
    assert!(
        matches!(commands.try_recv().unwrap(),AgentCmd::Resume{case_dir,..} if std::path::Path::new(&case_dir)==old.dir)
    );
}

#[test]
fn agent_serializes_resume_and_delete_and_does_not_recreate_deleted_cases() {
    let workspace = Workspace::new();
    let item = workspace.case("actor", "2026-11-22 16:00:00");
    let mut cfg = Config::default();
    cfg.workspace = workspace.base.to_string_lossy().into();
    let (target_tx, events, _) = crate::agent::spawn(cfg.clone());
    let resume = || AgentCmd::Resume {
        case_dir: item.dir.to_string_lossy().into(),
        session: item
            .dir
            .join("00_agent/session.jsonl")
            .to_string_lossy()
            .into(),
    };
    target_tx.send(resume()).unwrap();
    let (reply_tx, reply_rx) = std::sync::mpsc::channel();
    target_tx
        .send(AgentCmd::ManageHistory {
            target: crate::case_history::Target::capture(&cfg.workspace, &item).unwrap(),
            action: HistoryAction::Delete,
            reply: reply_tx,
        })
        .unwrap();
    let reply = reply_rx.recv_timeout(Duration::from_secs(4)).unwrap();
    assert!(reply.result.is_ok() && reply.detached);
    assert!(!item.dir.exists());
    target_tx.send(resume()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            AgentEv::Error(error) if error.contains("无法恢复") => break,
            _ => {}
        }
    }
    assert!(!item.dir.exists(), "陈旧恢复请求不能重新创建删除目录");
}

#[test]
#[cfg(windows)]
fn startup_skips_a_partially_deleted_newest_case() {
    use std::os::windows::fs::OpenOptionsExt;
    let workspace = Workspace::new();
    let newest = workspace.case("pending-newest", "2026-11-22 18:00:00");
    let old = workspace.case("healthy-older", "2026-11-22 10:00:00");
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(newest.dir.join("04_results/field.dat"))
        .unwrap();
    let target =
        crate::case_history::Target::capture(workspace.base.to_str().unwrap(), &newest).unwrap();
    assert!(crate::case_history::delete(&target).is_err());
    let (mut app, commands, _) = fixture();
    workspace.attach(&mut app);
    assert!(app.history.iter().any(|item| item.stage == "删除未完成"));
    app.restore_last_case();
    assert!(
        matches!(commands.try_recv().unwrap(), AgentCmd::Resume { case_dir, .. } if std::path::Path::new(&case_dir) == old.dir)
    );
    drop(held);
}

#[test]
fn long_case_names_keep_management_buttons_visible() {
    let workspace = Workspace::new();
    workspace.case(
        &format!("20261122-1600_{}", "very-long-case-name-".repeat(8)),
        "2026-11-22 16:00:00",
    );
    let (mut app, _, _) = fixture();
    workspace.attach(&mut app);
    let ctx = context();
    render(&mut app, &ctx, vec![]);
    let labels = render(&mut app, &ctx, vec![]);
    for name in ["归档", "删除"] {
        let rect = button(&labels, name);
        assert!(
            rect.left() >= 0.0 && rect.right() <= 440.0 && rect.bottom() <= 600.0,
            "{name}: {rect:?}"
        );
    }
}

#[test]
fn history_cards_stay_compact_when_more_than_one_case_is_listed() {
    let workspace = Workspace::new();
    workspace.case("one", "2026-11-22 16:00:00");
    workspace.case("two", "2026-11-22 15:00:00");
    let (mut app, _, _) = fixture();
    workspace.attach(&mut app);
    let ctx = context();
    render(&mut app, &ctx, vec![]);
    let labels = render(&mut app, &ctx, vec![]);
    let first = button(&labels, "one");
    let second = button(&labels, "two");
    assert!(
        second.top() - first.top() < 160.0,
        "卡片不应占满整个列表：{first:?} {second:?}"
    );
    assert!(
        first.left() < 40.0 && second.left() < 40.0,
        "案例标题应与摘要左对齐"
    );
    let deletes: Vec<_> = labels.iter().filter(|(text, _)| text == "删除").collect();
    assert_eq!(deletes.len(), 2);
    assert!(deletes.iter().all(|(_, rect)| rect.bottom() < 580.0));
}

#[test]
#[ignore = "指定 QFLUX_HISTORY_SNAPSHOT_DIR 生成实际 egui 历史页面预览"]
fn history_visual_snapshots() {
    use std::collections::HashMap;
    let output =
        PathBuf::from(std::env::var_os("QFLUX_HISTORY_SNAPSHOT_DIR").expect("需指定截图输出目录"));
    std::fs::create_dir_all(&output).unwrap();
    let workspace = Workspace::new();
    let item = workspace.case("20261122-1600_液冷管路验证", "2026-11-22 16:00:00");
    workspace.case("20261121-1800_风扇网格对比", "2026-11-21 18:00:00");
    let (mut app, _, _) = fixture();
    workspace.attach(&mut app);
    for name in ["history-list", "history-delete-confirm", "history-archived"] {
        let ctx = context();
        let mut textures = HashMap::new();
        let mut final_frame = None;
        if name == "history-delete-confirm" {
            app.history_delete_confirm =
                Some(crate::case_history::Target::capture(&app.cfg.workspace, &item).unwrap());
        }
        if name == "history-archived" {
            app.history_delete_confirm = None;
            crate::case_history::archive(
                &crate::case_history::Target::capture(&app.cfg.workspace, &item).unwrap(),
                true,
            )
            .unwrap();
            app.history_archived = true;
            app.refresh_history();
        }
        for _ in 0..4 {
            let frame = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(560.0, 700.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        app.title_bar(ui, ctx);
                        app.history_ui(ui);
                    });
                    app.history_delete_dialog(ctx);
                },
            );
            for (id, delta) in &frame.textures_delta.set {
                let patch = match &delta.image {
                    egui::ImageData::Color(image) => (**image).clone(),
                    egui::ImageData::Font(font) => egui::ColorImage {
                        size: font.size,
                        pixels: font.srgba_pixels(None).collect(),
                    },
                };
                if let Some([left, top]) = delta.pos {
                    let target: &mut egui::ColorImage = textures.get_mut(id).unwrap();
                    for y in 0..patch.size[1] {
                        for x in 0..patch.size[0] {
                            target.pixels[(top + y) * target.size[0] + left + x] =
                                patch.pixels[y * patch.size[0] + x];
                        }
                    }
                } else {
                    textures.insert(*id, patch);
                }
            }
            final_frame = Some(frame);
        }
        super::snapshot::save_frame(
            &ctx,
            final_frame.unwrap(),
            &textures,
            [560, 700],
            Palette::QFLUX.bg,
            &output.join(format!("{name}.png")),
        );
    }
}
