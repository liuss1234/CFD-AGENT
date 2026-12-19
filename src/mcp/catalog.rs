//! TF-QFLUX 安装包的 04-api-index.md 可能早于当前 .pyi。
//! 只处理这个索引请求：按 MCP 实时清单校验，原文件过期时在内存重建，不运行安装目录里的脚本。
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path};

const INDEX: &str = "references/04-api-index.md";
const MAX_BYTES: usize = 1024 * 1024;

pub(super) fn is_index(args: &Value) -> bool {
    args["path"].as_str().is_some_and(|s| {
        s.replace('\\', "/")
            .trim_start_matches("./")
            .eq_ignore_ascii_case(INDEX)
    })
}

fn symbol(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|v| v.is_ascii_alphanumeric() || v == b'_')
}

/// 映射全限定模块名；禁止将 MCP 返回的内容当作任意本机路径。
fn declaration(base: &Path, module: &str) -> Result<String> {
    let mut parts = module.split('.');
    ensure!(parts.next() == Some("qfxPyApi"), "非 QFLUX 模块");
    let mut file = base.to_path_buf();
    for part in parts {
        ensure!(symbol(part), "非法 API 模块名");
        file.push(part);
    }
    let path = if file.is_dir() {
        file.join("__init__.pyi")
    } else {
        file.with_extension("pyi")
    };
    let resolved = path.canonicalize().context("接口声明文件不存在")?;
    ensure!(
        resolved.starts_with(base) && resolved.metadata()?.len() <= 8 * 1024 * 1024,
        "声明越界或过大"
    );
    let text = fs::read_to_string(resolved)?;
    Ok(text
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n"))
}

/// 只收录实际存在的顶层命令和类型；不复制厂商脚本正文，不猜测签名。
fn symbols(module: &str, text: &str) -> String {
    let mut result = Vec::new();
    for line in text.lines() {
        let candidate = if module == "qfxPyApi.qxcmd" {
            line.strip_prefix("def ")
        } else {
            line.strip_prefix("class ")
        };
        if let Some(token) = candidate
            .and_then(|s| s.split(['(', ':', ' ']).next())
            .filter(|s| symbol(s))
        {
            result.push(token);
        }
        if module == "qfxPyApi.qxmod.runtime" {
            if let Some(name) = line
                .strip_prefix("    def ")
                .and_then(|s| s.split('(').next())
                .filter(|s| symbol(s))
            {
                result.push(name);
            }
        }
    }
    result.sort_unstable();
    result.dedup();
    result.join(" ")
}

/// 导航只接受 qxcmd.pyi 的顶层函数。其他模块可能有 ICmd 开头的类名，并非命令。
fn response(root: &Path, catalog: &Value, args: &Value) -> Result<(Value, String)> {
    let base = root
        .join("qfxPyApi")
        .canonicalize()
        .context("未找到当前 MCP 安装目录的 qfxPyApi")?;
    ensure!(
        base.starts_with(root.canonicalize()?),
        "声明目录不在安装根目录内"
    );
    let modules = catalog
        .as_array()
        .or_else(|| catalog["result"].as_array())
        .context("MCP 模块清单为空或格式未知")?;
    ensure!(
        !modules.is_empty() && modules.len() <= 256,
        "MCP 模块数量异常"
    );
    let file = root.join("qflux-skill").join(INDEX);
    let existing = if file.metadata().is_ok_and(|m| m.len() <= MAX_BYTES as u64) {
        fs::read_to_string(file).unwrap_or_default()
    } else {
        String::new()
    };
    let old = existing.trim_start_matches('\u{feff}');
    let mut verified = BTreeMap::new();
    let mut mismatches = Vec::new();
    for entry in modules {
        let name = entry["module"].as_str().context("模块名缺失")?;
        let text = declaration(&base, name)?;
        let hash = format!("{:x}", Sha256::digest(text.as_bytes()));
        let lines = text.lines().count();
        ensure!(
            entry["sha256"] == hash && entry["line_count"] == lines,
            "MCP 与本机 {name} 声明不一致，请重新连接侧车；已停止提供旧索引"
        );
        let row = format!("| `{}` | {} | `{}` |", name, lines, &hash[..12]);
        if !old.lines().any(|line| line.trim() == row) {
            mismatches.push(name);
        }
        ensure!(
            verified.insert(name, (row, symbols(name, &text))).is_none(),
            "重复模块"
        );
    }
    let mut content = String::new();
    let refresh = !mismatches.is_empty()
        || old
            .lines()
            .filter(|line| line.starts_with("| `qfxPyApi"))
            .count()
            != verified.len();
    if refresh {
        content.push_str("# QFLUX Python API 实时索引\n\n签名请以 read_qfx_api_declaration 的完整模块名查询；表内为已核验摘要前 12 位。\n\n| 模块 | 行数 | SHA256 |\n|---|---|---|\n");
        for (row, _) in verified.values() {
            content.push_str(row);
            content.push('\n');
        }
        for (module, (_, names)) in &verified {
            if !names.is_empty() {
                content.push_str(&format!("\n## {module}\n{names}\n"));
            }
        }
    } else {
        content.push_str(old);
    }
    let size = content.len();
    let mut limit = args
        .get("max_bytes")
        .map(|n| n.as_u64().context("max_bytes 必须为正整数"))
        .transpose()?
        .unwrap_or(32768)
        .min(MAX_BYTES as u64) as usize;
    ensure!(limit > 0, "max_bytes 必须为正整数");
    if size > limit {
        while !content.is_char_boundary(limit) {
            limit -= 1;
        }
        content.truncate(limit);
    }
    let commands = verified
        .get("qfxPyApi.qxcmd")
        .map(|(_, names)| names.clone())
        .unwrap_or_default();
    Ok((
        json!({"ok":true, "path":INDEX, "size":size, "truncated":size>limit,"content":content,
        "source":if refresh {"live_verified"}else{"bundled_verified"},
        "verified_modules":verified.len(),"stale_bundled_modules":mismatches}),
        commands,
    ))
}

/// API 索引可超过对话中单条工具回执的预算。完整索引留在本机，模型只接收快照与命令导航。
/// 每次按当前 MCP 实例重新核对声明；缓存仅供查看，不作为未经校验的真值。
pub(super) fn for_agent(root: &Path, catalog: &Value, args: &Value) -> Result<Value> {
    let (mut result, commands) = response(root, catalog, &json!({"max_bytes":MAX_BYTES}))?;
    ensure!(result["truncated"] == false, "完整索引超出本机上限");
    let text = result["content"]
        .take()
        .as_str()
        .context("索引为空")?
        .to_owned();
    let cache = crate::config::Config::path()
        .parent()
        .context("缺少应用目录")?
        .join("qflux-api/04-api-index.md");
    let cached = fs::read(&cache).is_ok_and(|bytes| bytes == text.as_bytes())
        || crate::atomic_file::atomic_write(&cache, text.as_bytes()).is_ok();
    result["cache_updated"] = json!(cached);
    // 不让通用日志头尾截断器从 JSON 中间切开命令名。长索引按模块路由到 MCP 实时声明。
    let mut nav = String::from(if cached {
        "完整索引：应用配置目录 qflux-api/04-api-index.md。"
    } else {
        "当前索引已核对，但无法更新本地副本。"
    });
    nav.push_str("查参数请用 read_qfx_api_declaration；模块名用 qfxPyApi.qxcmd 等全名。\n");
    for line in text.lines().filter(|line| line.starts_with("| `qfxPyApi")) {
        nav.push_str(line);
        nav.push('\n');
    }
    let mut groups = BTreeMap::<String, Vec<&str>>::new();
    for word in commands.split_ascii_whitespace() {
        if let Some(s) = word.strip_prefix("ICmd").filter(|s| !s.is_empty()) {
            let end = s
                .char_indices()
                .skip(1)
                .find(|(_, c)| c.is_ascii_uppercase())
                .map_or(s.len(), |(i, _)| i);
            let (head, tail) = s.split_at(end);
            if !tail.is_empty() {
                groups.entry(format!("ICmd{head}")).or_default().push(tail);
            } else {
                groups.entry("ICmd".into()).or_default().push(s);
            }
        }
    }
    nav.push_str("命令拼接：每行前缀 + 单个后缀，如 ICmdSet + BoundaryCondition。\n");
    for (group, mut suffixes) in groups {
        suffixes.sort_unstable();
        suffixes.dedup();
        nav.push_str(&format!("{group}: {}\n", suffixes.join(" ")));
    }
    let mut limit = args
        .get("max_bytes")
        .map(|n| n.as_u64().context("max_bytes 必须为正整数"))
        .transpose()?
        .unwrap_or(32768)
        .min(6500) as usize;
    ensure!(limit > 0, "max_bytes 必须为正整数");
    result["format"] = json!("module_and_command_navigation");
    if nav.len() > limit {
        while !nav.is_char_boundary(limit) {
            limit -= 1;
        }
        nav.truncate(limit);
        if let Some(end) = nav.rfind('\n') {
            nav.truncate(end);
        }
        result["truncated"] = json!(true);
    }
    result["content"] = json!(nav);
    ensure!(
        result.to_string().len() < 8192,
        "模块摘要过长，请按模块查声明"
    );
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_navigation_excludes_lookalike_types_and_old_index_text() {
        let root = std::env::temp_dir().join(crate::run_store::unique_id());
        let api = root.join("qfxPyApi");
        fs::create_dir_all(&api).unwrap();
        fs::create_dir_all(root.join("qflux-skill/references")).unwrap();
        let stub = "class ICmdOptions:\n    ...\ndef ICmdRun():\n    ...\n";
        fs::write(api.join("qxcmd.pyi"), stub).unwrap();
        let hash = format!("{:x}", Sha256::digest(stub.as_bytes()));
        let modules = json!([{"module":"qfxPyApi.qxcmd","line_count":4,"sha256":hash}]);
        let table = format!("| `qfxPyApi.qxcmd` | 4 | `{}` |\nICmdExample", &hash[..12]);
        fs::write(root.join("qflux-skill").join(INDEX), table).unwrap();
        let (data, commands) = response(&root, &modules, &json!({})).unwrap();
        assert_eq!(data["source"], "bundled_verified");
        assert_eq!(commands, "ICmdRun");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rebuilt_catalog_matches_live_data_and_rejects_stale_runtime() {
        let root = std::env::temp_dir().join(crate::run_store::unique_id());
        let api = root.join("qfxPyApi");
        fs::create_dir_all(&api).unwrap();
        fs::create_dir_all(root.join("qflux-skill/references")).unwrap();
        let stub = "def ICmdNew():\n    ...\n";
        fs::write(
            api.join("qxcmd.pyi"),
            format!("\u{feff}{}", stub.replace('\n', "\r\n")),
        )
        .unwrap();
        let hash = format!("{:x}", Sha256::digest(stub.as_bytes()));
        let modules = json!({"result":[{"module":"qfxPyApi.qxcmd","line_count":2,"sha256":hash}]});
        let args = json!({"path":INDEX});
        let file = root.join("qflux-skill").join(INDEX);
        fs::write(&file, "旧索引 ICmdOld").unwrap();
        let (data, commands) = response(&root, &modules, &args).unwrap();
        assert_eq!(commands, "ICmdNew");
        assert_eq!(data["source"], "live_verified");
        assert!(data["content"].as_str().unwrap().contains("ICmdNew"));
        assert!(!data["content"].as_str().unwrap().contains("ICmdOld"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "旧索引 ICmdOld");
        let (small, _) = response(&root, &modules, &json!({"max_bytes":24})).unwrap();
        assert_eq!(small["truncated"], true);
        assert!(small["content"].as_str().unwrap().len() <= 24);
        fs::write(
            file,
            format!("| `qfxPyApi.qxcmd` | 2 | `{}` |", &hash[..12]),
        )
        .unwrap();
        assert_eq!(
            response(&root, &modules, &args).unwrap().0["source"],
            "bundled_verified"
        );
        fs::write(api.join("qxcmd.pyi"), "changed").unwrap();
        assert!(response(&root, &modules, &args).is_err());
        assert!(declaration(&api, "qfxPyApi...outside").is_err());
        let _ = fs::remove_dir_all(root);
    }
}
