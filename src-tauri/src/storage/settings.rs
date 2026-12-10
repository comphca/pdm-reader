//! settings.json（设计方案 4.3）：窗口大小、上次打开的项目、数据源列表（不含密码）。
//!
//! 数据库里绝对不放密码，这里也一样，只记地址和账号。

use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::{Result, StorageError, io};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// 数据目录。没写过就是默认的“文档\PDM Reader”
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_dir: Option<String>,
    /// 上次打开的项目 ID
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_project: Option<String>,
    pub window: WindowSize,
    /// 数据源，不含密码。连库同步时用
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<Source>,
    /// 比对项。每个比对项是一个独立的检查，界面上对应一组勾选框，现在只有“字段长度”
    pub compare: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            data_dir: None,
            last_project: None,
            window: WindowSize::default(),
            sources: Vec::new(),
            compare: vec!["length".to_string()],
        }
    }
}

impl Settings {
    /// 新建一个数据源，或者改一个已有的（ID 对得上的）。ID 为空的是新建
    pub fn upsert_source(&mut self, source: Source) {
        match self.sources.iter_mut().find(|old| old.id == source.id) {
            Some(old) => *old = source,
            None => self.sources.push(source),
        }
    }

    /// 删掉一个数据源。返回删掉的那个；没有这个 ID 返回 `None`
    pub fn remove_source(&mut self, id: &str) -> Option<Source> {
        let at = self.sources.iter().position(|source| source.id == id)?;
        Some(self.sources.remove(at))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowSize {
    pub width: f64,
    pub height: f64,
}

impl Default for WindowSize {
    fn default() -> Self {
        WindowSize {
            width: 1440.0,
            height: 900.0,
        }
    }
}

/// 一个数据源（设计方案 4.3）。密码在系统钥匙串里，按 `id` 存取。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    /// 还没保存过的数据源没有 ID
    pub id: String,
    pub name: String,
    /// `oracle` 或 `mysql`
    pub kind: String,
    pub host: String,
    pub port: u16,
    /// Oracle 是服务名，MySQL 是登录时默认的库
    pub service: String,
    /// 上次用的同步范围，几个用逗号分开。下次连这个数据源时先替用户勾上
    pub schema: String,
    pub user: String,
}

impl Source {
    /// 新数据源的 ID
    pub fn new_id() -> String {
        format!("src-{}", uuid::Uuid::new_v4().simple())
    }

    /// 把各项收拾一遍（去首尾空白）并检查填得对不对。不对的地方用一句话说明，给界面直接显示
    pub fn checked(mut self) -> std::result::Result<Self, String> {
        self.name = self.name.trim().to_string();
        self.kind = self.kind.trim().to_lowercase();
        self.host = self.host.trim().to_string();
        self.service = self.service.trim().to_string();
        self.user = self.user.trim().to_string();
        self.id = self.id.trim().to_string();
        // fake 是开发用的假库，只有调试版认（见 fakedb 模块）
        let known = matches!(self.kind.as_str(), "oracle" | "mysql")
            || (cfg!(all(debug_assertions, windows, not(no_db))) && self.kind == "fake");
        if !known {
            return Err(format!(
                "不认识的数据库类型“{}”，现在只支持 Oracle 和 MySQL",
                self.kind
            ));
        }
        if self.name.is_empty() {
            return Err("给这个数据源起个名字".into());
        }
        if self.host.is_empty() {
            return Err("主机没有填".into());
        }
        if self.port == 0 {
            return Err("端口不对，Oracle 一般是 1521，MySQL 是 3306".into());
        }
        if self.kind == "oracle" && self.service.is_empty() {
            return Err("服务名没有填。要填服务名，不是老的 SID 写法".into());
        }
        if self.user.is_empty() {
            return Err("用户名没有填，要用只读账号".into());
        }
        Ok(self)
    }
}

/// 读 settings.json。文件不存在就当是第一次运行，给默认值。
pub fn load(path: &Path) -> Result<Settings> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(e) => return Err(io(path, e)),
    };
    let settings: Settings = serde_json::from_str(&text).map_err(|e| {
        StorageError::Settings(format!(
            "{} 里的内容读不懂：{e}。请检查它是不是合法的 JSON",
            path.display()
        ))
    })?;
    Ok(settings)
}

/// 写 settings.json。先写到旁边的临时文件再改名，写到一半断电也不会留下一个坏文件。
pub fn save(path: &Path, settings: &Settings) -> Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| io(dir, e))?;
    let text = serde_json::to_string_pretty(settings)
        .map_err(|e| StorageError::Settings(format!("写 settings.json 失败：{e}")))?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, text).map_err(|e| io(&temp, e))?;
    std::fs::rename(&temp, path).map_err(|e| io(path, e))?;
    Ok(())
}

/// 读出来改一改再写回去。
pub fn update<T>(path: &Path, change: impl FnOnce(&mut Settings) -> T) -> Result<T> {
    // 关窗、换项目和后台同步都可能保存设置。用一把锁保护整个过程，以免互相覆盖。
    static UPDATE_LOCK: Mutex<()> = Mutex::new(());
    let _guard = UPDATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut settings = load(path)?;
    let result = change(&mut settings);
    save(path, &settings)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 文件不存在时给默认值() {
        let dir = crate::test_support::TempDir::new("settings");
        let path = dir.path().join("settings.json");
        let settings = load(&path).unwrap();
        assert_eq!(settings, Settings::default());
        assert_eq!(settings.compare, ["length"]);
        // 目录还不存在的时候也能写
        let path = dir.path().join("新目录").join("settings.json");
        save(&path, &settings).unwrap();
        assert_eq!(load(&path).unwrap(), Settings::default());
    }

    #[test]
    fn 字段名和设计方案里的一致() {
        let settings = Settings::default();
        let text = serde_json::to_string(&settings).unwrap();
        assert_eq!(
            text,
            r#"{"window":{"width":1440.0,"height":900.0},"compare":["length"]}"#
        );
        let text = r#"{"dataDir":"D:\\字典","lastProject":"p1","window":{"width":1200,"height":800},
            "sources":[{"id":"src-1","name":"交易中心·测试库","kind":"oracle","host":"192.0.2.10","port":1521,
                        "service":"ORCL","schema":"TC","user":"DEMO_RO"}],"compare":["length"]}"#;
        let settings: Settings = serde_json::from_str(&text.replace('\n', "")).unwrap();
        assert_eq!(settings.data_dir.as_deref(), Some("D:\\字典"));
        assert_eq!(settings.last_project.as_deref(), Some("p1"));
        assert_eq!(
            settings.window,
            WindowSize {
                width: 1200.0,
                height: 800.0
            }
        );
        assert_eq!(settings.sources[0].user, "DEMO_RO");
        assert_eq!(settings.sources[0].port, 1521);
    }

    #[test]
    fn 内容不对时报错而不是悄悄用默认值() {
        let dir = crate::test_support::TempDir::new("settings-bad");
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "{ 坏掉的").unwrap();
        assert!(matches!(load(&path), Err(StorageError::Settings(_))));
    }

    #[test]
    fn 读出来改一改再写回去() {
        let dir = crate::test_support::TempDir::new("settings-update");
        let path = dir.path().join("settings.json");
        update(&path, |settings| settings.last_project = Some("p1".into())).unwrap();
        let settings = update(&path, |settings| settings.last_project.clone()).unwrap();
        assert_eq!(settings.as_deref(), Some("p1"));
    }

    #[test]
    fn 并发更新不同的设置不会互相覆盖() {
        let dir = crate::test_support::TempDir::new("settings-concurrent");
        let path = dir.path().join("settings.json");
        let start = std::sync::Barrier::new(2);
        let rounds = 8;
        std::thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                for _ in 0..rounds {
                    update(&path, |settings| settings.window.width += 1.0).unwrap();
                }
            });
            start.wait();
            for _ in 0..rounds {
                update(&path, |settings| settings.window.height += 1.0).unwrap();
            }
        });

        let original = WindowSize::default();
        let saved = load(&path).unwrap().window;
        assert_eq!(saved.width, original.width + f64::from(rounds));
        assert_eq!(saved.height, original.height + f64::from(rounds));
    }

    fn source(id: &str, name: &str) -> Source {
        Source {
            id: id.into(),
            name: name.into(),
            kind: "oracle".into(),
            host: "192.0.2.10".into(),
            port: 1521,
            service: "ORCL".into(),
            schema: String::new(),
            user: "DEMO_RO".into(),
        }
    }

    #[test]
    fn 数据源新建修改删除() {
        let mut settings = Settings::default();
        settings.upsert_source(source("src-1", "交易中心"));
        settings.upsert_source(source("src-2", "清算中心"));
        // ID 对得上的改它，不多出来
        settings.upsert_source(source("src-1", "交易中心·测试库"));
        let names: Vec<&str> = settings.sources.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["交易中心·测试库", "清算中心"]);
        assert_eq!(
            settings.remove_source("src-1").unwrap().name,
            "交易中心·测试库"
        );
        assert_eq!(settings.remove_source("src-1"), None);
        assert_eq!(settings.sources.len(), 1);
        assert!(!Source::new_id().is_empty());
    }

    #[test]
    fn 数据源填得不对就说清楚哪里不对() {
        let ok = source("", " 交易中心 ").checked().unwrap();
        assert_eq!(ok.name, "交易中心");
        assert!(ok.id.is_empty());
        let bad = |change: fn(&mut Source)| {
            let mut source = source("src-1", "交易中心");
            change(&mut source);
            source.checked().unwrap_err()
        };
        assert!(bad(|s| s.kind = "sqlserver".into()).contains("Oracle 和 MySQL"));
        assert!(bad(|s| s.name = "  ".into()).contains("名字"));
        assert!(bad(|s| s.host = String::new()).contains("主机"));
        assert!(bad(|s| s.port = 0).contains("端口"));
        assert!(bad(|s| s.service = String::new()).contains("服务名"));
        assert!(bad(|s| s.user = String::new()).contains("用户名"));
        // MySQL 可以不写库名
        let mut mysql = source("", "清算中心");
        mysql.kind = " MySQL ".into();
        mysql.service = String::new();
        assert_eq!(mysql.checked().unwrap().kind, "mysql");
    }
}
