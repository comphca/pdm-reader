//! 数据库密码存在系统钥匙串里（设计方案 4.1）：Windows 是凭据管理器，Mac 是钥匙串。
//! 数据文件和 `settings.json` 里都没有密码。
//!
//! 钥匙串里按“服务名加账号名”找一条。账号名用的是数据源的 ID，一个数据源一条。

#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::sync::Mutex;

use keyring::Entry;

/// 钥匙串里怎么存、取、删密码。真正用的是系统钥匙串（[`SystemKeyring`]），测试里用内存里的（`MemoryStore`）
pub trait SecretStore: Send + Sync {
    /// 取密码。没存过返回 `None`
    // 只有连库同步用到它。没有连库的配置里不报“没被用到”
    #[cfg_attr(not(all(windows, not(no_db))), allow(dead_code))]
    fn get(&self, source_id: &str) -> Result<Option<String>, String>;
    #[cfg_attr(not(all(windows, not(no_db))), allow(dead_code))]
    fn set(&self, source_id: &str, password: &str) -> Result<(), String>;
    /// 删密码。本来就没有也不算错
    fn delete(&self, source_id: &str) -> Result<(), String>;
}

/// 钥匙串里的服务名
const SERVICE: &str = "PDM Reader";

/// 系统钥匙串
pub struct SystemKeyring;

impl SecretStore for SystemKeyring {
    fn get(&self, source_id: &str) -> Result<Option<String>, String> {
        let entry = entry(source_id)?;
        match entry.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(describe(&e)),
        }
    }

    fn set(&self, source_id: &str, password: &str) -> Result<(), String> {
        entry(source_id)?
            .set_password(password)
            .map_err(|e| describe(&e))
    }

    fn delete(&self, source_id: &str) -> Result<(), String> {
        match entry(source_id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(describe(&e)),
        }
    }
}

fn entry(source_id: &str) -> Result<Entry, String> {
    Entry::new(SERVICE, source_id).map_err(|e| describe(&e))
}

/// 钥匙串那边的报错是英文的，前面补一句是怎么回事
fn describe(e: &keyring::Error) -> String {
    format!("系统钥匙串用不了：{e}")
}

/// 内存里的“钥匙串”，程序关掉就没了。给测试用的，不碰真的钥匙串
#[cfg(test)]
#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, String>>);

#[cfg(test)]
impl SecretStore for MemoryStore {
    #[cfg_attr(not(all(windows, not(no_db))), allow(dead_code))]
    fn get(&self, source_id: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().get(source_id).cloned())
    }

    fn set(&self, source_id: &str, password: &str) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .insert(source_id.to_string(), password.to_string());
        Ok(())
    }

    fn delete(&self, source_id: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(source_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 内存里的钥匙串能存取删() {
        let store = MemoryStore::default();
        assert_eq!(store.get("src-1").unwrap(), None);
        store.set("src-1", "密码").unwrap();
        assert_eq!(store.get("src-1").unwrap().as_deref(), Some("密码"));
        store.set("src-1", "改过的").unwrap();
        assert_eq!(store.get("src-1").unwrap().as_deref(), Some("改过的"));
        store.delete("src-1").unwrap();
        // 本来就没有的也不算错
        store.delete("src-1").unwrap();
        assert_eq!(store.get("src-1").unwrap(), None);
    }

    #[test]
    #[ignore = "会真的往系统钥匙串里写一条，用完就删。要验证钥匙串能用时再跑：cargo test --lib 系统钥匙串 -- --ignored"]
    fn 系统钥匙串能存取删() {
        let store = SystemKeyring;
        let id = format!("test-{}", uuid::Uuid::new_v4().simple());
        assert_eq!(store.get(&id).unwrap(), None);
        store.set(&id, "测试密码").unwrap();
        assert_eq!(store.get(&id).unwrap().as_deref(), Some("测试密码"));
        store.delete(&id).unwrap();
        assert_eq!(store.get(&id).unwrap(), None);
    }
}
