use crate::{
    store::{ChatMessage, LinkCard, MeProfile, RawMsgMeta, StickerRef, Store, ThreadData, UserProfile},
    zalo_crypto::decode_event_data,
    zalo_http::{
        login_with_credentials, now_ms, run_qr_login, val_to_string, PasteImageInput, QrLoginProgress, ZaloSession,
    },
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::{mpsc, watch, Mutex};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{client::IntoClientRequest, http::HeaderValue, Message as WsMsg},
};
use url::Url;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LabelItem {
    pub id: i64,
    pub text: String,
    pub color: Value,
    #[serde(default)]
    pub emoji: String,
    pub conversations: Vec<String>,
}

pub type EventCallback = Arc<dyn Fn(&str, Value) + Send + Sync>;

pub struct ZaloService {
    pub store: Arc<Mutex<Store>>,
    pub session: Mutex<Option<ZaloSession>>,
    pub status: Mutex<String>,
    pub status_msg: Mutex<String>,
    pub qr: Mutex<Option<String>>,
    pub labels: Mutex<Vec<LabelItem>>,
    pub other_keys: Mutex<HashSet<String>>,
    pub pinned: Mutex<HashSet<String>>,
    pub active_key: Mutex<Option<String>>,
    pub history_loaded: Mutex<HashSet<String>>,
    pending_users: Mutex<HashSet<String>>,
    pending_groups: Mutex<HashSet<String>>,
    flush_scheduled: std::sync::atomic::AtomicBool,
    gen: AtomicU64,
    qr_cancel_tx: Mutex<Option<watch::Sender<bool>>>,
    ws_stop_tx: Mutex<Option<watch::Sender<bool>>>,
    last_dup_at: AtomicU64,
    on_event: EventCallback,
}

impl ZaloService {
    pub fn new(store: Arc<Mutex<Store>>, on_event: EventCallback) -> Arc<Self> {
        Arc::new(Self {
            store,
            session: Mutex::new(None),
            status: Mutex::new("idle".into()),
            status_msg: Mutex::new(String::new()),
            qr: Mutex::new(None),
            labels: Mutex::new(Vec::new()),
            other_keys: Mutex::new(HashSet::new()),
            pinned: Mutex::new(HashSet::new()),
            active_key: Mutex::new(None),
            history_loaded: Mutex::new(HashSet::new()),
            pending_users: Mutex::new(HashSet::new()),
            pending_groups: Mutex::new(HashSet::new()),
            flush_scheduled: std::sync::atomic::AtomicBool::new(false),
            gen: AtomicU64::new(0),
            qr_cancel_tx: Mutex::new(None),
            ws_stop_tx: Mutex::new(None),
            last_dup_at: AtomicU64::new(0),
            on_event,
        })
    }

    async fn emit_state(&self, status: &str, message: Option<String>, extra: Option<Value>) {
        *self.status.lock().await = status.to_string();
        *self.status_msg.lock().await = message.clone().unwrap_or_default();
        let me = self.store.lock().await.data.me.clone();
        let mut obj = serde_json::Map::new();
        obj.insert("status".into(), json!(status));
        if let Some(m) = message {
            if !m.is_empty() {
                obj.insert("message".into(), json!(m));
            }
        }
        obj.insert("me".into(), serde_json::to_value(me).unwrap_or(Value::Null));
        if let Some(Value::Object(ex)) = extra {
            for (k, v) in ex {
                obj.insert(k, v);
            }
        }
        (self.on_event)("zalo:state", Value::Object(obj));
    }

    async fn teardown_current(&self) -> u64 {
        let g = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(tx) = self.qr_cancel_tx.lock().await.take() {
            let _ = tx.send(true);
        }
        if let Some(tx) = self.ws_stop_tx.lock().await.take() {
            let _ = tx.send(true);
        }
        *self.session.lock().await = None;
        g
    }

    pub fn start_background(self: &Arc<Self>) {
        Self::spawn_connect_after(Arc::clone(self), 0, 0, None);
    }

    pub fn reconnect_now(self: &Arc<Self>) {
        self.last_dup_at.store(0, Ordering::SeqCst);
        Self::spawn_connect_after(Arc::clone(self), 0, 0, None);
    }

    fn spawn_connect_after(svc: Arc<Self>, delay_ms: u64, attempt: u32, expected_gen: Option<u64>) {
        let fut: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> = Box::pin(async move {
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            if let Some(g) = expected_gen {
                if svc.gen.load(Ordering::SeqCst) != g {
                    return;
                }
            }
            svc.connect_saved(attempt).await;
        });
        tokio::spawn(fut);
    }

    async fn connect_saved(self: &Arc<Self>, attempt: u32) {
        let cred_opt = self.store.lock().await.load_credentials();
        let Some(cred) = cred_opt else {
            self.teardown_current().await;
            self.emit_state("logged_out", None, None).await;
            return;
        };

        let my_gen = self.teardown_current().await;
        self.emit_state(
            if attempt > 0 { "reconnecting" } else { "connecting" },
            if attempt > 0 {
                Some("Đang tự động làm mới kết nối Zalo...".into())
            } else {
                None
            },
            None,
        )
        .await;

        match login_with_credentials(&cred).await {
            Ok(sess) => {
                if self.gen.load(Ordering::SeqCst) != my_gen {
                    return;
                }
                self.on_logged_in(sess, my_gen).await;
            }
            Err(err) => {
                if self.gen.load(Ordering::SeqCst) != my_gen {
                    return;
                }
                let low = err.to_lowercase();
                let is_net = low.contains("network")
                    || low.contains("timeout")
                    || low.contains("timed out")
                    || low.contains("http 50")
                    || low.contains("connect");
                if is_net {
                    self.schedule_reconnect(my_gen, attempt + 1, "Mất mạng tạm thời, đang tự kết nối lại...").await;
                } else {
                    self.emit_state(
                        "logged_out",
                        Some("Phiên đăng nhập đã hết hạn, vui lòng quét QR lại.".into()),
                        None,
                    )
                    .await;
                }
            }
        }
    }

    async fn schedule_reconnect(self: &Arc<Self>, expected_gen: u64, next_attempt: u32, msg: &str) {
        if self.gen.load(Ordering::SeqCst) != expected_gen {
            return;
        }
        let delays = [1500u64, 3000, 6000, 12000, 20000];
        let delay = delays[(next_attempt.saturating_sub(1) as usize).min(delays.len() - 1)];
        self.emit_state("reconnecting", Some(msg.to_string()), None).await;
        Self::spawn_connect_after(Arc::clone(self), delay, next_attempt, Some(expected_gen));
    }

    pub async fn start_qr_login(self: &Arc<Self>) {
        let my_gen = self.teardown_current().await;
        let (tx, rx) = watch::channel(false);
        *self.qr_cancel_tx.lock().await = Some(tx);
        self.emit_state("qr_loading", None, None).await;

        let svc_prog = Arc::clone(self);
        let res = run_qr_login(rx, move |evt| {
            let s = Arc::clone(&svc_prog);
            tokio::spawn(async move {
                if s.gen.load(Ordering::SeqCst) != my_gen {
                    return;
                }
                match evt {
                    QrLoginProgress::Generated(img) => {
                        *s.qr.lock().await = Some(img.clone());
                        s.emit_state("qr", None, Some(json!({ "qr": img }))).await;
                    }
                    QrLoginProgress::Expired => {
                        s.emit_state("qr_loading", Some("Mã QR hết hạn, đang tạo mã mới...".into()), None)
                            .await;
                    }
                    QrLoginProgress::Scanned { name, avatar } => {
                        s.emit_state("scanned", None, Some(json!({ "name": name, "avatar": avatar })))
                            .await;
                    }
                    QrLoginProgress::Declined => {
                        s.emit_state(
                            "logged_out",
                            Some("Bạn đã từ chối đăng nhập trên điện thoại.".into()),
                            None,
                        )
                        .await;
                    }
                }
            });
        })
        .await;

        if self.gen.load(Ordering::SeqCst) != my_gen {
            return;
        }
        match res {
            Ok((cred, sess)) => {
                self.store.lock().await.save_credentials(&cred);
                self.on_logged_in(sess, my_gen).await;
            }
            Err(e) => {
                if !e.contains("huỷ") {
                    self.emit_state("logged_out", Some(format!("Đăng nhập thất bại: {}", e)), None)
                        .await;
                }
            }
        }
    }

    pub async fn logout(&self) {
        self.teardown_current().await;
        self.store.lock().await.clear_credentials();
        self.emit_state("logged_out", None, None).await;
    }

    pub async fn stop(&self) {
        if *self.status.lock().await == "connected" {
            let mut st = self.store.lock().await;
            st.data.last_online = now_ms();
            st.flush_now();
        }
        self.teardown_current().await;
    }

    async fn on_logged_in(self: &Arc<Self>, sess: ZaloSession, my_gen: u64) {
        if self.gen.load(Ordering::SeqCst) != my_gen {
            return;
        }
        *self.session.lock().await = Some(sess.clone());

        if let Ok(info) = sess.fetch_account_info().await {
            let p = info.get("profile").unwrap_or(&info);
            let id = {
                let uid = val_to_string(p.get("userId"));
                if uid.is_empty() {
                    sess.uid.clone()
                } else {
                    uid
                }
            };
            let name = p
                .get("displayName")
                .or_else(|| p.get("zaloName"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let avatar = p
                .get("avatar")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            {
                let mut st = self.store.lock().await;
                st.data.me = Some(MeProfile { id, name, avatar });
            }
            Store::schedule_save(&self.store);
        }

        let (stop_tx, stop_rx) = watch::channel(false);
        *self.ws_stop_tx.lock().await = Some(stop_tx);

        // Khởi chạy WebSocket Listener
        let svc_ws = Arc::clone(self);
        let sess_ws = sess.clone();
        tokio::spawn(async move {
            svc_ws.run_ws_loop(sess_ws, my_gen, stop_rx).await;
        });

        // Tải nhãn, mục Khác, ghim hội thoại & định kỳ 5 phút
        let svc_bg = Arc::clone(self);
        tokio::spawn(async move {
            svc_bg.refresh_metadata().await;
            svc_bg.queue_missing_profiles().await;
            let mut interval = tokio::time::interval(Duration::from_secs(300));
            interval.tick().await;
            loop {
                interval.tick().await;
                if svc_bg.gen.load(Ordering::SeqCst) != my_gen {
                    break;
                }
                svc_bg.refresh_metadata().await;
            }
        });
    }

    async fn run_ws_loop(
        self: &Arc<Self>,
        sess: ZaloSession,
        my_gen: u64,
        mut stop_rx: watch::Receiver<bool>,
    ) {
        let Ok(ws_full_url) = sess.make_url(&sess.ws_urls[0], &[("t", &now_ms().to_string())]) else {
            return;
        };
        let Ok(parsed_url) = Url::parse(&ws_full_url) else {
            return;
        };
        let Ok(mut req) = ws_full_url.as_str().into_client_request() else {
            return;
        };
        {
            let h = req.headers_mut();
            h.insert("Origin", HeaderValue::from_static("https://chat.zalo.me"));
            h.insert("Cache-Control", HeaderValue::from_static("no-cache"));
            h.insert("Pragma", HeaderValue::from_static("no-cache"));
            h.insert("Accept-Language", HeaderValue::from_static("en-US,en;q=0.9"));
            if let Ok(ua_hv) = HeaderValue::from_str(&sess.user_agent) {
                h.insert("User-Agent", ua_hv);
            }
            let cookie_str = sess.cookies.header_for_url(&parsed_url);
            if !cookie_str.is_empty() {
                if let Ok(c_hv) = HeaderValue::from_str(&cookie_str) {
                    h.insert("Cookie", c_hv);
                }
            }
        }

        let ws_stream = match connect_async(req).await {
            Ok((s, _)) => s,
            Err(_) => {
                self.schedule_reconnect(my_gen, 1, "Không mở được kết nối WebSocket, đang thử lại...")
                    .await;
                return;
            }
        };

        if self.gen.load(Ordering::SeqCst) != my_gen {
            return;
        }
        self.emit_state("connected", None, None).await;
        {
            let mut st = self.store.lock().await;
            if st.data.last_online == 0 {
                st.data.last_online = now_ms();
            }
        }
        Store::schedule_save(&self.store);

        let (mut ws_write, mut ws_read) = ws_stream.split();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();

        // Task ghi gói nhị phân ra WebSocket
        let write_task = tokio::spawn(async move {
            while let Some(pkt) = out_rx.recv().await {
                if ws_write.send(WsMsg::Binary(pkt.into())).await.is_err() {
                    break;
                }
            }
            let _ = ws_write.close().await;
        });

        let ping_ms = sess
            .settings
            .get("features")
            .and_then(|f| f.get("socket"))
            .and_then(|s| s.get("ping_interval"))
            .and_then(|p| p.as_u64())
            .unwrap_or(180_000)
            .max(30_000);

        let mut ping_timer = tokio::time::interval(Duration::from_millis(ping_ms));
        ping_timer.tick().await;
        let mut online_timer = tokio::time::interval(Duration::from_secs(60));
        online_timer.tick().await;

        let mut cipher_key: Option<String> = None;
        let mut req_counter: u64 = 0;
        let close_code: u16;

        loop {
            tokio::select! {
                _ = stop_rx.changed() => {
                    if *stop_rx.borrow() {
                        close_code = 0; // Đóng chủ động
                        break;
                    }
                }
                _ = ping_timer.tick() => {
                    if cipher_key.is_some() {
                        let pkt = encode_ws_frame(1, 2, 1, &json!({ "eventId": now_ms() }));
                        let _ = out_tx.send(pkt);
                    }
                }
                _ = online_timer.tick() => {
                    self.store.lock().await.data.last_online = now_ms();
                    Store::schedule_save(&self.store);
                }
                msg_opt = ws_read.next() => {
                    match msg_opt {
                        Some(Ok(WsMsg::Binary(bin))) => {
                            if bin.len() < 4 {
                                continue;
                            }
                            let ver = bin[0];
                            let cmd = u16::from_le_bytes([bin[1], bin[2]]);
                            let sub = bin[3];
                            if ver == 1 && cmd == 3000 && sub == 0 {
                                close_code = 3000;
                                break;
                            }
                            let Ok(body_str) = std::str::from_utf8(&bin[4..]) else { continue; };
                            if body_str.is_empty() {
                                continue;
                            }
                            let Ok(parsed) = serde_json::from_str::<Value>(body_str) else { continue; };

                            if ver == 1 && cmd == 1 && sub == 1 {
                                if let Some(k) = parsed.get("key").and_then(|v| v.as_str()) {
                                    cipher_key = Some(k.to_string());
                                    // Sau khi có cipher_key -> lấy tin nhắn đến lúc app tắt
                                    let p_u = encode_ws_frame(1, 510, 1, &json!({
                                        "first": true,
                                        "lastId": Value::Null,
                                        "preIds": [],
                                        "req_id": format!("req_{}", req_counter),
                                    }));
                                    req_counter += 1;
                                    let p_g = encode_ws_frame(1, 511, 1, &json!({
                                        "first": true,
                                        "lastId": Value::Null,
                                        "preIds": [],
                                        "req_id": format!("req_{}", req_counter),
                                    }));
                                    req_counter += 1;
                                    let _ = out_tx.send(p_u);
                                    let _ = out_tx.send(p_g);
                                }
                                continue;
                            }

                            self.dispatch_ws_packet(&sess.uid, ver, cmd, sub, &parsed, cipher_key.as_deref()).await;
                        }
                        Some(Ok(WsMsg::Close(frame_opt))) => {
                            close_code = frame_opt.map(|f| u16::from(f.code)).unwrap_or(1000);
                            break;
                        }
                        Some(Ok(_)) => {}
                        Some(Err(_)) | None => {
                            close_code = 1006;
                            break;
                        }
                    }
                }
            }
        }

        drop(out_tx);
        write_task.abort();

        if self.gen.load(Ordering::SeqCst) != my_gen || close_code == 0 {
            return;
        }

        if close_code == 3003 {
            self.emit_state(
                "kicked",
                Some("Phiên bị ngắt từ thiết bị khác (3003). Bấm Kết nối lại để tiếp tục.".into()),
                None,
            )
            .await;
            return;
        }
        if close_code == 3000 {
            let now_s = (now_ms() / 1000) as u64;
            let prev_s = self.last_dup_at.swap(now_s, Ordering::SeqCst);
            if now_s.saturating_sub(prev_s) < 45 {
                self.emit_state(
                    "kicked",
                    Some("Tài khoản đang mở Zalo Web ở nơi khác (3000). Hãy đóng tab Zalo Web đó rồi bấm Kết nối lại.".into()),
                    None,
                )
                .await;
                return;
            }
            self.emit_state("reconnecting", Some("Đang đồng bộ lại kết nối Zalo...".into()), None)
                .await;
            Self::spawn_connect_after(Arc::clone(self), 3500, 1, Some(my_gen));
            return;
        }

        // NORMAL_CLOSURE (1000), AbnormalClosure (1006) -> tự đăng nhập làm mới phiên mượt mà
        self.schedule_reconnect(my_gen, 1, "Đang tự động làm mới kết nối Zalo...")
            .await;
    }

    async fn dispatch_ws_packet(
        self: &Arc<Self>,
        own_uid: &str,
        ver: u8,
        cmd: u16,
        sub: u8,
        parsed: &Value,
        cipher_key: Option<&str>,
    ) {
        if ver == 1 && (cmd == 501 || cmd == 551) && sub == 0 {
            if let Ok(dec) = decode_event_data(parsed, cipher_key) {
                if let Some(msgs) = dec.get("data").and_then(|d| d.get("msgs")).and_then(|m| m.as_array()) {
                    for m in msgs {
                        if m.get("content").and_then(|c| c.get("deleteMsg")).is_some() {
                            continue;
                        }
                        self.ingest_raw_msg(own_uid, m, false, false).await;
                    }
                }
            }
        } else if ver == 1 && cmd == 521 && sub == 0 {
            if let Ok(dec) = decode_event_data(parsed, cipher_key) {
                if let Some(msgs) = dec.get("data").and_then(|d| d.get("groupMsgs")).and_then(|m| m.as_array()) {
                    for m in msgs {
                        if m.get("content").and_then(|c| c.get("deleteMsg")).is_some() {
                            continue;
                        }
                        self.ingest_raw_msg(own_uid, m, true, false).await;
                    }
                }
            }
        } else if cmd == 510 && sub == 1 {
            if let Ok(dec) = decode_event_data(parsed, cipher_key) {
                if let Some(msgs) = dec.get("data").and_then(|d| d.get("msgs")).and_then(|m| m.as_array()) {
                    for m in msgs {
                        self.ingest_raw_msg(own_uid, m, false, true).await;
                    }
                }
            }
        } else if cmd == 511 && sub == 1 {
            if let Ok(dec) = decode_event_data(parsed, cipher_key) {
                if let Some(msgs) = dec.get("data").and_then(|d| d.get("groupMsgs")).and_then(|m| m.as_array()) {
                    for m in msgs {
                        self.ingest_raw_msg(own_uid, m, true, true).await;
                    }
                }
            }
        } else if cmd == 612 {
            if let Ok(dec) = decode_event_data(parsed, cipher_key) {
                let d = dec.get("data").unwrap_or(&Value::Null);
                if let Some(arr) = d.get("reacts").and_then(|v| v.as_array()) {
                    for r in arr {
                        self.ingest_reaction(own_uid, r, false).await;
                    }
                }
                if let Some(arr) = d.get("reactGroups").and_then(|v| v.as_array()) {
                    for r in arr {
                        self.ingest_reaction(own_uid, r, true).await;
                    }
                }
            }
        }
    }

    async fn ingest_raw_msg(self: &Arc<Self>, own_uid: &str, raw_d: &Value, is_group: bool, is_old: bool) {
        let Some((key, chat_msg)) = parse_zalo_message(own_uid, raw_d, is_group) else {
            return;
        };
        let active_key = self.active_key.lock().await.clone();
        let mut need_profile_id: Option<(String, bool)> = None;
        let mut need_sender_uid: Option<String> = None;
        let mut should_mark_read = false;

        let summary_opt = {
            let mut st = self.store.lock().await;
            let is_new = st.add_message(&key, is_group, chat_msg.clone());
            if !is_new {
                Store::schedule_save(&self.store);
                return;
            }
            let last_online = st.data.last_online;
            let t = st.data.threads.get_mut(&key).unwrap();
            if !chat_msg.is_self && !is_old && active_key.as_deref() != Some(key.as_str()) {
                t.unread += 1;
            } else if !chat_msg.is_self && is_old && last_online > 0 && chat_msg.ts > last_online {
                if chat_msg.ts > t.read_ts && active_key.as_deref() != Some(key.as_str()) {
                    t.unread += 1;
                }
            } else if !chat_msg.is_self && active_key.as_deref() == Some(key.as_str()) {
                should_mark_read = true;
            }
            if t.name.is_empty() || t.avatar.is_empty() || (t.is_group && t.member_count == 0) {
                need_profile_id = Some((t.id.clone(), t.is_group));
            }
            let t_clone = t.clone();
            if is_group && !chat_msg.is_self && !st.data.users.contains_key(&chat_msg.from) {
                need_sender_uid = Some(chat_msg.from.clone());
            }
            let pinned = self.pinned.lock().await;
            Some(thread_summary(&t_clone, &st.data.users, &pinned))
        };

        Store::schedule_save(&self.store);

        if should_mark_read {
            self.mark_read(&key).await;
        }
        if let Some((pid, is_grp)) = need_profile_id {
            self.queue_profile(&pid, is_grp).await;
        }
        if let Some(suid) = need_sender_uid {
            self.queue_profile(&suid, false).await;
        }

        if self.is_other(&key).await {
            return;
        }
        if let Some(sum) = summary_opt {
            (self.on_event)(
                "zalo:message",
                json!({
                    "key": key,
                    "msg": chat_msg.to_ui_json(),
                    "thread": sum,
                    "isOld": is_old,
                }),
            );
        }
    }

    async fn ingest_reaction(&self, own_uid: &str, r: &Value, is_group: bool) {
        let mut uid_from = val_to_string(r.get("uidFrom"));
        let mut id_to = val_to_string(r.get("idTo"));
        let is_self = uid_from == "0";
        if id_to == "0" {
            id_to = own_uid.to_string();
        }
        if uid_from == "0" {
            uid_from = own_uid.to_string();
        }
        let thread_id = if is_group || is_self { &id_to } else { &uid_from };
        let key = if is_group {
            format!("g{}", thread_id)
        } else {
            thread_id.clone()
        };

        let content_val = match r.get("content") {
            Some(Value::String(s)) => serde_json::from_str::<Value>(s).unwrap_or(Value::Null),
            Some(v) => v.clone(),
            None => Value::Null,
        };
        let r_icon = content_val.get("rIcon").and_then(|v| v.as_str()).unwrap_or("");
        let Some(r_msgs) = content_val.get("rMsg").and_then(|v| v.as_array()) else {
            return;
        };

        let mut events = Vec::new();
        {
            let mut st = self.store.lock().await;
            let from_id = if is_self {
                st.data
                    .me
                    .as_ref()
                    .map(|m| m.id.clone())
                    .unwrap_or_else(|| "me".into())
            } else {
                uid_from
            };
            if let Some(t) = st.data.threads.get_mut(&key) {
                for rm in r_msgs {
                    let g_id = val_to_string(rm.get("gMsgID"));
                    if let Some(m) = t.messages.iter_mut().find(|x| x.msg_id == g_id) {
                        if r_icon == "/-heart" {
                            if !m.reactors.contains(&from_id) {
                                m.reactors.push(from_id.clone());
                            }
                        } else if r_icon.is_empty() {
                            m.reactors.retain(|x| x != &from_id);
                        } else {
                            continue;
                        }
                        events.push((m.msg_id.clone(), m.reactors.clone()));
                    }
                }
            }
        }
        if !events.is_empty() {
            Store::schedule_save(&self.store);
            for (mid, reactors) in events {
                (self.on_event)(
                    "zalo:reaction",
                    json!({ "key": key, "msgId": mid, "reactors": reactors }),
                );
            }
        }
    }

    pub async fn is_other(&self, key: &str) -> bool {
        if self.store.lock().await.get_bool("showOthers", false) {
            return false;
        }
        self.other_keys.lock().await.contains(key)
    }

    pub async fn list_threads(&self) -> Vec<Value> {
        let st = self.store.lock().await;
        let show_others = st.get_bool("showOthers", false);
        let others = self.other_keys.lock().await;
        let pinned = self.pinned.lock().await;

        let mut list: Vec<(bool, i64, Value)> = st
            .data
            .threads
            .values()
            .filter(|t| show_others || !others.contains(&t.key))
            .map(|t| {
                let is_pin = pinned.contains(&t.key);
                (is_pin, t.last_ts, thread_summary(t, &st.data.users, &pinned))
            })
            .collect();
        list.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        list.into_iter().map(|(_, _, v)| v).collect()
    }

    pub async fn unread_threads_filtered(&self) -> Vec<Value> {
        let selected = self.store.lock().await.selected_labels();
        let allowed: Option<HashSet<String>> = if selected.is_empty() {
            None
        } else {
            let mut set = HashSet::new();
            for l in self.labels.lock().await.iter() {
                if selected.contains(&l.id) {
                    for k in &l.conversations {
                        set.insert(k.clone());
                    }
                }
            }
            Some(set)
        };

        self.list_threads()
            .await
            .into_iter()
            .filter(|t| {
                let u = t.get("unread").and_then(|v| v.as_u64()).unwrap_or(0);
                if u == 0 {
                    return false;
                }
                if let Some(ref a) = allowed {
                    let k = t.get("key").and_then(|v| v.as_str()).unwrap_or("");
                    a.contains(k)
                } else {
                    true
                }
            })
            .collect()
    }

    pub async fn is_allowed_by_labels(&self, key: &str) -> bool {
        let selected = self.store.lock().await.selected_labels();
        if selected.is_empty() {
            return true;
        }
        for l in self.labels.lock().await.iter() {
            if selected.contains(&l.id) && l.conversations.iter().any(|k| k == key) {
                return true;
            }
        }
        false
    }

    pub async fn refresh_metadata(self: &Arc<Self>) {
        let Some(sess) = self.session.lock().await.clone() else {
            return;
        };

        // 1. Nhãn phân loại
        if let Ok(raw_labels) = sess.get_labels().await {
            let mut parsed_labels = Vec::new();
            let mut missing_profiles = Vec::new();
            {
                let mut st = self.store.lock().await;
                for l in raw_labels {
                    let id = l.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                    let text = l.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let color = l.get("color").cloned().unwrap_or(json!(""));
                    let emoji = l.get("emoji").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let conversations: Vec<String> = l
                        .get("conversations")
                        .and_then(|v| v.as_array())
                        .map(|arr| arr.iter().map(|c| val_to_string(Some(c))).filter(|s| !s.is_empty()).collect())
                        .unwrap_or_default();
                    for key in &conversations {
                        let is_grp = key.starts_with('g');
                        let t = st.ensure_thread(key, is_grp);
                        if t.name.is_empty() || t.avatar.is_empty() {
                            missing_profiles.push((t.id.clone(), is_grp));
                        }
                    }
                    parsed_labels.push(LabelItem {
                        id,
                        text,
                        color,
                        emoji,
                        conversations,
                    });
                }
            }
            *self.labels.lock().await = parsed_labels.clone();
            (self.on_event)(
                "zalo:labels",
                serde_json::to_value(&parsed_labels).unwrap_or(json!([])),
            );
            for (pid, is_grp) in missing_profiles {
                self.queue_profile(&pid, is_grp).await;
            }
        }

        // 2. Mục Khác (Archived chats)
        if let Ok(res) = sess.get_archived_chat_list().await {
            let mut set = HashSet::new();
            if let Some(items) = res.get("items").and_then(|v| v.as_array()) {
                for it in items {
                    if it.is_string() || it.is_number() {
                        set.insert(val_to_string(Some(it)));
                        continue;
                    }
                    let id = ["id", "threadId", "convId", "userId", "groupId"]
                        .iter()
                        .map(|k| val_to_string(it.get(*k)))
                        .find(|s| !s.is_empty())
                        .unwrap_or_default();
                    if id.is_empty() {
                        continue;
                    }
                    let is_grp = it.get("type").and_then(|v| v.as_i64()) == Some(1)
                        || it.get("type").and_then(|v| v.as_str()) == Some("group")
                        || it.get("isGroup").and_then(|v| v.as_bool()) == Some(true)
                        || id.starts_with('g');
                    set.insert(if is_grp && !id.starts_with('g') {
                        format!("g{}", id)
                    } else {
                        id
                    });
                }
            }
            let keys_vec: Vec<String> = set.iter().cloned().collect();
            *self.other_keys.lock().await = set;
            (self.on_event)("zalo:others_internal", json!(keys_vec));
        }

        // 3. Hội thoại đã ghim
        if let Ok(res) = sess.get_pin_conversations().await {
            let mut set = HashSet::new();
            if let Some(arr) = res.get("conversations").and_then(|v| v.as_array()) {
                for c in arr {
                    let s = val_to_string(Some(c));
                    if !s.is_empty() {
                        set.insert(if let Some(stripped) = s.strip_prefix('u') {
                            stripped.to_string()
                        } else {
                            s
                        });
                    }
                }
            }
            *self.pinned.lock().await = set;
            (self.on_event)("zalo:threads", Value::Array(self.list_threads().await));
        }
    }

    async fn queue_missing_profiles(self: &Arc<Self>) {
        let missing: Vec<(String, bool)> = {
            let st = self.store.lock().await;
            st.data
                .threads
                .values()
                .filter(|t| t.name.is_empty() || t.avatar.is_empty())
                .map(|t| (t.id.clone(), t.is_group))
                .collect()
        };
        for (id, is_grp) in missing {
            self.queue_profile(&id, is_grp).await;
        }
    }

    pub async fn queue_profile(self: &Arc<Self>, id: &str, is_group: bool) {
        if id.is_empty() {
            return;
        }
        if is_group {
            self.pending_groups.lock().await.insert(id.to_string());
        } else {
            self.pending_users.lock().await.insert(id.to_string());
        }
        self.schedule_profile_flush();
    }

    fn schedule_profile_flush(self: &Arc<Self>) {
        if self.flush_scheduled.swap(true, Ordering::SeqCst) {
            return;
        }
        let svc = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(650)).await;
            svc.flush_scheduled.store(false, Ordering::SeqCst);
            svc.flush_profiles().await;
        });
    }

    async fn flush_profiles(self: &Arc<Self>) {
        let Some(sess) = self.session.lock().await.clone() else {
            return;
        };
        let users: Vec<String> = self.pending_users.lock().await.drain().collect();
        let groups: Vec<String> = self.pending_groups.lock().await.drain().collect();
        let mut updated_users: HashMap<String, UserProfile> = HashMap::new();
        let mut extra_member_uids: Vec<String> = Vec::new();

        for chunk in users.chunks(50) {
            if let Ok(res) = sess.get_user_info(chunk).await {
                if let Some(obj) = res.get("changed_profiles").and_then(|v| v.as_object()) {
                    let mut thread_updates = Vec::new();
                    {
                        let mut st = self.store.lock().await;
                        let pinned = self.pinned.lock().await;
                        for (k, p) in obj {
                            let uid = k.split('_').next().unwrap_or(k).to_string();
                            let name = p
                                .get("displayName")
                                .or_else(|| p.get("zaloName"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let avatar = p.get("avatar").and_then(|v| v.as_str()).unwrap_or("").to_string();
                            let prof = UserProfile {
                                name: name.clone(),
                                avatar: avatar.clone(),
                            };
                            st.data.users.insert(uid.clone(), prof.clone());
                            updated_users.insert(uid.clone(), prof);
                            if let Some(t) = st.data.threads.get_mut(&uid) {
                                if !name.is_empty() {
                                    t.name = name;
                                }
                                if !avatar.is_empty() {
                                    t.avatar = avatar;
                                }
                                let tc = t.clone();
                                thread_updates.push(thread_summary(&tc, &st.data.users, &pinned));
                            }
                        }
                    }
                    for sum in thread_updates {
                        (self.on_event)("zalo:thread", sum);
                    }
                }
            }
        }

        for chunk in groups.chunks(20) {
            if let Ok(res) = sess.get_group_info(chunk).await {
                if let Some(obj) = res.get("gridInfoMap").and_then(|v| v.as_object()) {
                    let mut thread_updates = Vec::new();
                    {
                        let mut st = self.store.lock().await;
                        let pinned = self.pinned.lock().await;
                        for (gid, g) in obj {
                            let mut mem_ids = Vec::new();
                            if let Some(mems) = g.get("currentMems").and_then(|v| v.as_array()) {
                                for m in mems {
                                    let mid = val_to_string(m.get("id"));
                                    if !mid.is_empty() {
                                        let mname = m
                                            .get("dName")
                                            .or_else(|| m.get("zaloName"))
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("")
                                            .to_string();
                                        let mavt = m.get("avatar").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                        st.data.users.insert(
                                            mid.clone(),
                                            UserProfile {
                                                name: mname,
                                                avatar: mavt,
                                            },
                                        );
                                        mem_ids.push(mid);
                                    }
                                }
                            }
                            if mem_ids.is_empty() {
                                if let Some(mv) = g.get("memVerList").and_then(|v| v.as_array()) {
                                    for s in mv {
                                        let raw_s = val_to_string(Some(s));
                                        if let Some(first) = raw_s.split('_').next() {
                                            if !first.is_empty() {
                                                mem_ids.push(first.to_string());
                                            }
                                        }
                                    }
                                }
                            }
                            let top4: Vec<String> = mem_ids.iter().take(4).cloned().collect();
                            for id in &top4 {
                                if !st.data.users.contains_key(id) {
                                    extra_member_uids.push(id.clone());
                                }
                            }
                            let key = format!("g{}", gid);
                            if let Some(t) = st.data.threads.get_mut(&key) {
                                if let Some(n) = g.get("name").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                                    t.name = n.to_string();
                                }
                                if let Some(a) = g
                                    .get("avt")
                                    .or_else(|| g.get("fullAvt"))
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.is_empty())
                                {
                                    t.avatar = a.to_string();
                                }
                                let total_m = g
                                    .get("totalMember")
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(mem_ids.len() as u64) as u32;
                                if total_m > 0 {
                                    t.member_count = total_m;
                                }
                                t.member_ids = top4;
                                let tc = t.clone();
                                thread_updates.push(thread_summary(&tc, &st.data.users, &pinned));
                            }
                        }
                    }
                    for sum in thread_updates {
                        (self.on_event)("zalo:thread", sum);
                    }
                }
            }
        }

        if !updated_users.is_empty() {
            (self.on_event)(
                "zalo:users",
                serde_json::to_value(&updated_users).unwrap_or(json!({})),
            );
            let group_refreshes = {
                let st = self.store.lock().await;
                let pinned = self.pinned.lock().await;
                st.data
                    .threads
                    .values()
                    .filter(|t| t.is_group && t.member_ids.iter().any(|id| updated_users.contains_key(id)))
                    .map(|t| thread_summary(t, &st.data.users, &pinned))
                    .collect::<Vec<_>>()
            };
            for sum in group_refreshes {
                (self.on_event)("zalo:thread", sum);
            }
        }

        if !extra_member_uids.is_empty() {
            {
                let mut pu = self.pending_users.lock().await;
                for uid in extra_member_uids {
                    pu.insert(uid);
                }
            }
            self.schedule_profile_flush();
        }
        Store::schedule_save(&self.store);
    }

    // ---------- Các thao tác gọi từ UI IPC ----------

    pub async fn get_users(self: &Arc<Self>, uids: Vec<String>) -> Value {
        let mut out = serde_json::Map::new();
        let mut missing = Vec::new();
        {
            let st = self.store.lock().await;
            for u in uids {
                if let Some(p) = st.data.users.get(&u) {
                    out.insert(u, serde_json::to_value(p).unwrap_or(Value::Null));
                } else {
                    missing.push(u);
                }
            }
        }
        for m in missing {
            self.queue_profile(&m, false).await;
        }
        Value::Object(out)
    }

    pub async fn get_messages(self: &Arc<Self>, key: &str) -> Vec<Value> {
        let (is_grp, tid, cur_len, need_prof) = {
            let st = self.store.lock().await;
            let Some(t) = st.data.threads.get(key) else {
                return Vec::new();
            };
            (
                t.is_group,
                t.id.clone(),
                t.messages.len(),
                t.is_group && t.member_count == 0,
            )
        };
        if need_prof {
            self.queue_profile(&tid, true).await;
        }
        let load_hist = if is_grp && cur_len < 20 {
            let mut hl = self.history_loaded.lock().await;
            if !hl.contains(key) {
                hl.insert(key.to_string());
                true
            } else {
                false
            }
        } else {
            false
        };

        if load_hist {
            if let Some(sess) = self.session.lock().await.clone() {
                if let Ok(res) = sess.get_group_chat_history(&tid, 50).await {
                    if let Some(arr) = res.get("groupMsgs").and_then(|v| v.as_array()) {
                        let mut st = self.store.lock().await;
                        for gm in arr {
                            if let Some((k, m)) = parse_zalo_message(&sess.uid, gm, true) {
                                st.add_message(&k, true, m);
                            }
                        }
                        drop(st);
                        Store::schedule_save(&self.store);
                    }
                }
            }
        }

        let st = self.store.lock().await;
        st.data
            .threads
            .get(key)
            .map(|t| t.messages.iter().map(|m| m.to_ui_json()).collect())
            .unwrap_or_default()
    }

    pub async fn mark_read(&self, key: &str) {
        let (had_unread, is_grp, last_in_raw, sum_opt) = {
            let mut st = self.store.lock().await;
            let pinned = self.pinned.lock().await;
            let Some(t) = st.data.threads.get_mut(key) else {
                return;
            };
            let had = t.unread;
            t.unread = 0;
            t.read_ts = now_ms();
            let last_in = t
                .messages
                .iter()
                .rev()
                .find(|m| !m.is_self && m.raw.is_some())
                .and_then(|m| m.raw.clone());
            let tc = t.clone();
            let sum = if had > 0 {
                Some(thread_summary(&tc, &st.data.users, &pinned))
            } else {
                None
            };
            (had > 0, tc.is_group, last_in, sum)
        };
        Store::schedule_save(&self.store);
        if let Some(sum) = sum_opt {
            (self.on_event)("zalo:thread", sum);
        }
        if had_unread {
            if let (Some(sess), Some(raw)) = (self.session.lock().await.clone(), last_in_raw) {
                tokio::spawn(async move {
                    let _ = sess.send_seen_event(&raw, is_grp).await;
                });
            }
        }
    }

    pub async fn toggle_pin(&self, key: &str) -> Result<bool, String> {
        let (tid, is_grp) = {
            let st = self.store.lock().await;
            let t = st.data.threads.get(key).ok_or("Không tìm thấy hội thoại")?;
            (t.id.clone(), t.is_group)
        };
        let pin = !self.pinned.lock().await.contains(key);
        if let Some(sess) = self.session.lock().await.clone() {
            sess.set_pinned_conversation(pin, &tid, is_grp).await?;
        }
        {
            let mut p = self.pinned.lock().await;
            if pin {
                p.insert(key.to_string());
            } else {
                p.remove(key);
            }
        }
        (self.on_event)("zalo:threads", Value::Array(self.list_threads().await));
        Ok(pin)
    }

    pub async fn send_text(&self, key: &str, text: &str) -> Result<Value, String> {
        let sess = self.session.lock().await.clone().ok_or("Chưa đăng nhập Zalo")?;
        let (tid, is_grp, me_id) = {
            let st = self.store.lock().await;
            let t = st.data.threads.get(key).ok_or("Không tìm thấy hội thoại")?;
            let mid = st.data.me.as_ref().map(|m| m.id.clone()).unwrap_or_default();
            (t.id.clone(), t.is_group, mid)
        };
        let res = sess.send_text(&tid, is_grp, text).await?;
        let msg_id = {
            let id = val_to_string(res.get("msgId"));
            if id.is_empty() {
                format!("local-{}", now_ms())
            } else {
                id
            }
        };
        let msg = ChatMessage {
            msg_id,
            ts: now_ms(),
            is_self: true,
            from: me_id,
            from_name: String::new(),
            text: text.to_string(),
            ..Default::default()
        };
        let ui_msg = msg.to_ui_json();
        let sum_opt = {
            let mut st = self.store.lock().await;
            if st.add_message(key, is_grp, msg) {
                let pinned = self.pinned.lock().await;
                let t = st.data.threads.get(key).unwrap();
                Some(thread_summary(t, &st.data.users, &pinned))
            } else {
                None
            }
        };
        Store::schedule_save(&self.store);
        if let Some(sum) = sum_opt {
            (self.on_event)(
                "zalo:message",
                json!({ "key": key, "msg": ui_msg, "thread": sum, "isOld": false }),
            );
        }
        Ok(ui_msg)
    }

    pub async fn send_images(&self, key: &str, text: &str, images: Vec<PasteImageInput>) -> Result<(), String> {
        let sess = self.session.lock().await.clone().ok_or("Chưa đăng nhập Zalo")?;
        let (tid, is_grp) = {
            let st = self.store.lock().await;
            let t = st.data.threads.get(key).ok_or("Không tìm thấy hội thoại")?;
            (t.id.clone(), t.is_group)
        };
        sess.upload_and_send_images(&tid, is_grp, text, &images).await
    }

    pub async fn sticker_details(&self, ids: Vec<i64>) -> Vec<StickerRef> {
        let mut need = Vec::new();
        {
            let st = self.store.lock().await;
            for id in &ids {
                if !st.data.stickers.contains_key(&id.to_string()) && !need.contains(id) {
                    need.push(*id);
                }
            }
        }
        if !need.is_empty() {
            if let Some(sess) = self.session.lock().await.clone() {
                let mut fetched = Vec::new();
                for sid in need {
                    if let Ok(detail) = sess.get_sticker_detail(sid).await {
                        fetched.push(detail);
                    }
                }
                if !fetched.is_empty() {
                    let mut st = self.store.lock().await;
                    for d in fetched {
                        st.data.stickers.insert(d.id.to_string(), d);
                    }
                    drop(st);
                    Store::schedule_save(&self.store);
                }
            }
        }
        let st = self.store.lock().await;
        ids.into_iter()
            .filter_map(|id| st.data.stickers.get(&id.to_string()).cloned())
            .collect()
    }

    pub async fn search_stickers(&self, kw: &str) -> Vec<StickerRef> {
        if kw.trim().is_empty() {
            return Vec::new();
        }
        let Some(sess) = self.session.lock().await.clone() else {
            return Vec::new();
        };
        let Ok(ids) = sess.search_sticker_ids(kw).await else {
            return Vec::new();
        };
        let top_ids: Vec<i64> = ids.into_iter().take(48).collect();
        self.sticker_details(top_ids).await
    }

    pub async fn send_sticker(&self, key: &str, s: StickerRef) -> Result<(), String> {
        let sess = self.session.lock().await.clone().ok_or("Chưa đăng nhập Zalo")?;
        let (tid, is_grp) = {
            let st = self.store.lock().await;
            let t = st.data.threads.get(key).ok_or("Không tìm thấy hội thoại")?;
            (t.id.clone(), t.is_group)
        };
        sess.send_sticker(&s, &tid, is_grp).await?;
        {
            let mut st = self.store.lock().await;
            let mut rec: Vec<StickerRef> = st
                .data
                .settings
                .get("recentStickers")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            rec.retain(|x| x.id != s.id);
            rec.insert(0, s);
            rec.truncate(24);
            st.data
                .settings
                .insert("recentStickers".into(), serde_json::to_value(rec).unwrap_or(json!([])));
        }
        Store::schedule_save(&self.store);
        Ok(())
    }

    pub async fn react_heart(&self, key: &str, msg_id: &str) -> Result<Vec<String>, String> {
        let sess = self.session.lock().await.clone().ok_or("Chưa đăng nhập Zalo")?;
        let (tid, is_grp, cli_id, me_id) = {
            let st = self.store.lock().await;
            let t = st.data.threads.get(key).ok_or("Không tìm thấy hội thoại")?;
            let m = t
                .messages
                .iter()
                .find(|x| x.msg_id == msg_id)
                .ok_or("Không tìm thấy tin nhắn")?;
            let cli = m
                .raw
                .as_ref()
                .map(|r| r.cli_msg_id.clone())
                .filter(|s| !s.is_empty() && s != "0")
                .ok_or("Tin này chưa đủ thông tin để thả tim, thử lại sau vài giây")?;
            let me = st
                .data
                .me
                .as_ref()
                .map(|x| x.id.clone())
                .unwrap_or_else(|| "me".into());
            (t.id.clone(), t.is_group, cli, me)
        };
        sess.send_heart_reaction(&tid, is_grp, msg_id, &cli_id).await?;
        let reactors = {
            let mut st = self.store.lock().await;
            let t = st.data.threads.get_mut(key).ok_or("Không tìm thấy hội thoại")?;
            let m = t
                .messages
                .iter_mut()
                .find(|x| x.msg_id == msg_id)
                .ok_or("Không tìm thấy tin nhắn")?;
            if !m.reactors.contains(&me_id) {
                m.reactors.push(me_id);
            }
            m.reactors.clone()
        };
        Store::schedule_save(&self.store);
        (self.on_event)(
            "zalo:reaction",
            json!({ "key": key, "msgId": msg_id, "reactors": reactors }),
        );
        Ok(reactors)
    }
}

fn encode_ws_frame(version: u8, cmd: u16, sub_cmd: i8, data: &Value) -> Vec<u8> {
    let body = data.to_string();
    let mut out = Vec::with_capacity(4 + body.len());
    out.push(version);
    let cmd_bytes = cmd.to_le_bytes();
    out.push(cmd_bytes[0]);
    out.push(cmd_bytes[1]);
    out.push(sub_cmd as u8);
    out.extend_from_slice(body.as_bytes());
    out
}

pub fn thread_summary(
    t: &ThreadData,
    users: &HashMap<String, UserProfile>,
    pinned: &HashSet<String>,
) -> Value {
    let name = if t.name.is_empty() {
        if t.is_group {
            format!("Nhóm {}", t.id)
        } else {
            t.id.clone()
        }
    } else {
        t.name.clone()
    };
    let member_avatars: Vec<String> = t
        .member_ids
        .iter()
        .filter_map(|id| users.get(id).map(|u| u.avatar.clone()))
        .filter(|a| !a.is_empty())
        .collect();
    json!({
        "key": t.key,
        "id": t.id,
        "isGroup": t.is_group,
        "name": name,
        "avatar": t.avatar,
        "memberCount": t.member_count,
        "memberAvatars": member_avatars,
        "pinned": pinned.contains(&t.key),
        "lastTs": t.last_ts,
        "lastText": t.last_text,
        "unread": t.unread,
    })
}

fn parse_zalo_message(own_uid: &str, d: &Value, is_group: bool) -> Option<(String, ChatMessage)> {
    let raw_uid_from = val_to_string(d.get("uidFrom"));
    let raw_id_to = val_to_string(d.get("idTo"));
    let is_self = raw_uid_from == "0" || raw_uid_from == own_uid;
    let uid_from = if raw_uid_from == "0" {
        own_uid.to_string()
    } else {
        raw_uid_from
    };
    let id_to = if raw_id_to == "0" {
        own_uid.to_string()
    } else {
        raw_id_to
    };
    let thread_id = if is_group {
        id_to.clone()
    } else if is_self {
        id_to.clone()
    } else {
        uid_from.clone()
    };
    if thread_id.is_empty() {
        return None;
    }
    let key = if is_group {
        format!("g{}", thread_id)
    } else {
        thread_id
    };

    let msg_id = val_to_string(d.get("msgId"));
    if msg_id.is_empty() {
        return None;
    }
    let cli_msg_id = val_to_string(d.get("cliMsgId"));
    let ts: i64 = match d.get("ts") {
        Some(Value::Number(n)) => n.as_i64().unwrap_or_else(now_ms),
        Some(Value::String(s)) => s.parse::<i64>().unwrap_or_else(|_| now_ms()),
        _ => now_ms(),
    };
    let msg_type = d.get("msgType").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let content = d.get("content").unwrap_or(&Value::Null);
    let (text, image, thumb, sticker, link) = describe_content(&msg_type, content);

    let msg = ChatMessage {
        msg_id: msg_id.clone(),
        ts,
        is_self,
        from: uid_from.clone(),
        from_name: d.get("dName").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        text,
        image,
        thumb,
        sticker,
        link,
        reactors: Vec::new(),
        raw: Some(RawMsgMeta {
            msg_id,
            cli_msg_id,
            uid_from,
            id_to,
            msg_type,
            st: d.get("st").cloned().unwrap_or(Value::Null),
            at: d.get("at").cloned().unwrap_or(Value::Null),
            cmd: d.get("cmd").cloned().unwrap_or(Value::Null),
            ts: d.get("ts").cloned().unwrap_or(Value::Null),
        }),
    };
    Some((key, msg))
}

fn describe_content(
    msg_type: &str,
    content: &Value,
) -> (String, String, String, Option<StickerRef>, Option<LinkCard>) {
    if let Some(s) = content.as_str() {
        return (s.to_string(), String::new(), String::new(), None, None);
    }
    // Đôi khi content của photo/sticker/link là chuỗi JSON chưa parse
    let parsed_obj: Option<Value> = if content.is_object() {
        None
    } else {
        None
    };
    let c = parsed_obj.as_ref().unwrap_or(content);

    let str_field = |k: &str| c.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    match msg_type {
        "chat.photo" => {
            let img = ["href", "hdUrl", "thumb"]
                .iter()
                .map(|k| str_field(k))
                .find(|s| !s.is_empty())
                .unwrap_or_default();
            let th = str_field("thumb");
            let cap = str_field("title");
            let txt = if cap.is_empty() { "[Hình ảnh]".into() } else { cap };
            (txt, img, th, None, None)
        }
        "chat.sticker" => {
            let id = val_to_string(c.get("id")).parse::<i64>().unwrap_or(0);
            let cate_id = val_to_string(c.get("catId").or_else(|| c.get("cateId")))
                .parse::<i64>()
                .unwrap_or(0);
            let tp = val_to_string(c.get("type")).parse::<i64>().unwrap_or(0);
            let st = if id > 0 {
                Some(StickerRef {
                    id,
                    cate_id,
                    r#type: tp,
                    url: String::new(),
                    text: String::new(),
                })
            } else {
                None
            };
            ("[Sticker]".into(), String::new(), String::new(), st, None)
        }
        "chat.gif" => {
            let img = {
                let t = str_field("thumb");
                if t.is_empty() {
                    str_field("href")
                } else {
                    t
                }
            };
            ("[GIF]".into(), img, String::new(), None, None)
        }
        "chat.voice" => ("[Tin nhắn thoại]".into(), String::new(), String::new(), None, None),
        "chat.video.msg" => ("[Video]".into(), str_field("thumb"), String::new(), None, None),
        "share.file" => (
            format!("[Tệp] {}", str_field("title")),
            String::new(),
            String::new(),
            None,
            None,
        ),
        "chat.recommended" | "chat.link" => {
            let href = str_field("href");
            let title = str_field("title");
            let desc = str_field("description");
            let thumb = str_field("thumb");
            let domain = Url::parse(&href)
                .ok()
                .and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()))
                .unwrap_or_default();
            let txt = if !href.is_empty() {
                href.clone()
            } else if !title.is_empty() {
                title.clone()
            } else {
                "[Liên kết]".into()
            };
            let lc = if !href.is_empty() {
                Some(LinkCard {
                    href,
                    title,
                    desc,
                    thumb,
                    domain,
                })
            } else {
                None
            };
            (txt, String::new(), String::new(), None, lc)
        }
        _ => {
            let fallback = ["title", "description", "msg"]
                .iter()
                .map(|k| str_field(k))
                .find(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if msg_type.is_empty() {
                        "[Tin nhắn]".into()
                    } else {
                        format!("[{}]", msg_type)
                    }
                });
            (fallback, String::new(), String::new(), None, None)
        }
    }
}
