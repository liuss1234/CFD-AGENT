//! 经验提示卡与可编辑合并预览；只有用户点击保存后才写入已有 Skill。
use super::*;
use crate::experience::{self, Merge, Review, TaskPrompt};

pub(super) struct ExperienceDialog {
    pub source:PathBuf,
    pub target:String,
    pub review:Option<Review>,
    pub selected:Vec<bool>,
    pub error:Option<String>,
    pub generating:bool,
    pub enable_after:bool,
    pub plans:Vec<String>,
}

pub(super) enum ExperienceAction { Generate(PathBuf,String), Skip(TaskPrompt) }

/// 不使用模态弹窗打断下一步，任务卡片只占几行；普通工具调用不会逐条产生此卡。
pub(super) fn draw_prompt(ui:&mut Ui,prompt:&mut TaskPrompt,skills:&[skill::SkillMeta],busy:bool,pal:Palette)->Option<ExperienceAction> {
    if prompt.dismissed{return None;}
    let mut action=None;
    egui::Frame::NONE.fill(pal.card).stroke(Stroke::new(1.0_f32,pal.stroke))
        .corner_radius(8).inner_margin(Margin::symmetric(12,10)).show(ui,|ui|{
            ui.set_width(ui.available_width());
            ui.label(RichText::new(if prompt.saved{"本次经验已整理到 Skill"}else{"是否整理本次任务经验到已有 Skill？"}).size(12.0).strong().color(pal.text));
            ui.add(egui::Label::new(RichText::new(&prompt.goal).size(10.0).color(pal.muted)).truncate()).on_hover_text(&prompt.goal);
            if prompt.saved{return;}
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui|{
                // 同一帧可能有多张提示卡，ID 拼提示自身的业务键
                let prompt_key=id_slug(&prompt.id);
                let target_combo=egui::ComboBox::from_id_salt(("experience-target",&prompt.id))
                    .selected_text(if prompt.target.is_empty(){"选择已有 Skill"}else{&prompt.target})
                    .width((ui.available_width()-150.0).clamp(120.0,300.0)).truncate().show_ui(ui,|ui|{
                        for meta in skills{
                            let choice=ui.selectable_value(&mut prompt.target,meta.name.clone(),&meta.name);
                            crate::harness::on_val(&format!("h:experience.prompt.{prompt_key}.skill_option.{}",id_slug(&meta.name)),crate::harness::Role::Radio,&choice,&meta.name,&meta.name);
                        }
                    });
                let target_text=if prompt.target.is_empty(){"选择已有 Skill".to_string()}else{prompt.target.clone()};
                crate::harness::on_val(&format!("h:experience.prompt.{prompt_key}.target"),crate::harness::Role::Combo,&target_combo.response,"选择已有 Skill",&target_text);
                let generate=ui.add_enabled(!busy && !prompt.target.is_empty(),egui::Button::new("整理经验"));
                crate::harness::on(&format!("h:experience.prompt.{prompt_key}.generate"),crate::harness::Role::Button,&generate,"整理经验");
                if generate.clicked(){
                    action=Some(ExperienceAction::Generate(prompt.evidence.clone(),prompt.target.clone()));
                }
                let skip=ui.add_enabled(!busy,egui::Button::new("本次跳过"));
                crate::harness::on(&format!("h:experience.prompt.{prompt_key}.skip"),crate::harness::Role::Button,&skip,"本次跳过");
                if skip.clicked(){action=Some(ExperienceAction::Skip(prompt.clone()));}
            });
            if skills.is_empty(){ui.label(RichText::new("请先安装目标 Skill；整理不会自动创建独立经验技能。").size(10.0).color(pal.warn));}
        });
    action
}

impl App {
    pub(super) fn restore_experience_prompts(&mut self) {
        let root=self.case_dir.clone().unwrap_or_else(||
            Config::path().parent().unwrap_or(std::path::Path::new(".")).join("task-records"));
        for mut prompt in experience::pending(&root) {
            prompt.target=self.cfg.enabled_skills.iter().find(|name|self.skills.iter().any(|meta|&meta.name==*name))
                .cloned().or_else(||self.skills.first().map(|meta|meta.name.clone())).unwrap_or_default();
            if !self.bubbles.iter().any(|bubble|matches!(bubble,Bubble::Experience(old) if old.id==prompt.id)){
                self.bubbles.push(Bubble::Experience(prompt));
            }
        }
    }
    pub(super) fn experience_action(&mut self,action:ExperienceAction) {
        match action {
            ExperienceAction::Generate(source,target)=>{
                if self.busy || self.history_job.is_some(){return;}
                self.experience_dialog=Some(ExperienceDialog {source:source.clone(),target:target.clone(),review:None,
                    selected:vec![],error:None,generating:true,enable_after:false,plans:vec![]});
                self.experience_generating=Some(source.clone());
                self.cancel.store(false,Ordering::SeqCst);
                self.busy=true;self.stopping=false;self.turn_started=Some(Instant::now());
                self.turn_tools=0;self.turn_failures=0;self.last_event_at=Some(Instant::now());
                if self.cmd_tx.send(AgentCmd::DraftExperience {source,skill:target}).is_err() {
                    self.busy=false;self.experience_generating=None;
                    if let Some(dialog)=self.experience_dialog.as_mut(){dialog.generating=false;dialog.error=Some("执行线程已断开，尚未修改 Skill".into());}
                }
            }
            ExperienceAction::Skip(prompt)=>{
                match experience::decide(&prompt,false) {
                    Ok(())=>for bubble in &mut self.bubbles {
                        if let Bubble::Experience(current)=bubble {
                            if current.id==prompt.id{current.dismissed=true;}
                        }
                    },
                    Err(error)=>self.toast(format!("跳过状态未保存：{error:#}"),true),
                }
            }
        }
    }

    /// 取出局部状态避免与 App 的停止、配置保存等方法发生可变借用冲突。
    pub(super) fn experience_review_dialog(&mut self,ctx:&egui::Context) {
        let Some(mut dialog)=self.experience_dialog.take()else{return;};
        let pal=self.pal;let mut close=false;let mut save=false;let mut retry=false;
        let response=egui::Modal::new(egui::Id::new("experience-review")).show(ctx,|ui|{
            ui.set_width((ctx.screen_rect().width()-64.0).clamp(260.0,640.0));
            ui.heading("整理经验到已有 Skill");
            ui.label(RichText::new(format!("目标：{}",dialog.target)).strong().color(pal.accent));
            ui.add(egui::Label::new("先审阅适用范围和原始证据。新增条目默认勾选；替换旧规则须明确勾选。完整对话和日志不会追加到 Skill 正文。").wrap());
            if let Some(error)=&dialog.error {
                ui.add(egui::Label::new(RichText::new(error).color(pal.err)).wrap());
            }
            if dialog.generating {
                ui.horizontal(|ui|{ui.spinner();ui.label("正在生成少量候选经验，尚未修改 Skill…");});
            }
            if let Some(review)=dialog.review.as_mut() {
                let task=review.evidence.clone();
                ui.add(egui::Label::new(RichText::new(&task.environment_note).size(9.5).color(pal.muted)).wrap());
                ScrollArea::vertical().id_salt("experience-items").max_height((ctx.screen_rect().height()*0.54).max(150.0)).show(ui,|ui|{
                    for index in 0..review.items.len() {
                        let supported=experience::support(&task,&review.items[index]);
                        let merge=review.merge(&review.items[index]);
                        let selectable=supported.is_ok() && !matches!(merge,Merge::Duplicate);
                        if !selectable{dialog.selected[index]=false;}
                        // 条目无稳定标题，用序号 + 首条证据编号作为业务键
                        let item_key=format!("{index}_{}",review.items[index].evidence_ids.first().map(|id|format!("evidence{id}")).unwrap_or_else(||"item".to_string()));
                        egui::Frame::NONE.fill(pal.input_bg).stroke(Stroke::new(1.0_f32,pal.stroke)).corner_radius(6).inner_margin(Margin::same(10)).show(ui,|ui|{
                            ui.horizontal(|ui|{
                                let include=ui.add_enabled(selectable,egui::Checkbox::new(&mut dialog.selected[index],"写入此条"));
                                crate::harness::on_val(&format!("h:experience.review.{item_key}.include"),crate::harness::Role::Toggle,&include,"写入此条",if dialog.selected[index]{"true"}else{"false"});
                                ui.label(RichText::new(review.items[index].kind.label()).size(10.0).color(if selectable{pal.accent}else{pal.warn}));
                            });
                            match &merge {
                                Merge::Add=>{ui.label(RichText::new("新增规则").size(10.0).color(pal.ok));}
                                Merge::Duplicate=>{ui.label(RichText::new("与现有规则重复，将跳过").size(10.0).color(pal.muted));}
                                Merge::Replace(old)=>{
                                    ui.label(RichText::new("更新同环境、同范围的旧规则；勾选后才替换").size(10.0).color(pal.warn));
                                    let old_rule=ui.collapsing("查看原规则",|ui|{ui.add(egui::Label::new(old).wrap().selectable(true));});
                                    crate::harness::on(&format!("h:experience.review.{item_key}.old_rule"),crate::harness::Role::Collapse,&old_rule.header_response,"查看原规则");
                                }
                            }
                            if let Err(error)=supported{ui.add(egui::Label::new(RichText::new(error.to_string()).size(10.0).color(pal.warn)).wrap());}
                            let item=&mut review.items[index];
                            let category_combo=egui::ComboBox::from_id_salt(("experience-category",index)).selected_text(item.category.label()).show_ui(ui,|ui|{
                                for category in [experience::Category::Unresolved,experience::Category::Agent,experience::Category::Parameters,experience::Category::Tool]{
                                    let label=category.label();
                                    let choice=ui.selectable_value(&mut item.category,category,label);
                                    crate::harness::on_val(&format!("h:experience.review.{item_key}.category_option.{}",id_slug(label)),crate::harness::Role::Radio,&choice,label,label);
                                }
                            });
                            crate::harness::on_val(&format!("h:experience.review.{item_key}.category"),crate::harness::Role::Combo,&category_combo.response,"经验类别",&item.category.label());
                            ui.label("标题");
                            let title_input=ui.add(TextEdit::singleline(&mut item.title).desired_width(f32::INFINITY));
                            crate::harness::on_val(&format!("h:experience.review.{item_key}.title"),crate::harness::Role::Input,&title_input,"标题",&item.title);
                            ui.label("适用条件与限制");
                            let scope_input=ui.add(TextEdit::multiline(&mut item.scope).desired_rows(2).desired_width(f32::INFINITY));
                            crate::harness::on_val(&format!("h:experience.review.{item_key}.scope"),crate::harness::Role::Input,&scope_input,"适用条件与限制",&item.scope);
                            ui.label("经验");
                            let lesson_input=ui.add(TextEdit::multiline(&mut item.lesson).desired_rows(2).desired_width(f32::INFINITY));
                            crate::harness::on_val(&format!("h:experience.review.{item_key}.lesson"),crate::harness::Role::Input,&lesson_input,"经验",&item.lesson);
                            ui.label("下次具体怎么做");
                            let action_input=ui.add(TextEdit::multiline(&mut item.action).desired_rows(3).desired_width(f32::INFINITY));
                            crate::harness::on_val(&format!("h:experience.review.{item_key}.action"),crate::harness::Role::Input,&action_input,"下次具体怎么做",&item.action);
                            let evidence_collapse=ui.collapsing(format!("执行证据：{:?}",item.evidence_ids),|ui|{
                                for id in &item.evidence_ids {
                                    if let Some(record)=task.observations.iter().find(|record|record.id==*id) {
                                        ui.label(RichText::new(format!("#{} {} · {}",record.id,record.tool,if record.ok{"成功返回"}else{"失败返回"})).strong());
                                        ui.add(egui::Label::new(&record.result).wrap().selectable(true));
                                    }
                                }
                            });
                            crate::harness::on(&format!("h:experience.review.{item_key}.evidence"),crate::harness::Role::Collapse,&evidence_collapse.header_response,"执行证据");
                        });
                        ui.add_space(6.0);
                    }
                });
                if !self.cfg.enabled_skills.contains(&dialog.target){
                    let enable_after=ui.checkbox(&mut dialog.enable_after,"保存后启用该技能（否则只存档，下次不自动调用）");
                    crate::harness::on_val("h:experience.dialog.enable_after",crate::harness::Role::Toggle,&enable_after,"保存后启用该技能",if dialog.enable_after{"true"}else{"false"});
                }
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui|{
                let save_button=ui.add_enabled(!self.busy && dialog.review.is_some() && dialog.selected.iter().any(|chosen|*chosen),egui::Button::new("合并保存"));
                crate::harness::on("h:experience.dialog.save",crate::harness::Role::Button,&save_button,"合并保存");
                if save_button.clicked(){save=true;}
                let retry_button=ui.add_enabled(!self.busy && !dialog.generating,egui::Button::new("重新生成"));
                crate::harness::on("h:experience.dialog.regenerate",crate::harness::Role::Button,&retry_button,"重新生成");
                if retry_button.clicked(){retry=true;}
                let close_label=if dialog.generating{"取消整理"}else{"关闭"};
                let close_button=ui.button(close_label);
                crate::harness::on("h:experience.dialog.close",crate::harness::Role::Button,&close_button,close_label);
                if close_button.clicked(){close=true;}
            });
        });
        close|=response.should_close();
        // 编辑标题/范围可能把新增条目变成替换；此时重新要求勾选，不能沿用默认选择。
        if let Some(review)=&dialog.review {
            for (index,item) in review.items.iter().enumerate() {
                let merge=review.merge(item);
                let plan=format!("{merge:?}|{}|{}",item.title,item.scope);
                if dialog.plans.get(index).is_some_and(|old|old!=&plan) && matches!(merge,Merge::Replace(_)|Merge::Duplicate){
                    dialog.selected[index]=false;
                }
                if index<dialog.plans.len(){dialog.plans[index]=plan;}else{dialog.plans.push(plan);}
            }
        }
        if close {
            if dialog.generating{self.stop();}
            return;
        }
        if save {
            if !dialog.selected.iter().any(|selected|*selected){
                dialog.error=Some("修改后涉及重复或替换，请重新核对并勾选要写入的条目".into());
                self.experience_dialog=Some(dialog);return;
            }
            if let Some(review)=&dialog.review {
                match review.save(&dialog.selected,&self.cfg) {
                    Ok(count)=>{
                        for bubble in &mut self.bubbles {
                            if let Bubble::Experience(prompt)=bubble {
                                if prompt.evidence==dialog.source {
                                    prompt.saved=true;
                                    if let Err(error)=experience::decide(prompt,true){dialog.error=Some(format!("经验已保存，提示状态未记录：{error:#}"));}
                                }
                            }
                        }
                        if dialog.enable_after && !self.cfg.enabled_skills.contains(&dialog.target){
                            self.cfg.enabled_skills.push(dialog.target.clone());
                            if let Err(error)=self.cfg.save(){dialog.error=Some(format!("经验已保存，但启用失败：{error:#}"));}
                            else{let _=self.cmd_tx.send(AgentCmd::Config(self.cfg.clone()));}
                        }
                        self.toast(format!("已合并 {count} 条经验；旧文件已备份"),false);
                        if dialog.error.is_none(){return;}
                    }
                    Err(error)=>dialog.error=Some(format!("{error:#}")),
                }
            }
        }
        if retry {
            self.experience_action(ExperienceAction::Generate(dialog.source.clone(),dialog.target.clone()));
            return;
        }
        self.experience_dialog=Some(dialog);
    }
}
