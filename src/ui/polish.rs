//! 输入润色：按当前环节把草稿补成可直接执行的任务条件，缺失项用【】留空。
//!
//! 模型调用放在后台线程执行，界面每帧收取一次结果，不阻塞绘制；
//! 润色期间草稿被修改时丢弃结果，避免覆盖用户正在输入的内容。

use super::*;
use crate::llm;
use crate::config::Provider;

/// 单次润色的等待上限：模型无响应时按钮不能一直停在「润色中…」。
const POLISH_TIMEOUT: Duration = Duration::from_secs(90);
/// 润色结果长度上限，超出说明模型跑题，直接拒绝替换草稿。
const MAX_POLISH_CHARS: usize = 6000;

/// 各环节执行必需的条件清单，供提示词与空草稿模板共用。
const GEOMETRY_ITEMS: &[&str] = &[
    "模型来源与文件格式",
    "几何单位与坐标系朝向",
    "计算域范围（外流/内流、进出口位置）",
    "需要保留或删除的细节特征（孔、槽、圆角、装配间隙）",
    "旋转流体域包络与静止域的分界",
    "对称面或周期性条件",
];

const MESH_ITEMS: &[&str] = &[
    "网格类型（四面体/多面体/结构化）与是否分区",
    "全局单元尺寸或目标单元数",
    "局部加密区（尾流、壁面附近、间隙）",
    "边界层首层高度、层数与 y+ 目标",
    "网格区划分、接口两侧面积与法向要求",
    "质量阈值（最小正交质量/最大长宽比）与导出格式",
];

const SOLVE_ITEMS: &[&str] = &[
    "介质名称与物性（密度、黏度、可压缩性）",
    "湍流模型与壁面处理方式",
    "入口/出口/壁面边界条件及数值",
    "旋转区转速、转向与旋转轴",
    "残差收敛判据与监测量",
    "时间步、总步数或稳态迭代上限",
    "核数与 MPI 启动方式",
];

const POST_ITEMS: &[&str] = &[
    "需要提取的监测量与目标值",
    "切片、等值面、流线的位置与变量",
    "报告需要的指标（风量、压降、功率、效率）",
    "图表与导出格式（PNG/CSV/报告文件）",
    "与试验或设计目标的对比口径",
];

const FULL_ITEMS: &[&str] = &[
    "仿真目标与验收指标",
    "几何来源与单位",
    "工况条件（介质、流量或转速、环境压力）",
    "网格要求（单元规模、边界层、质量阈值）",
    "求解设置（湍流模型、残差、核数）",
    "交付物（工程文件、结果数据、图表）",
];

const SYSTEM_PROMPT: &str = r#"你是 CFD 任务条件整理助手。把用户的中文草稿改写成可直接派发执行的任务描述。

规则：
1. 按「目标 / 输入 / 参数 / 交付」分条，每条一行短句；不写解释、不写结论、不复述规则。
2. 用户已给出的数值、单位、路径、名称原样保留，不做换算、不四舍五入。
3. 执行必需但草稿里没有的条件，写成【待填写：条件名】，不猜数值、不编造路径或文件名。
4. 不使用 Markdown 代码块和标题层级，不用表格。
5. 只输出改写后的任务描述本身，不要输出「已润色」之类的话。""#;

/// 后台润色任务
pub(super) struct PolishJob {
    rx: Receiver<Result<String, String>>,
    /// 发起润色时的原文；结果返回时若草稿已变则丢弃
    source: String,
    started: Instant,
}

impl App {
    /// 点击「润色」：把草稿按当前环节补齐条件，未知项留【】给用户填。
    pub(super) fn start_polish(&mut self, ctx: &egui::Context) {
        if self.polish_job.is_some() {
            return;
        }
        if self.cfg.llm.provider == Provider::OpenAi && self.cfg.llm.api_key.trim().is_empty() {
            self.toast("润色需要模型：请先在设置页填写 API Key。".into(), true);
            return;
        }
        let (stage, items) = scenario_for(&self.stage);
        let attachments: Vec<String> = self
            .attachments
            .iter()
            .map(|path| {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string()
            })
            .collect();
        let messages = polish_messages(&self.input, stage, items, &attachments);
        let cfg = self.cfg.llm.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.polish_job = Some(PolishJob {
            rx,
            source: self.input.clone(),
            started: Instant::now(),
        });
        self.toast("正在按当前环节润色输入…".into(), false);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = llm::chat(&cfg, &messages, &[], &mut |_| {})
                .map_err(|error| format!("{error:#}"))
                .and_then(|out| finish(&out.content));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    /// 收取润色结果；只在草稿未被改动时替换输入框。
    pub(super) fn poll_polish(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.polish_job else {
            return;
        };
        if job.started.elapsed() > POLISH_TIMEOUT {
            self.polish_job = None;
            self.toast("润色超时，草稿未改动。".into(), true);
            return;
        }
        match job.rx.try_recv() {
            Ok(Ok(text)) => {
                let unchanged = self.input == job.source;
                self.polish_job = None;
                if !unchanged {
                    self.toast("润色期间草稿已修改，结果未覆盖，请重新润色。".into(), true);
                    return;
                }
                self.input = text;
                self.focus_input = true;
                self.toast("已润色：缺失条件用【】标出，请补齐后再发送。".into(), false);
            }
            Ok(Err(error)) => {
                self.polish_job = None;
                self.toast(format!("润色失败：{error}"), true);
            }
            Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(120)),
            Err(TryRecvError::Disconnected) => {
                self.polish_job = None;
                self.toast("润色线程已退出，草稿未改动。".into(), true);
            }
        }
    }
}

/// 按环节名返回「环节名 + 必需条件清单」；未知环节与「已完成」按全流程处理。
fn scenario_for(stage: &str) -> (&'static str, &'static [&'static str]) {
    // 「已完成」在阶段映射里算后处理，但此时用户的下一句通常是新一轮全流程任务。
    if stage == "已完成" {
        return ("全流程", FULL_ITEMS);
    }
    match stage_index(stage) {
        Some(0) => ("几何建模", GEOMETRY_ITEMS),
        Some(1) => ("网格划分", MESH_ITEMS),
        Some(2) => ("求解计算", SOLVE_ITEMS),
        Some(3) => ("后处理", POST_ITEMS),
        _ => ("全流程", FULL_ITEMS),
    }
}

/// 组装润色请求：环节 + 该环节必需条件 + 草稿 + 已选附件名。
fn polish_messages(
    draft: &str,
    stage: &str,
    items: &[&str],
    attachments: &[String],
) -> Vec<llm::Msg> {
    let mut user = format!("当前环节：{stage}\n该环节必须交代的条件：\n");
    for item in items {
        user.push_str(&format!("- {item}\n"));
    }
    if attachments.is_empty() {
        user.push_str("\n用户已选附件：无\n");
    } else {
        user.push_str("\n用户已选附件（文件名原样引用，不要推断内容）：\n");
        for name in attachments {
            user.push_str(&format!("- {name}\n"));
        }
    }
    if draft.trim().is_empty() {
        user.push_str("\n用户草稿：为空。请按上述条件生成一份待填写模板，除环节名外全部用【待填写：…】占位。\n");
    } else {
        user.push_str(&format!("\n用户草稿：\n{}\n", draft.trim()));
    }
    vec![llm::Msg::system(SYSTEM_PROMPT), llm::Msg::user(user)]
}

/// 清洗模型输出：去掉误加的代码围栏，空结果与超长结果按失败处理。
fn finish(raw: &str) -> Result<String, String> {
    let mut text = raw.trim().to_string();
    if text.starts_with("```") {
        let body = text.trim_start_matches("```").trim_start();
        // 去掉首行语言标注（```text 之类）
        let body = body.split_once('\n').map(|(_, rest)| rest).unwrap_or(body);
        text = body.trim_end_matches("```").trim().to_string();
    }
    if text.is_empty() {
        return Err("模型返回为空，请检查模型名与接口地址。".into());
    }
    if text.chars().count() > MAX_POLISH_CHARS {
        return Err("润色结果过长，已放弃替换，请缩短草稿后重试。".into());
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenario_follows_current_stage_and_falls_back_to_full_flow() {
        assert_eq!(scenario_for("几何建模").0, "几何建模");
        assert_eq!(scenario_for("网格").0, "网格划分");
        assert_eq!(scenario_for("求解中").0, "求解计算");
        assert_eq!(scenario_for("后处理").0, "后处理");
        // 待开始与已完成都没有单一环节，按全流程整理
        assert_eq!(scenario_for("待开始").0, "全流程");
        assert_eq!(scenario_for("已完成").0, "全流程");
    }

    #[test]
    fn prompt_requires_blank_placeholders_and_keeps_given_values() {
        let messages = polish_messages("圆柱绕流，入口 2 m/s", "求解计算", SOLVE_ITEMS, &[]);
        assert_eq!(messages.len(), 2);
        let user = messages[1].content.clone().unwrap();
        assert!(user.contains("当前环节：求解计算"));
        assert!(user.contains("圆柱绕流，入口 2 m/s"));
        assert!(user.contains("残差收敛判据与监测量"));
        let system = messages[0].content.clone().unwrap();
        assert!(system.contains("【待填写：条件名】"));
        assert!(system.contains("不猜数值"));
    }

    #[test]
    fn empty_draft_asks_for_a_fill_in_template() {
        let messages = polish_messages("   ", "网格划分", MESH_ITEMS, &[]);
        let user = messages[1].content.clone().unwrap();
        assert!(user.contains("请按上述条件生成一份待填写模板"));
    }

    #[test]
    fn finish_strips_code_fence_and_rejects_empty_output() {
        let fenced = "```text\n目标：【待填写：目标】\n```";
        assert_eq!(finish(fenced).unwrap(), "目标：【待填写：目标】");
        assert!(finish("   ").is_err());
    }
}
