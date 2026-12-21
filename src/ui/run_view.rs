//! 只读工作台快照。校验、哈希和解码都在后台进行，按案例与刷新代次接收。
//! 旧快照不跨案例使用；窗口收起/切换本身不提交命令，也不重新扫描磁盘。
use super::{mesh_view::Surface, *};
use serde_json::Value;
use std::path::Path;

const PREVIEW_WIDTH: u32 = 1600;
const PREVIEW_HEIGHT: u32 = 1100;

pub(super) struct Picture {
    pub file: &'static str,
    pub title: String,
    pub hash: String,
    pixels: Option<egui::ColorImage>,
    texture: Option<egui::TextureHandle>,
}

impl Picture {
    fn decode(plot: crate::report::native::Plot) -> Option<Self> {
        let image =
            image::load_from_memory_with_format(&plot.bytes, image::ImageFormat::Png).ok()?;
        let img = if image.width() > PREVIEW_WIDTH || image.height() > PREVIEW_HEIGHT {
            image.thumbnail(PREVIEW_WIDTH, PREVIEW_HEIGHT)
        } else {
            image
        }
        .to_rgba8();
        let pixels = egui::ColorImage::from_rgba_unmultiplied(
            [img.width() as usize, img.height() as usize],
            img.as_raw(),
        );
        Some(Self {
            file: plot.file,
            title: plot.title,
            hash: plot.hash,
            pixels: Some(pixels),
            texture: None,
        })
    }

    pub fn texture(&mut self, ctx: &egui::Context) -> &egui::TextureHandle {
        self.texture.get_or_insert_with(|| {
            ctx.load_texture(
                &self.hash,
                self.pixels.take().expect("每张预览仅上传一次"),
                egui::TextureOptions::LINEAR,
            )
        })
    }
}

#[derive(Default)]
pub(super) struct Snapshot {
    pub surface: Option<Surface>,
    pub pictures: Vec<Picture>,
    pub setup: Value,
    pub mesh: Value,
    pub monitors: Value,
    pub gate: Option<bool>,
    pub read_at: String,
}

impl Snapshot {
    pub fn read(root: &Path) -> Self {
        let setup = crate::precheck::latest_setup(root)
            .map(|(_, v)| v)
            .unwrap_or_default();
        let mesh = crate::precheck::latest_report(root, "mesh")
            .map(|(_, v)| v)
            .unwrap_or_default();
        let monitors = crate::tools::solver::monitors::for_report(root, &setup).unwrap_or_default();
        let images = crate::report::native::Images::read(root);
        let pictures = images
            .fields
            .into_iter()
            .chain(images.chart)
            .filter_map(Picture::decode)
            .collect();
        Self {
            surface: Surface::read(root),
            pictures,
            setup,
            mesh,
            monitors,
            gate: evidence::load_view(root).gate,
            read_at: crate::store::now_text(),
        }
    }

    pub fn iterations(&self) -> Option<u32> {
        self.setup["solver"]["max_iterations"]
            .as_u64()?
            .try_into()
            .ok()
    }

    pub fn residuals_met(&self) -> Option<bool> {
        let target = self.setup["solver"]["residual_limit"].as_f64()?;
        if target <= 0. {
            return None;
        }
        let mut met = true;
        for name in ["continuity", "U.x", "U.y", "U.z"] {
            let v = self.monitors["residuals"][name].as_f64()?;
            met &= v >= 0. && v <= target;
        }
        Some(met)
    }
}

#[derive(Default)]
pub(super) struct Reader {
    pub(super) root: Option<PathBuf>,
    generation: u64,
    pending: Option<(u64, Receiver<Snapshot>)>,
    pub data: Option<Snapshot>,
    pub error: Option<String>,
}

impl Reader {
    pub fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.data = None;
        self.error = None;
    }

    /// 同一时间最多读取一个案例。过期请求等后台返回后丢弃，避免连续点刷新造成线程堆积。
    pub fn poll(&mut self, root: Option<&Path>, busy: bool) {
        if self.root.as_deref() != root {
            self.root = root.map(Path::to_owned);
            self.invalidate();
        }
        if let Some((generation, rx)) = &self.pending {
            let result = rx.try_recv();
            if matches!(result, Err(TryRecvError::Empty)) {
                return;
            }
            if *generation == self.generation && !busy {
                match result {
                    Ok(snapshot) => self.data = Some(snapshot),
                    Err(_) => self.error = Some("读取中断，请刷新重试".into()),
                }
            }
            self.pending = None;
        }
        if busy || self.data.is_some() || self.error.is_some() {
            return;
        }
        let Some(dir) = self.root.clone() else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        match std::thread::Builder::new()
            .name("case-overview".into())
            .spawn(move || {
                let _ = tx.send(Snapshot::read(&dir));
            }) {
            Ok(_) => self.pending = Some((self.generation, rx)),
            Err(e) => self.error = Some(format!("启动读取失败：{e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_snapshot_cannot_replace_a_newer_case() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut r = Reader {
            root: Some("old".into()),
            pending: Some((0, rx)),
            ..Default::default()
        };
        tx.send(Snapshot::default()).unwrap();
        r.poll(Some(Path::new("new")), true);
        assert!(r.pending.is_none() && r.data.is_none());
        let (tx, rx) = std::sync::mpsc::channel();
        r.pending = Some((r.generation, rx));
        r.invalidate();
        tx.send(Snapshot::default()).unwrap();
        r.poll(None, false);
        assert!(r.data.is_none());
    }
}
