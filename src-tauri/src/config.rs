//! 配置层：路径规范 + 四个 JSON 配置文件的读写。
//!
//! 文件布局：
//! ```text
//! %APPDATA%/WeixinMultiAccount/
//! └─ UserFiles/
//!    ├─ LocalGlobalConfig.json   软件偏好（主题、列设置、窗帘高度…）
//!    ├─ LocalSwConfig.json       平台配置（三个路径、登录窗尺寸…）
//!    ├─ SwAccData.json           账号数据（备注、隐藏、渠道…）
//!    ├─ SwCache.json             补丁适配缓存
//!    └─ logs/                    运行日志
//! ```

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::error::{AppError, AppResult};

pub const SW_ID: &str = "Weixin";

#[derive(Debug, Clone)]
pub struct Paths {
    pub root: PathBuf,
    pub data: PathBuf,
    pub logs: PathBuf,
}

impl Paths {
    pub fn new() -> Self {
        let root = dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("WeixinMultiAccount");
        let data = root.join("UserFiles");
        let logs = data.join("logs");
        let _ = fs::create_dir_all(&logs);
        Self { root, data, logs }
    }
}

impl Default for Paths {
    fn default() -> Self {
        Self::new()
    }
}

/// 一个 JSON 配置文件。每次读都从磁盘加载，写入走"临时文件 + 改名"。
pub struct JsonStore {
    path: PathBuf,
    guard: RwLock<()>,
}

impl JsonStore {
    pub fn new(path: PathBuf) -> Self {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        Self {
            path,
            guard: RwLock::new(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn read(&self) -> Value {
        let _g = self.guard.read().unwrap_or_else(|e| e.into_inner());
        match fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|_| json!({})),
            Err(_) => json!({}),
        }
    }

    pub fn write(&self, value: &Value) -> AppResult<()> {
        let _g = self.guard.write().unwrap_or_else(|e| e.into_inner());
        let text = serde_json::to_string_pretty(value)?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, text.as_bytes())?;
        // Windows 下 rename 不能覆盖已存在文件，先删再改名
        if self.path.exists() {
            let _ = fs::remove_file(&self.path);
        }
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    /// 读-改-写。闭包拿到的是根对象（保证至少是 `{}`）。
    pub fn update<F>(&self, f: F) -> AppResult<Value>
    where
        F: FnOnce(&mut Map<String, Value>),
    {
        let _g = self.guard.write().unwrap_or_else(|e| e.into_inner());
        let mut root = match fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({})),
            Err(_) => json!({}),
        };
        if !root.is_object() {
            root = json!({});
        }
        {
            let obj = root.as_object_mut().expect("object");
            f(obj);
        }
        let text = serde_json::to_string_pretty(&root)?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, text.as_bytes())?;
        if self.path.exists() {
            let _ = fs::remove_file(&self.path);
        }
        fs::rename(&tmp, &self.path)?;
        Ok(root)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalConfig {
    pub theme: String,
    pub last_sw_id: String,
    pub settings_height: f64,
    pub settings_expanded: bool,
    pub account_columns: Value,
}

impl Default for GlobalConfig {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            last_sw_id: SW_ID.into(),
            settings_height: 196.0,
            settings_expanded: false,
            account_columns: json!({}),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SwConfig {
    pub inst_path: String,
    pub data_dir: String,
    pub dll_dir: String,
    pub remark: String,
    pub login_size: String,
    pub coexist_mode: String,
    /// 按模式隔离的渠道启用状态：{ "anti-revoke": ["silence"], "coexist": ["default"] }
    pub disabled_channels: BTreeMap<String, Vec<String>>,
}

impl Default for SwConfig {
    fn default() -> Self {
        Self {
            inst_path: String::new(),
            data_dir: String::new(),
            dll_dir: String::new(),
            remark: String::new(),
            login_size: String::new(),
            coexist_mode: "default".into(),
            disabled_channels: BTreeMap::new(),
        }
    }
}

impl SwConfig {
    pub fn is_channel_enabled(&self, mode: &str, channel: &str) -> bool {
        match self.disabled_channels.get(mode) {
            Some(list) => !list.iter().any(|c| c == channel),
            None => true,
        }
    }
}

pub struct Config {
    pub paths: Paths,
    pub global: JsonStore,
    pub sw: JsonStore,
    pub acc: JsonStore,
    pub cache: JsonStore,
}

impl Config {
    pub fn new() -> Self {
        let paths = Paths::new();
        let global = JsonStore::new(paths.data.join("LocalGlobalConfig.json"));
        let sw = JsonStore::new(paths.data.join("LocalSwConfig.json"));
        let acc = JsonStore::new(paths.data.join("SwAccData.json"));
        let cache = JsonStore::new(paths.data.join("SwCache.json"));
        Self {
            paths,
            global,
            sw,
            acc,
            cache,
        }
    }

    // ---------- 全局偏好 ----------

    pub fn global(&self) -> GlobalConfig {
        let v = self.global.read();
        serde_json::from_value(v).unwrap_or_default()
    }

    pub fn save_global(&self, cfg: &GlobalConfig) -> AppResult<()> {
        self.global.write(&serde_json::to_value(cfg)?)
    }

    // ---------- 平台配置 ----------

    pub fn sw_config(&self) -> SwConfig {
        let v = self.sw.read();
        let node = v.get(SW_ID).cloned().unwrap_or_else(|| json!({}));
        serde_json::from_value(node).unwrap_or_default()
    }

    pub fn save_sw_config(&self, cfg: &SwConfig) -> AppResult<()> {
        let node = serde_json::to_value(cfg)?;
        self.sw.update(|root| {
            root.insert(SW_ID.to_string(), node);
        })?;
        Ok(())
    }

    // ---------- 账号数据 ----------

    /// `SwAccData.json` → `{ "Weixin": { accId: {...} } }`
    pub fn acc_map(&self) -> Map<String, Value> {
        let v = self.acc.read();
        v.get(SW_ID)
            .and_then(|n| n.as_object())
            .cloned()
            .unwrap_or_default()
    }

    pub fn acc_entry(&self, acc: &str) -> Value {
        self.acc_map().get(acc).cloned().unwrap_or_else(|| json!({}))
    }

    /// 合并式更新某账号字段；`Value::Null` 表示删除该字段。
    pub fn update_acc(&self, acc: &str, patch: Map<String, Value>) -> AppResult<()> {
        let acc = acc.to_string();
        self.acc.update(|root| {
            let sw = root
                .entry(SW_ID.to_string())
                .or_insert_with(|| json!({}));
            if !sw.is_object() {
                *sw = json!({});
            }
            let sw_obj = sw.as_object_mut().expect("object");
            let entry = sw_obj
                .entry(acc)
                .or_insert_with(|| json!({}));
            if !entry.is_object() {
                *entry = json!({});
            }
            let obj = entry.as_object_mut().expect("object");
            for (k, v) in patch {
                if v.is_null() {
                    obj.remove(&k);
                } else {
                    obj.insert(k, v);
                }
            }
        })?;
        Ok(())
    }

    pub fn remove_acc(&self, acc: &str) -> AppResult<()> {
        let acc = acc.to_string();
        self.acc.update(|root| {
            if let Some(sw) = root.get_mut(SW_ID).and_then(|n| n.as_object_mut()) {
                sw.remove(&acc);
            }
        })?;
        Ok(())
    }

    /// 重置：保留空节点（清空内容）
    pub fn clear_acc(&self, acc: &str) -> AppResult<()> {
        let acc = acc.to_string();
        self.acc.update(|root| {
            let sw = root.entry(SW_ID.to_string()).or_insert_with(|| json!({}));
            if !sw.is_object() {
                *sw = json!({});
            }
            sw.as_object_mut()
                .unwrap()
                .insert(acc, json!({}));
        })?;
        Ok(())
    }

    // ---------- 补丁缓存 ----------

    pub fn cache(&self) -> Value {
        self.cache.read()
    }

    pub fn save_cache(&self, value: &Value) -> AppResult<()> {
        self.cache.write(value)
    }

    pub fn log_path(&self) -> PathBuf {
        self.paths.logs.join("app.log")
    }

    pub fn log(&self, level: &str, msg: impl AsRef<str>) {
        use std::io::Write;
        let line = format!(
            "[{}] [{}] {}\n",
            now_hms(),
            level,
            msg.as_ref().replace('\n', " ")
        );
        if let Ok(mut f) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.log_path())
        {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::new()
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn now_hms() -> String {
    let secs = now_ms() / 1000;
    let (h, m, s) = ((secs / 3600) % 24, (secs / 60) % 60, secs % 60);
    format!("{:02}:{:02}:{:02}", h, m, s)
}

pub fn ensure_dir(p: &Path) -> AppResult<()> {
    if !p.exists() {
        fs::create_dir_all(p)?;
    }
    Ok(())
}

pub fn read_json_file(path: &Path) -> Value {
    fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}))
}

pub fn write_json_file(path: &Path, v: &Value) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        ensure_dir(parent)?;
    }
    fs::write(path, serde_json::to_string_pretty(v)?)?;
    Ok(())
}

pub fn err_str(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl From<AppError> for String {
    fn from(value: AppError) -> Self {
        value.to_string()
    }
}
