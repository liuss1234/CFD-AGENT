//! 工具上下文、事件、原始结果类型与交付目录常量。

use crate::config::{Config};
use crate::workflow::{Workflow};
use anyhow::{Result};
use std::sync::atomic::{AtomicBool};
use std::sync::{Arc};

/// 执行过程中回传给界面的信息
pub enum ToolEv {
    /// 子进程输出行
    Log(String),
    /// 阶段变化（用于顶部进度条）
    Stage(String),
}

/// 几何：脚本与 STEP/IGES/BREP/STL 等
pub const DIR_GEOMETRY: &str = "01_geometry";

/// 网格：.geo 源文件与 .msh 网格
pub const DIR_MESH: &str = "02_mesh";

/// 工程文件：.qfx、.case 与求解工作目录
pub const DIR_PROJECT: &str = "03_project";

/// 求解结果：dat / plt / vtk / 残差曲线等
pub const DIR_RESULTS: &str = "04_results";

/// 所有交付子目录
pub const CASE_SUBDIRS: [&str; 4] = [DIR_GEOMETRY, DIR_MESH, DIR_PROJECT, DIR_RESULTS];

/// 工具执行上下文
pub struct ToolCtx<'a> {
    pub cfg: &'a mut Config,
    pub wf: &'a mut Workflow,
    pub cancel: &'a Arc<AtomicBool>,
    pub emit: &'a mut dyn FnMut(ToolEv),
}

/// 工具结果
pub struct ToolOut {
    pub ok: bool,
    pub content: String,
}

pub(super) struct RunReport {
    pub(super) ok: bool,
    pub(super) content: String,
}

impl RunReport {
    /// 保留完整失败日志，同时让统一工具入口正确传播失败标志。
    pub(super) fn into_result(self) -> Result<String> {
        if self.ok {
            Ok(self.content)
        } else {
            Err(anyhow::anyhow!(self.content))
        }
    }
}

#[cfg(test)]
pub(super) fn ctx_setup() -> (Config, Workflow, Arc<AtomicBool>) {
    // 每个测试独立目录：测试默认并行执行，共用同一临时目录会在清理时互相删除导致偶发失败。
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("qfa-tools-{}-{seq}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = Config::default();
    cfg.workspace = dir.to_string_lossy().to_string();
    let mut wf = Workflow::default();
    wf.reset(dir.to_string_lossy().to_string());
    (cfg, wf, Arc::new(AtomicBool::new(false)))
}
