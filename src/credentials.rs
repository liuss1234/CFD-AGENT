//! Windows API Key 只由当前账户的系统凭据管理器保存，禁止漫游到其他电脑。
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use windows_sys::Win32::{
    Foundation::ERROR_NOT_FOUND,
    Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_MAX_CREDENTIAL_BLOB_SIZE,
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    },
};

/// 凭据命名空间固定，具体条目按接口地址区分，防止更换接口后误发另一接口的 Key。
const KEY_NAMESPACE: &str = "QFluxAgent/api-key/v1";

pub(crate) trait KeyStore {
    fn read(&self, endpoint: &str) -> Result<Option<String>>;
    fn write(&self, endpoint: &str, value: &str) -> Result<()>;
}

pub(crate) struct WindowsKeys {
    namespace: String,
}

impl Default for WindowsKeys {
    fn default() -> Self {
        Self {
            namespace: KEY_NAMESPACE.into(),
        }
    }
}

impl WindowsKeys {
    /// 目标名只包含地址散列，不包含 Key；尾部斜杠和 URL 规范化不产生重复条目。
    fn target(&self, endpoint: &str) -> Vec<u16> {
        let normalized = url::Url::parse(endpoint.trim())
            .map(|url| url.to_string())
            .unwrap_or_else(|_| endpoint.trim().into());
        let hash = Sha256::digest(normalized.trim_end_matches('/').as_bytes());
        format!("{}/{hash:x}", self.namespace)
            .encode_utf16()
            .chain(Some(0))
            .collect()
    }
}

/// CredRead 返回一个系统分配的整体块，所有返回分支均通过 RAII 释放。
struct Credential(*mut CREDENTIALW);
impl Drop for Credential {
    fn drop(&mut self) {
        unsafe { CredFree(self.0.cast()) };
    }
}

impl KeyStore for WindowsKeys {
    fn read(&self, endpoint: &str) -> Result<Option<String>> {
        let target = self.target(endpoint);
        let mut pointer = std::ptr::null_mut();
        if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut pointer) } == 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                return Ok(None);
            }
            return Err(error).context("无法读取当前 Windows 账户的 API Key，请在设置中重新保存");
        }
        if pointer.is_null() {
            bail!("系统返回了无效的凭据记录");
        }
        let credential = Credential(pointer);
        let info = unsafe { &*credential.0 };
        if info.Type != CRED_TYPE_GENERIC || info.Persist != CRED_PERSIST_LOCAL_MACHINE {
            bail!("凭据不是本机账户专用记录，已拒绝加载");
        }
        let length = info.CredentialBlobSize as usize;
        if length == 0 {
            return Ok(None);
        }
        if length > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize || info.CredentialBlob.is_null() {
            bail!("系统凭据数据不完整，已拒绝加载");
        }
        let bytes = unsafe { std::slice::from_raw_parts(info.CredentialBlob, length) };
        let value = std::str::from_utf8(bytes).context("系统凭据格式无效，请重新填写 Key")?;
        Ok(Some(value.into()))
    }

    fn write(&self, endpoint: &str, value: &str) -> Result<()> {
        let mut target = self.target(endpoint);
        let value = value.trim();
        if value.is_empty() {
            if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(ERROR_NOT_FOUND as i32) {
                    return Err(error).context("无法清除本机保存的 API Key");
                }
            }
            return Ok(());
        }
        if value.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
            bail!("API Key 超过系统凭据允许的长度，未保存");
        }
        let mut bytes = value.as_bytes().to_vec();
        let mut username: Vec<u16> = "Agent".encode_utf16().chain(Some(0)).collect();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            CredentialBlobSize: bytes.len() as u32,
            CredentialBlob: bytes.as_mut_ptr(),
            // LOCAL_MACHINE 指当前用户在本机的后续登录会话，不选择可漫游的 ENTERPRISE。
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: username.as_mut_ptr(),
            ..Default::default()
        };
        let success = unsafe { CredWriteW(&credential, 0) } != 0;
        let error = if success {
            None
        } else {
            Some(std::io::Error::last_os_error())
        };
        bytes.fill(0);
        if let Some(error) = error {
            return Err(error).context("无法保存 Windows 凭据；不会回退为明文保存 Key");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_credentials_roundtrip_endpoint_isolation_and_clear() {
        let store = WindowsKeys {
            namespace: format!("QFluxAgent/test/{}", crate::run_store::unique_id()),
        };
        let endpoint = "https://example.invalid/v1";
        struct Cleanup<'a>(&'a WindowsKeys, &'a str);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = self.0.write(self.1, "");
            }
        }
        let _cleanup = Cleanup(&store, endpoint);
        assert!(store.read(endpoint).unwrap().is_none());
        store
            .write(endpoint, "synthetic-private-test-value")
            .unwrap();
        assert_eq!(
            store.read(endpoint).unwrap().as_deref(),
            Some("synthetic-private-test-value")
        );
        assert!(store.read("https://another.invalid/v1").unwrap().is_none());
        assert_eq!(
            store
                .read("https://example.invalid/v1/")
                .unwrap()
                .as_deref(),
            Some("synthetic-private-test-value")
        );
        store.write(endpoint, "").unwrap();
        assert!(store.read(endpoint).unwrap().is_none());
    }
}
