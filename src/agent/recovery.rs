//! 案例恢复与门禁状态持久化。
use super::*;

impl Agent {
    pub(super) fn resume(&mut self, case_dir: String, session: String) {
        let case = Path::new(&case_dir);
        let available = crate::case_history::plain_directory(&case.join(store::DIR_AGENT))
            && case
                .parent()
                .and_then(|root| crate::case_history::load(root).ok())
                .is_some_and(|catalog| {
                    !catalog.is_archived(case) && catalog.pending_item(case).is_none()
                });
        if !available {
            let _ = self.ev.send(AgentEv::Error(
                "无法恢复：案例已移除、已归档或删除未完成，请刷新列表。".into(),
            ));
            self.publish_progress();
            return;
        }
        // 切到历史案例：恢复工作流状态，再把过往问答载入上下文
        self.wf.reset(case_dir.clone());
        store::load_state_into(&mut self.wf, Path::new(&case_dir));
        let level = crate::reuse::restore(&self.cfg, case, &mut self.wf);
        let _ = self
            .ev
            .send(AgentEv::Toast(format!("案例复用判定：{}", level.label())));
        // 恢复时将旧版本漏记的后处理阶段同步回状态文件。
        if let Err(error) = store::write_state(Path::new(&case_dir), &self.wf, None, None) {
            let _ = self
                .ev
                .send(AgentEv::Error(format!("恢复案例状态写入失败：{error}")));
        }
        if let Some(note) = crate::solver_job::summary(case) {
            let _ = self.ev.send(AgentEv::Toast(note));
        }
        self.history.clear();
        self.history.push(Msg::system(prompt::stable(&self.cfg)));
        for m in store::load_session(Path::new(&session)) {
            match m.role.as_str() {
                "user" if !m.text.trim().is_empty() => self.history.push(Msg::user(m.text)),
                "assistant" if !m.text.trim().is_empty() => {
                    self.history.push(Msg::assistant(m.text))
                }
                _ => {}
            }
        }
        normalize_roles(&mut self.history);
        self.trim_history();
        self.refresh_system();
        self.publish_progress();
        let _ = self
            .ev
            .send(AgentEv::Stage(self.wf.stage.label().to_string()));
        let _ = self
            .ev
            .send(AgentEv::Toast("已载入历史对话，可继续提问".into()));
    }

    /// 门禁放行/拒绝不经过工具执行路径，需单独把步骤与状态落盘，
    /// 保证界面、历史案例与后续恢复都能看到门禁依据。
    pub(super) fn persist_case_state(&self) {
        let case = self.wf.case_dir.trim();
        if case.is_empty() {
            return;
        }
        if let Err(error) = store::write_state(Path::new(case), &self.wf, None, None) {
            let _ = self
                .ev
                .send(AgentEv::Error(format!("案例状态写入失败：{error}")));
        }
    }
}
