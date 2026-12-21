//! 轻量化表面线框。只解析明确的 MSH 2.x ASCII 三角形/四边形，
//! 不生成网格、不推断体单元、不读取场值，更不向报告写入图片。
use super::*;
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
};

const MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_NODES: usize = 200_000;
const MAX_EDGES: usize = 12_000;
const MAX_FACES: usize = 120_000;

pub(super) struct Surface {
    pub file: String,
    edges: Vec<[[f32; 3]; 2]>,
    pub sampled: bool,
}

impl Surface {
    pub fn read(root: &Path) -> Option<Self> {
        let folder = root.join("02_mesh");
        if !folder.symlink_metadata().ok()?.is_dir() {
            return None;
        }
        let mut matches = std::fs::read_dir(folder)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .filter(|p| p.extension().is_some_and(|v| v.eq_ignore_ascii_case("msh")));
        let path = matches.next()?;
        let meta = path.symlink_metadata().ok()?;
        if matches.next().is_some() || !meta.is_file() || meta.len() > MAX_BYTES {
            return None;
        }
        Self::parse(
            path.file_name()?.to_str()?,
            &std::fs::read_to_string(&path).ok()?,
        )
    }

    fn parse(name: &str, data: &str) -> Option<Self> {
        let mut lines = data.lines().map(str::trim);
        if lines.next()? != "$MeshFormat"
            || !matches!(lines.next()?, "2.2 0 8" | "2.1 0 8" | "2.0 0 8")
        {
            return None;
        }
        lines.find(|v| *v == "$Nodes")?;
        let count = lines.next()?.parse::<usize>().ok()?;
        if !(3..=MAX_NODES).contains(&count) {
            return None;
        }
        let mut points = HashMap::with_capacity(count);
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for _ in 0..count {
            let mut vals = lines.next()?.split_whitespace();
            let id = vals.next()?.parse::<u64>().ok()?;
            let mut point = [0.; 3];
            for i in 0..3 {
                let n = vals.next()?.parse::<f64>().ok()?;
                if !n.is_finite() {
                    return None;
                }
                min[i] = min[i].min(n);
                max[i] = max[i].max(n);
                point[i] = n;
            }
            if points.insert(id, point).is_some() {
                return None;
            }
        }
        if lines.next()? != "$EndNodes" {
            return None;
        }
        lines.find(|v| *v == "$Elements")?;
        let mut pairs = BTreeSet::new();
        let mut faces = 0;
        for _ in 0..lines.next()?.parse::<usize>().ok()? {
            let mut fields = lines.next()?.split_whitespace();
            fields.next()?;
            let n = match fields.next()? {
                "2" => 3,
                "3" => 4,
                _ => continue,
            };
            faces += 1;
            if faces > MAX_FACES {
                return None;
            }
            let ntags = fields.next()?.parse::<usize>().ok()?;
            for _ in 0..ntags {
                fields.next()?;
            }
            let mut vertices = [0u64; 4];
            for v in &mut vertices[..n] {
                *v = fields.next()?.parse().ok()?;
                if !points.contains_key(v) {
                    return None;
                }
            }
            for i in 0..n {
                let (a, b) = (vertices[i], vertices[(i + 1) % n]);
                if a != b {
                    pairs.insert((a.min(b), a.max(b)));
                }
            }
        }
        if lines.next()? != "$EndElements" || pairs.is_empty() {
            return None;
        }
        let span = (0..3).map(|i| max[i] - min[i]).fold(0., f64::max);
        if !span.is_finite() || span <= 0. {
            return None;
        }
        // 各轴同一比例，先归一化再转为 f32，避免很大的绝对坐标造成精度损失。
        let normalized = |id| {
            std::array::from_fn(|i| {
                ((points[&id][i] - min[i] - (max[i] - min[i]) * 0.5) / span) as f32
            })
        };
        let stride = pairs.len().div_ceil(MAX_EDGES);
        let edges = pairs
            .into_iter()
            .step_by(stride)
            .map(|(a, b)| [normalized(a), normalized(b)])
            .collect();
        Some(Self {
            file: name.into(),
            edges,
            sampled: stride > 1,
        })
    }

    pub fn paint(&self, painter: &egui::Painter, rect: egui::Rect, pal: Palette, axis: usize) {
        let project = |[x, y, z]: [f32; 3]| match axis {
            1 => egui::vec2(x, -y),
            2 => egui::vec2(y, -z),
            3 => egui::vec2(x, -z),
            _ => egui::vec2(0.94 * x - 0.49 * y, -0.25 * x - 0.39 * y - 0.9 * z),
        };
        let mut bounds = egui::Rect::NOTHING;
        for v in self.edges.iter().flatten() {
            bounds.extend_with(project(*v).to_pos2());
        }
        let scale = (rect.width() / bounds.width().max(0.001))
            .min(rect.height() / bounds.height().max(0.001));
        let point = |v| rect.center() + (project(v) - bounds.center().to_vec2()) * scale;
        let stroke = Stroke::new(0.85_f32, pal.accent.gamma_multiply(0.73));
        for [from, to] in &self.edges {
            painter.line_segment([point(*from), point(*to)], stroke);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mesh_uses_real_edges_and_fails_closed() {
        let msh="$MeshFormat\n2.2 0 8\n$EndMeshFormat\n$Nodes\n4\n1 0 0 0\n2 1 0 0\n3 1 1 0\n4 0 1 0\n$EndNodes\n$Elements\n2\n5 2 2 1 3 1 2 3\n6 2 0 1 3 4\n$EndElements";
        assert_eq!(Surface::parse("a", msh).unwrap().edges.len(), 5);
        for bad in ["2.2 1 8", "4.1 0 8"] {
            assert!(Surface::parse("a", &msh.replace("2.2 0 8", bad)).is_none());
        }
        assert!(Surface::parse("a", &msh.replace("1 3 4", "1 3 5")).is_none());
        assert!(Surface::parse("a", &msh.replace("2 1 0 0", "2 NaN 0 0")).is_none());
    }
}
