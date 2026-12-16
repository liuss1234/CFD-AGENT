//! 统一文本/日志解码与尾部读取。
//!
//! 外部程序与脚本可能来自中文 Windows：日志常见 GBK，脚本/PowerShell 输出可能是
//! UTF-16LE/BE（带或不带 BOM）。这里集中做编码探测，避免各调用点各写一套而漏检。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// 解码任意文本字节：BOM 优先，其次 UTF-16 启发式，最后 UTF-8 / GBK 容错。
pub fn decode(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, false);
    }
    if looks_utf16(bytes, true) {
        return decode_utf16(bytes, true);
    }
    if looks_utf16(bytes, false) {
        return decode_utf16(bytes, false);
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => {
            let (text, _, _) = encoding_rs::GBK.decode(bytes);
            text.into_owned()
        }
    }
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> String {
    let units = bytes
        .chunks_exact(2)
        .map(|pair| {
            if little_endian {
                u16::from_le_bytes([pair[0], pair[1]])
            } else {
                u16::from_be_bytes([pair[0], pair[1]])
            }
        })
        .collect::<Vec<_>>();
    String::from_utf16_lossy(&units)
}

/// 无 BOM 的 UTF-16 启发式：ASCII 文本会在固定一侧出现大量 0 字节。
/// 只采样前 512 字节，避免大文件全量扫描；同时要求偶数长度。
fn looks_utf16(bytes: &[u8], little_endian: bool) -> bool {
    if bytes.len() < 4 || bytes.len() % 2 != 0 {
        return false;
    }
    let sample = &bytes[..bytes.len().min(512)];
    let pairs = sample.len() / 2;
    let zero_side = (0..pairs)
        .filter(|index| {
            let pair = [sample[index * 2], sample[index * 2 + 1]];
            if little_endian { pair[1] == 0 } else { pair[0] == 0 }
        })
        .count();
    let other_nonzero = (0..pairs)
        .filter(|index| {
            let pair = [sample[index * 2], sample[index * 2 + 1]];
            if little_endian { pair[0] != 0 } else { pair[1] != 0 }
        })
        .count();
    pairs > 0 && zero_side * 100 / pairs >= 60 && other_nonzero * 100 / pairs >= 50
}

/// 按字节读取文件尾部，最多 `limit` 字节；轮转/截断时重新打开并从头读取。
///
/// 不整份载入日志，避免大日志占用内存；读取失败返回 None，由调用方跳过该来源。
pub fn read_tail(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let read_from = |start: u64| -> Option<Vec<u8>> {
        let mut file = File::open(path).ok()?;
        if start > 0 && file.seek(SeekFrom::Start(start)).is_err() {
            return None;
        }
        let mut buffer = Vec::new();
        file.take(limit).read_to_end(&mut buffer).ok()?;
        Some(buffer)
    };
    let mut file = File::open(path).ok()?;
    let snapshot = file.metadata().ok()?.len();
    let start = snapshot.saturating_sub(limit);
    if start > 0 && file.seek(SeekFrom::Start(start)).is_err() {
        return read_from(0);
    }
    let mut buffer = Vec::new();
    if file.take(limit).read_to_end(&mut buffer).is_err() {
        return read_from(0);
    }
    // 读取期间文件被轮转/截断：长度变小或读到空内容时重新打开，不能返回空尾。
    let current = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    if (buffer.is_empty() && current > 0) || current < start {
        return read_from(0);
    }
    Some(buffer)
}

pub fn read_tail_text(path: &Path, limit: u64) -> Option<String> {
    read_tail(path, limit).map(|bytes| decode(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_utf16(text: &str, little_endian: bool, bom: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        if bom {
            bytes.extend_from_slice(if little_endian { &[0xFF, 0xFE] } else { &[0xFE, 0xFF] });
        }
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&if little_endian {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            });
        }
        bytes
    }

    /// S2-01/S2-12：UTF-16LE/BE（含与不含 BOM）都能还原，不能出现 NUL 间隔乱码。
    #[test]
    fn utf16_scripts_and_logs_decode_with_and_without_bom() {
        let text = "License checkout failed: minSICN\n";
        for little in [true, false] {
            for bom in [true, false] {
                let decoded = decode(&encode_utf16(text, little, bom));
                assert_eq!(decoded, text, "little={little} bom={bom}");
                assert!(!decoded.contains('\0'));
            }
        }
    }

    /// S2-12：UTF-8 不受影响，GBK 回退不丢整行。
    #[test]
    fn utf8_and_gbk_fallbacks_stay_readable() {
        assert_eq!(decode("普通 UTF-8 日志\n".as_bytes()), "普通 UTF-8 日志\n");
        let (gbk, _, _) = encoding_rs::GBK.encode("许可证服务器无响应\n");
        let decoded = decode(&gbk);
        assert!(decoded.contains("许可证") || decoded.contains("无响应"), "{decoded}");
    }

    /// S2-13：正常尾部、短文件与轮转后重写都能读到尾行，不 panic。
    #[test]
    fn tail_reads_last_lines_across_rotation_and_truncation() {
        let dir = std::env::temp_dir().join(format!("qfa-text-{}", crate::run_store::unique_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("stdout.log");
        let mut big = vec![b'x'; 40 * 1024];
        big.extend_from_slice(b"\nlast-line\n");
        std::fs::write(&path, &big).unwrap();
        let tail = read_tail_text(&path, 8 * 1024).unwrap();
        assert!(tail.ends_with("last-line\n"), "尾部必须保留最后一行");
        // 轮转：同名文件被替换为更短内容，仍要读到新尾行。
        std::fs::write(&path, b"rotated\nfinal\n").unwrap();
        assert_eq!(read_tail_text(&path, 8 * 1024).unwrap(), "rotated\nfinal\n");
        // 截断到无换行结尾也不能空。
        std::fs::write(&path, b"truncated-tail").unwrap();
        assert_eq!(read_tail_text(&path, 1024).unwrap(), "truncated-tail");
        let _ = std::fs::remove_dir_all(dir);
    }
}
