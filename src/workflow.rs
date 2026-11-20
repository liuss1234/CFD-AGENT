//! CFD 工作流状态机
//!
//! 四个环节：几何建模 → 网格划分 → 求解计算 → 后处理。
//! 前处理（qfx→case）、分区、合并都属于「求解计算」，不单独成环节。
//! 状态会注入系统提示词，让模型始终清楚当前进展。

use serde::{Deserialize, Serialize};

/// 当前阶段
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Idle,
    Geometry,
    Mesh,
    Preprocess,
    Partition,
    Solve,
    Post,
    Done,
    Failed,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Idle => "待开始",
            Stage::Geometry => "几何建模",
            Stage::Mesh => "网格划分",
            // 前处理 / 分区 / 求解都属于第 3 环节，对外统一显示
            Stage::Preprocess => "求解计算",
            Stage::Partition => "求解计算",
            Stage::Solve => "求解计算",
            Stage::Post => "后处理",
            Stage::Done => "已完成",
            Stage::Failed => "已失败",
        }
    }

}

/// 步骤执行状态
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepStatus {
    Running,
    Ok,
    Err,
}

#[derive(Clone, Debug)]
pub struct StepRecord {
    pub title: String,
    pub status: StepStatus,
    pub note: String,
}

/// 工作流上下文（随会话保存于内存中）
#[derive(Clone, Debug)]
pub struct Workflow {
    pub stage: Stage,
    pub case_dir: String,
    pub steps: Vec<StepRecord>,
    pub last_output: Vec<String>,
    pub geometry_done: bool,
    pub mesh_done: bool,
    pub solve_done: bool,
    pub post_done: bool,
}

impl Default for Workflow {
    fn default() -> Self {
        Self {
            stage: Stage::Idle,
            case_dir: String::new(),
            steps: Vec::new(),
            last_output: Vec::new(),
            geometry_done: false,
            mesh_done: false,
            solve_done: false,
            post_done: false,
        }
    }
}

impl Workflow {
    pub fn reset(&mut self, case_dir: impl Into<String>) {
        *self = Self {
            case_dir: case_dir.into(),
            ..Default::default()
        };
    }

    /// 追加一行输出（最多保留 500 行）
    pub fn push_log(&mut self, line: &str) {
        if self.last_output.len() >= 500 {
            self.last_output.remove(0);
        }
        self.last_output.push(line.to_string());
    }

    /// 最近 n 行输出
    pub fn tail(&self, n: usize) -> String {
        let start = self.last_output.len().saturating_sub(n);
        self.last_output[start..].join("\n")
    }

    pub fn begin_step(&mut self, stage: Stage, title: impl Into<String>) -> usize {
        self.stage = stage;
        self.steps.push(StepRecord {
            title: title.into(),
            status: StepStatus::Running,
            note: String::new(),
        });
        self.steps.len() - 1
    }

    pub fn end_step(&mut self, idx: usize, ok: bool, note: impl Into<String>) {
        if let Some(step) = self.steps.get_mut(idx) {
            step.status = if ok { StepStatus::Ok } else { StepStatus::Err };
            step.note = note.into();
        }
        // 单个工具失败不再把整个工作流标记为 Failed：
        // Agent 往往会继续重试/换方案，阶段本身仍在进行中，
        // 失败信息由步骤记录（StepRecord::Err）保留，界面按环节逐条展示。
    }

    /// 工作流摘要（注入系统提示词 / get_state 工具）
    pub fn status_text(&self) -> String {
        let case = if self.case_dir.trim().is_empty() {
            "未指定".to_string()
        } else {
            self.case_dir.clone()
        };
        format!(
            "- 当前阶段: {}\n\
             - 案例目录: {}\n\
             - 完成情况: 几何建模={} 网格划分={} 求解计算={} 后处理={}",
            self.stage.label(),
            case,
            done(self.geometry_done),
            done(self.mesh_done),
            done(self.solve_done),
            done(self.post_done),
        )
    }

    /// 最近步骤摘要（最后 8 条）
    pub fn steps_text(&self) -> String {
        if self.steps.is_empty() {
            return "（暂无执行记录）".into();
        }
        let start = self.steps.len().saturating_sub(8);
        self.steps[start..]
            .iter()
            .map(|s| {
                let mark = match s.status {
                    StepStatus::Running => "进行中",
                    StepStatus::Ok => "成功",
                    StepStatus::Err => "失败",
                };
                if s.note.is_empty() {
                    format!("- {} [{}]", s.title, mark)
                } else {
                    format!("- {} [{}] {}", s.title, mark, s.note)
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn done(v: bool) -> &'static str {
    if v {
        "✓"
    } else {
        "-"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_and_cap() {
        let mut wf = Workflow::default();
        for i in 0..520 {
            wf.push_log(&format!("line {i}"));
        }
        assert_eq!(wf.last_output.len(), 500);
        assert!(wf.tail(2).contains("line 519"));
    }

    /// 状态文本只暴露四个环节，不能残留「前处理 / 分区」
    #[test]
    fn status_text_has_four_milestones() {
        let wf = Workflow::default();
        let text = wf.status_text();
        for label in ["几何建模", "网格划分", "求解计算", "后处理"] {
            assert!(text.contains(label), "缺少环节 {label}: {text}");
        }
        assert!(!text.contains("前处理"), "不应再出现前处理: {text}");
        assert!(!text.contains("分区="), "不应再出现分区里程碑: {text}");
    }
}
