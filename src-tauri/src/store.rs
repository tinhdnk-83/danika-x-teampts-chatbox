use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::Mutex;

const MAX_MSG_PER_THREAD: usize = 300; // Giữ tối đa 300 tin/hội thoại để tối ưu RAM

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StickerRef {
    pub id: i64,
    #[serde(rename = "cateId", default)]
    pub cate_id: i64,
    #[serde(rename = "type", default)]
    pub r#type: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LinkCard {
    #[serde(default)]
    pub href: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub thumb: String,
    #[serde(default)]
    pub domain: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RawMsgMeta {
    #[serde(rename = "msgId", default)]
    pub msg_id: String,
    #[serde(rename = "cliMsgId", default)]
    pub cli_msg_id: String,
    #[serde(rename = "uidFrom", default)]
    pub uid_from: String,
    #[serde(rename = "idTo", default)]
    pub id_to: String,
    #[serde(rename = "msgType", default)]
    pub msg_type: String,
    #[serde(default)]
    pub st: Value,
    #[serde(default)]
    pub at: Value,
    #[serde(default)]
    pub cmd: Value,
    #[serde(default)]
    pub ts: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ChatMessage {
    #[serde(rename = "msgId")]
    pub msg_id: String,
    #[serde(default)]
    pub ts: i64,
    #[serde(rename = "isSelf", default)]
    pub is_self: bool,
    #[serde(default)]
    pub from: String,
    #[serde(rename = "fromName", default)]
    pub from_name: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub thumb: String,
    #[serde(default)]
    pub sticker: Option<StickerRef>,
    #[serde(default)]
    pub link: Option<LinkCard>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<RawMsgMeta>,
}

impl ChatMessage {
    pub fn to_ui_json(&self) -> Value {
        let can_react = self
            .raw
            .as_ref()
            .map(|r| !r.cli_msg_id.is_empty() && r.cli_msg_id != "0")
            .unwrap_or(false);
        json!({
            "msgId": self.msg_id,
            "ts": self.ts,
            "isSelf": self.is_self,
            "from": self.from,
            "fromName": self.from_name,
            "text": self.text,
            "image": self.image,
            "thumb": self.thumb,
            "sticker": self.sticker,
            "link": self.link,
            "reactors": self.reactors,
            "canReact": can_react,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ThreadData {
    pub key: String,
    pub id: String,
    #[serde(rename = "isGroup", default)]
    pub is_group: bool,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub avatar: String,
    #[serde(rename = "memberCount", default)]
    pub member_count: u32,
    #[serde(rename = "memberIds", default)]
    pub member_ids: Vec<String>,
    #[serde(rename = "lastTs", default)]
    pub last_ts: i64,
    #[serde(rename = "lastText", default)]
    pub last_text: String,
    #[serde(default)]
    pub unread: u32,
    #[serde(rename = "readTs", default)]
    pub read_ts: i64,
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UserProfile {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub avatar: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MeProfile {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub avatar: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreData {
    #[serde(default)]
    pub threads: HashMap<String, ThreadData>,
    #[serde(default = "default_settings")]
    pub settings: Map<String, Value>,
    #[serde(default)]
    pub me: Option<MeProfile>,
    #[serde(rename = "lastOnline", default)]
    pub last_online: i64,
    #[serde(default)]
    pub stickers: HashMap<String, StickerRef>,
    #[serde(default)]
    pub users: HashMap<String, UserProfile>,
}

pub fn default_quick_replies() -> Value {
    json!([
        {
            "key": "/donehinh",
            "text": "Dạ hình của anh chị đã về tới stu em rồi ạ, anh chị ghé em kiểm tra và nhận hình nhé ạ. Mình ghé em từ 11h - 21h ạ. Em cảm ơn mình nhiều"
        }
    ])
}

fn default_settings() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("bubblePos".into(), Value::Null);
    m.insert("openTabs".into(), json!([]));
    m.insert("activeTab".into(), Value::Null);
    m.insert("selectedLabels".into(), json!([]));
    m.insert("syncLaunch".into(), json!(true));
    m.insert("syncClose".into(), json!(true));
    m.insert("alwaysOnTopChat".into(), json!(true));
    m
}

impl Default for StoreData {
    fn default() -> Self {
        Self {
            threads: HashMap::new(),
            settings: default_settings(),
            me: None,
            last_online: 0,
            stickers: HashMap::new(),
            users: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Credentials {
    pub cookie: Value,
    pub imei: String,
    #[serde(rename = "userAgent")]
    pub user_agent: String,
}

pub struct Store {
    pub dir: PathBuf,
    pub data_file: PathBuf,
    pub rust_cred_file: PathBuf,
    pub electron_cred_file: PathBuf,
    pub data: StoreData,
    save_pending: bool,
}

impl Store {
    pub fn user_data_dir() -> PathBuf {
        #[cfg(target_os = "windows")]
        {
            let appdata = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
            PathBuf::from(appdata).join("bong-bong-chat")
        }
        #[cfg(target_os = "macos")]
        {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("bong-bong-chat")
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            PathBuf::from(home).join(".config").join("bong-bong-chat")
        }
    }

    pub fn load_new() -> Arc<Mutex<Self>> {
        let dir = Self::user_data_dir();
        let _ = fs::create_dir_all(&dir);
        let data_file = dir.join("data.json");
        let rust_cred_file = dir.join("session_rust.bin");
        let electron_cred_file = dir.join("session.bin");

        let mut data = StoreData::default();
        if let Ok(raw_str) = fs::read_to_string(&data_file) {
            if let Ok(mut parsed) = serde_json::from_str::<StoreData>(&raw_str) {
                for (k, v) in default_settings() {
                    parsed.settings.entry(k).or_insert(v);
                }
                for t in parsed.threads.values_mut() {
                    if t.messages.len() > MAX_MSG_PER_THREAD {
                        let drop_n = t.messages.len() - MAX_MSG_PER_THREAD;
                        t.messages.drain(0..drop_n);
                    }
                }
                data = parsed;
            }
        }

        Arc::new(Mutex::new(Self {
            dir,
            data_file,
            rust_cred_file,
            electron_cred_file,
            data,
            save_pending: false,
        }))
    }

    pub fn get_bool(&self, key: &str, default: bool) -> bool {
        self.data
            .settings
            .get(key)
            .and_then(|v| v.as_bool())
            .unwrap_or(default)
    }

    pub fn open_tabs(&self) -> Vec<String> {
        self.data
            .settings
            .get("openTabs")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn active_tab(&self) -> Option<String> {
        self.data
            .settings
            .get("activeTab")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    }

    pub fn selected_labels(&self) -> Vec<i64> {
        self.data
            .settings
            .get("selectedLabels")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|x| x.as_i64()).collect())
            .unwrap_or_default()
    }

    pub fn ensure_thread(&mut self, key: &str, is_group: bool) -> &mut ThreadData {
        self.data
            .threads
            .entry(key.to_string())
            .or_insert_with(|| ThreadData {
                key: key.to_string(),
                id: if is_group && key.starts_with('g') {
                    key[1..].to_string()
                } else {
                    key.to_string()
                },
                is_group,
                ..Default::default()
            })
    }

    pub fn add_message(&mut self, key: &str, is_group: bool, msg: ChatMessage) -> bool {
        let t = self.ensure_thread(key, is_group);
        if let Some(existing) = t.messages.iter_mut().find(|m| m.msg_id == msg.msg_id) {
            if msg.raw.is_some() && existing.raw.is_none() {
                existing.raw = msg.raw;
            }
            return false;
        }
        if msg.ts >= t.last_ts {
            t.last_ts = msg.ts;
            t.last_text = if msg.is_self {
                format!("Bạn: {}", msg.text)
            } else {
                msg.text.clone()
            };
        }
        let need_sort = t
            .messages
            .last()
            .map(|last| msg.ts < last.ts)
            .unwrap_or(false);
        t.messages.push(msg);
        if need_sort {
            t.messages.sort_by_key(|m| m.ts);
        }
        if t.messages.len() > MAX_MSG_PER_THREAD {
            let excess = t.messages.len() - MAX_MSG_PER_THREAD;
            t.messages.drain(0..excess);
        }
        true
    }

    pub fn flush_now(&mut self) {
        self.save_pending = false;
        let _ = fs::create_dir_all(&self.dir);
        let tmp = self.data_file.with_extension("json.tmp");
        if let Ok(bytes) = serde_json::to_vec(&self.data) {
            if fs::write(&tmp, bytes).is_ok() {
                let _ = fs::rename(&tmp, &self.data_file);
            }
        }
    }

    pub fn schedule_save(store: &Arc<Mutex<Self>>) {
        let st_clone = Arc::clone(store);
        tokio::spawn(async move {
            {
                let mut g = st_clone.lock().await;
                if g.save_pending {
                    return;
                }
                g.save_pending = true;
            }
            tokio::time::sleep(Duration::from_millis(900)).await;
            let mut g = st_clone.lock().await;
            if g.save_pending {
                g.flush_now();
            }
        });
    }

    // ---------- Bảo mật & Di chuyển Phiên đăng nhập (DPAPI) ----------
    pub fn save_credentials(&self, cred: &Credentials) {
        let _ = fs::create_dir_all(&self.dir);
        let Ok(json_bytes) = serde_json::to_vec(cred) else {
            return;
        };
        #[cfg(target_os = "windows")]
        {
            if let Some(enc) = dpapi_protect(&json_bytes) {
                let mut out = b"RDP1".to_vec();
                out.extend_from_slice(&enc);
                let _ = fs::write(&self.rust_cred_file, out);
                return;
            }
        }
        let _ = fs::write(&self.rust_cred_file, json_bytes);
    }

    pub fn load_credentials(&self) -> Option<Credentials> {
        // 1. Đọc từ session_rust.bin
        if let Ok(buf) = fs::read(&self.rust_cred_file) {
            #[cfg(target_os = "windows")]
            if buf.starts_with(b"RDP1") {
                if let Some(dec) = dpapi_unprotect(&buf[4..]) {
                    if let Ok(c) = serde_json::from_slice::<Credentials>(&dec) {
                        return Some(c);
                    }
                }
            }
            if let Ok(c) = serde_json::from_slice::<Credentials>(&buf) {
                return Some(c);
            }
        }

        // 2. Tự động di chuyển phiên đăng nhập có sẵn từ bản Electron (session.bin + Local State)
        if let Some(migrated) = migrate_electron_credentials(&self.dir, &self.electron_cred_file) {
            self.save_credentials(&migrated);
            return Some(migrated);
        }
        None
    }

    pub fn clear_credentials(&self) {
        let _ = fs::remove_file(&self.rust_cred_file);
        let _ = fs::remove_file(&self.electron_cred_file);
    }
}

fn migrate_electron_credentials(dir: &Path, cred_file: &Path) -> Option<Credentials> {
    let buf = fs::read(cred_file).ok()?;
    if let Ok(c) = serde_json::from_slice::<Credentials>(&buf) {
        return Some(c);
    }
    #[cfg(target_os = "windows")]
    if buf.starts_with(b"v10") && buf.len() > 3 + 12 + 16 {
        let ls_str = fs::read_to_string(dir.join("Local State")).ok()?;
        let ls_val: Value = serde_json::from_str(&ls_str).ok()?;
        let ek_b64 = ls_val
            .get("os_crypt")?
            .get("encrypted_key")?
            .as_str()?;
        let ek_raw = B64.decode(ek_b64).ok()?;
        if !ek_raw.starts_with(b"DPAPI") {
            return None;
        }
        let master_key = dpapi_unprotect(&ek_raw[5..])?;
        if master_key.len() != 32 {
            return None;
        }
        let cipher = Aes256Gcm::new_from_slice(&master_key).ok()?;
        let nonce = Nonce::from_slice(&buf[3..15]);
        let plain = cipher.decrypt(nonce, &buf[15..]).ok()?;
        return serde_json::from_slice::<Credentials>(&plain).ok();
    }
    #[cfg(not(target_os = "windows"))]
    let _ = dir;
    None
}

#[cfg(target_os = "windows")]
fn dpapi_protect(data: &[u8]) -> Option<Vec<u8>> {
    use std::ptr::null_mut;
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{CryptProtectData, CRYPT_INTEGER_BLOB},
    };
    unsafe {
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        };
        let ok = CryptProtectData(&in_blob, null_mut(), null_mut(), null_mut(), null_mut(), 0, &mut out_blob);
        if ok == 0 || out_blob.pbData.is_null() {
            return None;
        }
        let out = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec();
        LocalFree(out_blob.pbData as *mut _);
        Some(out)
    }
}

#[cfg(target_os = "windows")]
fn dpapi_unprotect(data: &[u8]) -> Option<Vec<u8>> {
    use std::ptr::null_mut;
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB},
    };
    unsafe {
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        };
        let ok = CryptUnprotectData(&in_blob, null_mut(), null_mut(), null_mut(), null_mut(), 0, &mut out_blob);
        if ok == 0 || out_blob.pbData.is_null() {
            return None;
        }
        let out = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec();
        LocalFree(out_blob.pbData as *mut _);
        Some(out)
    }
}
