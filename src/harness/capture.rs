//! Budget the native readback before forwarding a screenshot request to egui.
const MIB: u64 = 1024 * 1024;

#[cfg(windows)]
pub(super) fn available() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut state = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: state is initialized with the required size and lives through this call.
    (unsafe { GlobalMemoryStatusEx(&mut state) } != 0)
        .then_some(state.ullAvailPageFile.min(state.ullAvailVirtual))
}

#[cfg(not(windows))]
pub(super) fn available() -> Option<u64> {
    None
}

pub(super) fn check(
    size: [u32; 2],
    scale: f32,
    crop: Option<[f32; 4]>,
    ppp: f32,
    free: Option<u64>,
) -> Result<(), String> {
    let [w, h] = size;
    if w == 0 || h == 0 || !scale.is_finite() || scale <= 0.0 {
        return Err("截图尺寸或缩放无效".into());
    }
    let [cw, ch] = if let Some(rect) = crop {
        let [x, y, cw, ch] = rect.map(|v| (v * ppp).round() as u32);
        if rect.iter().any(|v| !v.is_finite() || *v < 0.)
            || cw == 0
            || ch == 0
            || x > w
            || y > h
            || cw > w - x
            || ch > h - y
        {
            return Err("裁剪区域越界".into());
        }
        [cw, ch]
    } else {
        size
    };
    let scaled = |v: u32| ((v as f32 * scale).round() as u64).max(1);
    let output = scaled(cw).saturating_mul(scaled(ch));
    let full = u64::from(w) * u64::from(h);
    // egui_glow 0.31 reads 4 bytes per pixel and reserves 4 Color32s per
    // pixel for the flipped buffer. Include RGBA, crop and encoding space.
    let estimate = full
        .saturating_mul(28)
        .saturating_add(output.saturating_mul(12));
    if output > u64::from(u32::MAX) / 4 || full > u64::from(u32::MAX) / 4 {
        return Err("截图像素数超过支持范围".into());
    }
    if let Some(bytes) = free {
        if estimate.saturating_add(32 * MIB) > bytes {
            return Err(format!(
                "内存不足，本次截图已跳过。可用提交空间 {} MiB，请缩小窗口或稍后重试。无需重投计算。",
                bytes / MIB
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_commit_skips_even_a_cropped_capture_before_gpu_readback() {
        let args = Some([0., 0., 30., 30.]);
        assert!(check([1370, 780], 1., args, 1., Some(16 * MIB))
            .unwrap_err()
            .contains("截图已跳过"));
        assert!(check([1370, 780], 1., args, 1., Some(256 * MIB)).is_ok());
    }

    #[test]
    fn reject_invalid_geometry_without_overflow() {
        for scale in [f32::INFINITY, f32::NAN, f32::MAX, 0.] {
            assert!(check([100, 80], scale, None, 1., None).is_err());
        }
        assert!(check([100, 80], 1., Some([1., 1., f32::MAX, 1.]), 1., None).is_err());
        assert!(check([100, 80], 1., Some([0., 0., 80., 64.]), 1.25, None).is_ok());
    }
}
