//! 凭证测试仅操作随机临时配置和模拟仓库，不访问用户真实 Key 或生产凭据条目。
use super::*;
use crate::credentials::KeyStore;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    path::Path,
};

const TEST_KEY: &str = "synthetic-private-config-test-value";

#[derive(Default)]
struct Keys {
    values: RefCell<BTreeMap<String, String>>,
    read_fails: Cell<bool>,
    write_fails: Cell<bool>,
}
impl KeyStore for Keys {
    fn read(&self, endpoint: &str) -> Result<Option<String>> {
        if self.read_fails.get() {
            anyhow::bail!("模拟系统凭据不可读");
        }
        Ok(self.values.borrow().get(endpoint).cloned())
    }
    fn write(&self, endpoint: &str, value: &str) -> Result<()> {
        if self.write_fails.get() {
            anyhow::bail!("模拟系统凭据不可写");
        }
        let mut values = self.values.borrow_mut();
        if value.is_empty() {
            values.remove(endpoint);
        } else {
            values.insert(endpoint.into(), value.into());
        }
        Ok(())
    }
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "qflux-credentials-{}",
            crate::run_store::unique_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }
    fn path(&self) -> PathBuf {
        self.0.join("config.json")
    }
    fn legacy(&self) {
        std::fs::write(self.path(), serde_json::json!({"llm":{"api_key":TEST_KEY},"workspace":"kept-workspace","custom_field":{"kept":true}}).to_string()).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // 只清理系统 TEMP 下由本组测试创建的直接子目录。
        if let (Ok(root), Ok(temp)) = (self.0.canonicalize(), std::env::temp_dir().canonicalize()) {
            if root.parent() == Some(temp.as_path())
                && root
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("qflux-credentials-")
            {
                let _ = std::fs::remove_dir_all(root);
            }
        }
    }
}

fn keyed() -> Config {
    let mut cfg = Config::default();
    cfg.llm.api_key = TEST_KEY.into();
    cfg
}

#[test]
fn fresh_configuration_has_no_key_and_does_not_inherit_a_stale_vault_entry() {
    let fixture = Fixture::new();
    let keys = Keys::default();
    keys.write(DEFAULT_OPENAI_BASE, TEST_KEY).unwrap();
    let (cfg, warning) = Config::load_with_keys(&fixture.path(), &keys);
    assert!(cfg.llm.api_key.is_empty() && warning.is_none());
    assert!(LlmConfig::default().api_key.is_empty());
}

#[test]
fn legacy_plaintext_is_not_imported_and_unknown_settings_are_preserved() {
    let fixture = Fixture::new();
    fixture.legacy();
    let (cfg, warning) = Config::load_with_keys(&fixture.path(), &Keys::default());
    assert!(cfg.llm.api_key.is_empty());
    assert!(warning.unwrap().contains("明文 API Key 已忽略"));
    assert_eq!(cfg.workspace, "kept-workspace");
    let text = std::fs::read_to_string(fixture.path()).unwrap();
    assert!(!text.contains(TEST_KEY));
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(value["llm"].get("api_key").is_none());
    assert_eq!(value["custom_field"]["kept"], true);
}

#[test]
fn serialization_and_debug_output_cannot_disclose_the_key() {
    let cfg = keyed();
    let serialized = serde_json::to_string(&cfg).unwrap();
    assert!(!serialized.contains(TEST_KEY));
    assert!(serde_json::to_value(&cfg.llm)
        .unwrap()
        .get("api_key")
        .is_none());
    assert!(!format!("{cfg:?}").contains(TEST_KEY));
    assert!(!cfg.summary().contains(TEST_KEY));
}

#[test]
fn local_restart_remembers_the_key_but_a_copied_config_does_not() {
    let fixture = Fixture::new();
    let keys = Keys::default();
    keyed().save_with_keys(&fixture.path(), &keys).unwrap();
    let text = std::fs::read_to_string(fixture.path()).unwrap();
    assert!(!text.contains(TEST_KEY));
    let (local, warning) = Config::load_with_keys(&fixture.path(), &keys);
    assert!(warning.is_none() && local.llm.api_key == TEST_KEY);
    let (another_account, warning) = Config::load_with_keys(&fixture.path(), &Keys::default());
    assert!(warning.is_none() && another_account.llm.api_key.is_empty());
}

#[test]
fn changing_the_endpoint_does_not_reuse_the_previous_endpoint_key() {
    let fixture = Fixture::new();
    let keys = Keys::default();
    let mut cfg = keyed();
    cfg.save_with_keys(&fixture.path(), &keys).unwrap();
    cfg.llm.base_url = "https://another.invalid/v1".into();
    cfg.llm.api_key.clear();
    cfg.save_with_keys(&fixture.path(), &keys).unwrap();
    assert!(Config::load_with_keys(&fixture.path(), &keys)
        .0
        .llm
        .api_key
        .is_empty());
    assert_eq!(
        keys.read(DEFAULT_OPENAI_BASE).unwrap().as_deref(),
        Some(TEST_KEY)
    );
}

#[test]
fn saving_an_empty_key_clears_the_local_vault_entry() {
    let fixture = Fixture::new();
    let keys = Keys::default();
    let mut cfg = keyed();
    cfg.save_with_keys(&fixture.path(), &keys).unwrap();
    cfg.llm.api_key.clear();
    cfg.save_with_keys(&fixture.path(), &keys).unwrap();
    assert!(keys.read(DEFAULT_OPENAI_BASE).unwrap().is_none());
    assert!(Config::load_with_keys(&fixture.path(), &keys)
        .0
        .llm
        .api_key
        .is_empty());
}

#[test]
fn vault_write_failure_never_falls_back_to_plaintext() {
    let fixture = Fixture::new();
    let keys = Keys::default();
    keys.write_fails.set(true);
    assert!(keyed().save_with_keys(&fixture.path(), &keys).is_err());
    assert!(!fixture.path().exists());
}

#[test]
fn configuration_write_failure_rolls_back_the_vault_update() {
    let fixture = Fixture::new();
    let keys = Keys::default();
    keys.write(DEFAULT_OPENAI_BASE, "previous-synthetic-value")
        .unwrap();
    std::fs::create_dir(fixture.path()).unwrap();
    assert!(keyed().save_with_keys(&fixture.path(), &keys).is_err());
    assert_eq!(
        keys.read(DEFAULT_OPENAI_BASE).unwrap().as_deref(),
        Some("previous-synthetic-value")
    );
}

#[test]
fn vault_read_failure_leaves_the_key_empty_and_reports_the_failure() {
    let fixture = Fixture::new();
    Config::default().save_to_path(&fixture.path()).unwrap();
    let keys = Keys::default();
    keys.read_fails.set(true);
    let (cfg, warning) = Config::load_with_keys(&fixture.path(), &keys);
    assert!(cfg.llm.api_key.is_empty());
    assert!(warning.unwrap().contains("凭据读取失败"));
}

#[test]
fn a_locked_legacy_config_still_cannot_supply_a_key() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::new();
    fixture.legacy();
    let _held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(fixture.path())
        .unwrap();
    let (cfg, warning) = Config::load_with_keys(&fixture.path(), &Keys::default());
    assert!(cfg.llm.api_key.is_empty());
    assert!(warning.unwrap().contains("明文清理未完成"));
    assert!(Path::new(&fixture.path()).is_file());
}
