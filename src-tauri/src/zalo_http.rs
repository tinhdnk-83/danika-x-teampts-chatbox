use crate::{
    store::{Credentials, RawMsgMeta, StickerRef},
    zalo_crypto::{decode_aes, decrypt_resp, encode_aes, generate_zalo_uuid, get_sign_key, ParamsEncryptor},
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use reqwest::{
    header::{HeaderMap, HeaderValue, SET_COOKIE},
    multipart::{Form, Part},
    Client, Method,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex as StdMutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;
use url::Url;

pub const DEFAULT_API_TYPE: u32 = 30;
pub const DEFAULT_API_VERSION: u32 = 695;
pub const DEFAULT_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:133.0) Gecko/20100101 Firefox/133.0";

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
}

#[derive(Debug, Clone, Default)]
pub struct ZaloCookieJar {
    cookies: Arc<StdMutex<Vec<StoredCookie>>>,
}

impl ZaloCookieJar {
    pub fn from_json(v: &Value) -> Self {
        let arr_opt = if let Some(a) = v.as_array() {
            Some(a)
        } else {
            v.get("cookies").and_then(|c| c.as_array())
        };
        let mut list = Vec::new();
        if let Some(arr) = arr_opt {
            for item in arr {
                let name = item
                    .get("key")
                    .or_else(|| item.get("name"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim();
                let value = item
                    .get("value")
                    .and_then(|x| x.as_str())
                    .unwrap_or("");
                if name.is_empty() {
                    continue;
                }
                let domain = item
                    .get("domain")
                    .and_then(|x| x.as_str())
                    .unwrap_or("chat.zalo.me")
                    .trim_start_matches('.')
                    .to_lowercase();
                let path = item
                    .get("path")
                    .and_then(|x| x.as_str())
                    .unwrap_or("/")
                    .to_string();
                upsert_cookie(
                    &mut list,
                    StoredCookie {
                        name: name.to_string(),
                        value: value.to_string(),
                        domain,
                        path,
                    },
                );
            }
        }
        Self {
            cookies: Arc::new(StdMutex::new(list)),
        }
    }

    pub fn insert_set_cookie(&self, header_str: &str, fallback_host: &str) {
        let mut parts = header_str.split(';');
        let Some(first) = parts.next() else {
            return;
        };
        let Some((k, v)) = first.split_once('=') else {
            return;
        };
        let name = k.trim().to_string();
        if name.is_empty() {
            return;
        }
        let value = v.trim().to_string();
        let mut domain = fallback_host.trim_start_matches('.').to_lowercase();
        let mut path = "/".to_string();
        for attr in parts {
            if let Some((ak, av)) = attr.split_once('=') {
                let ak_low = ak.trim().to_lowercase();
                let av_trim = av.trim();
                if ak_low == "domain" && !av_trim.is_empty() {
                    domain = av_trim.trim_start_matches('.').to_lowercase();
                } else if ak_low == "path" && !av_trim.is_empty() {
                    path = av_trim.to_string();
                }
            }
        }
        if let Ok(mut guard) = self.cookies.lock() {
            upsert_cookie(
                &mut guard,
                StoredCookie {
                    name,
                    value,
                    domain,
                    path,
                },
            );
        }
    }

    pub fn header_for_url(&self, url: &Url) -> String {
        let host = url.host_str().unwrap_or("chat.zalo.me").to_lowercase();
        let Ok(guard) = self.cookies.lock() else {
            return String::new();
        };
        let mut pairs = Vec::new();
        for c in guard.iter() {
            if host == c.domain || host.ends_with(&format!(".{}", c.domain)) {
                pairs.push(format!("{}={}", c.name, c.value));
            }
        }
        pairs.join("; ")
    }

    pub fn to_json(&self) -> Value {
        let Ok(guard) = self.cookies.lock() else {
            return json!([]);
        };
        let arr: Vec<Value> = guard
            .iter()
            .map(|c| {
                json!({
                    "key": c.name,
                    "value": c.value,
                    "domain": c.domain,
                    "path": c.path,
                })
            })
            .collect();
        Value::Array(arr)
    }
}

fn upsert_cookie(list: &mut Vec<StoredCookie>, item: StoredCookie) {
    if let Some(existing) = list
        .iter_mut()
        .find(|c| c.domain == item.domain && c.name == item.name)
    {
        existing.value = item.value;
        existing.path = item.path;
    } else {
        list.push(item);
    }
}

#[derive(Clone)]
pub struct ZaloSession {
    pub http: Client,
    pub cookies: ZaloCookieJar,
    pub imei: String,
    pub user_agent: String,
    pub language: String,
    pub api_type: u32,
    pub api_version: u32,
    pub uid: String,
    pub secret_key: String,
    pub service_map: Value,
    pub ws_urls: Vec<String>,
    pub settings: Value,
    pub extra_ver: Value,
}

pub fn build_http_client() -> Result<Client, String> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(95))
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("HTTP client build error: {}", e))
}

pub async fn zalo_request(
    http: &Client,
    jar: &ZaloCookieJar,
    user_agent: &str,
    method: Method,
    url_str: &str,
    extra_headers: Option<HeaderMap>,
    form_body: Option<Vec<(String, String)>>,
    multipart_factory: Option<Box<dyn Fn() -> Form + Send + Sync>>,
) -> Result<(u16, String), String> {
    let mut current_url = Url::parse(url_str).map_err(|e| format!("Invalid URL {}: {}", url_str, e))?;
    let mut cur_method = method;
    let mut cur_referer = "https://chat.zalo.me/".to_string();
    let mut cur_form = form_body;
    let mut is_redirect = false;

    for _hop in 0..8 {
        let mut headers = HeaderMap::new();
        headers.insert("Accept", HeaderValue::from_static("application/json, text/plain, */*"));
        headers.insert("Accept-Language", HeaderValue::from_static("vi-VN,vi;q=0.9,en-US;q=0.8,en;q=0.7"));
        headers.insert("Origin", HeaderValue::from_static("https://chat.zalo.me"));
        if let Ok(hv) = HeaderValue::from_str(&cur_referer) {
            headers.insert("Referer", hv);
        }
        if let Ok(hv) = HeaderValue::from_str(user_agent) {
            headers.insert("User-Agent", hv);
        }

        if let Some(ref ex) = extra_headers {
            for (k, v) in ex.iter() {
                if !(is_redirect && k.as_str().eq_ignore_ascii_case("referer")) {
                    headers.insert(k.clone(), v.clone());
                }
            }
        }

        let cookie_str = jar.header_for_url(&current_url);
        if !cookie_str.is_empty() {
            if let Ok(hv) = HeaderValue::from_str(&cookie_str) {
                headers.insert("Cookie", hv);
            }
        }

        let mut req = http.request(cur_method.clone(), current_url.clone()).headers(headers);
        if !is_redirect {
            if let Some(ref mf) = multipart_factory {
                req = req.multipart(mf());
            } else if let Some(ref params) = cur_form {
                req = req.form(params);
            }
        }

        let resp = req.send().await.map_err(|e| format!("Network request failed: {}", e))?;
        let status = resp.status();
        let host = current_url.host_str().unwrap_or("chat.zalo.me").to_string();
        for sc in resp.headers().get_all(SET_COOKIE).iter() {
            if let Ok(s) = sc.to_str() {
                jar.insert_set_cookie(s, &host);
            }
        }

        if let Some(loc_hv) = resp.headers().get(reqwest::header::LOCATION) {
            if let Ok(loc_str) = loc_hv.to_str() {
                if let Ok(next_url) = current_url.join(loc_str) {
                    current_url = next_url;
                    cur_method = Method::GET;
                    cur_form = None;
                    cur_referer = "https://id.zalo.me/".to_string();
                    is_redirect = true;
                    continue;
                }
            }
        }

        let text = resp.text().await.map_err(|e| format!("Read body failed: {}", e))?;
        return Ok((status.as_u16(), text));
    }

    Err("Too many redirects".into())
}

pub async fn detect_api_version(http: &Client, jar: &ZaloCookieJar, ua: &str) -> (u32, u32) {
    let Ok((status, html)) = zalo_request(
        http,
        jar,
        ua,
        Method::GET,
        "https://chat.zalo.me/",
        None,
        None,
        None,
    )
    .await
    else {
        return (DEFAULT_API_TYPE, DEFAULT_API_VERSION);
    };
    if status >= 400 {
        return (DEFAULT_API_TYPE, DEFAULT_API_VERSION);
    }

    // Quét các thẻ <script ... src="...zalo-chat-static...js">
    let mut urls = Vec::new();
    let mut rest = html.as_str();
    while let Some(idx) = rest.find("src=") {
        rest = &rest[idx + 4..];
        let quote = rest.chars().next().unwrap_or(' ');
        if quote == '"' || quote == '\'' {
            rest = &rest[1..];
            if let Some(end) = rest.find(quote) {
                let candidate = &rest[..end];
                if candidate.ends_with(".js") && candidate.contains("zalo-chat-static.") {
                    if let Ok(full) = Url::parse("https://chat.zalo.me/").and_then(|b| b.join(candidate)) {
                        urls.push(full.to_string());
                    }
                }
                rest = &rest[end + 1..];
            }
        }
    }
    urls.sort_by_key(|u| if u.contains("/default-embed-render.") { 0 } else { 1 });

    for u in urls.into_iter().take(4) {
        if let Ok((200, js)) = zalo_request(http, jar, ua, Method::GET, &u, None, None, None).await {
            if let Some(ver) = extract_digits_after(&js, "apiVersion:") {
                let api_type = extract_api_type(&js).unwrap_or(DEFAULT_API_TYPE);
                if ver > 0 {
                    return (api_type, ver);
                }
            }
        }
    }

    (DEFAULT_API_TYPE, DEFAULT_API_VERSION)
}

fn extract_digits_after(hay: &str, needle: &str) -> Option<u32> {
    let idx = hay.find(needle)?;
    let after = &hay[idx + needle.len()..];
    let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().ok()
}

fn extract_api_type(js: &str) -> Option<u32> {
    let idx = js.find("apiType:")?;
    let after = &js[idx + 8..];
    if let Some(num) = after
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse::<u32>()
        .ok()
    {
        return Some(num);
    }
    // Dạng: apiType:"embed"===__ZaBUNDLENAME__?31:30 -> lấy số sau dấu ':'
    let q_slice = &after[..after.len().min(64)];
    if let Some(colon) = q_slice.find(':') {
        let digits: String = q_slice[colon + 1..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        return digits.parse::<u32>().ok();
    }
    None
}

pub async fn login_with_credentials(cred: &Credentials) -> Result<ZaloSession, String> {
    let http = build_http_client()?;
    let jar = ZaloCookieJar::from_json(&cred.cookie);
    let ua = if cred.user_agent.trim().is_empty() {
        DEFAULT_UA.to_string()
    } else {
        cred.user_agent.clone()
    };
    let imei = cred.imei.clone();
    let language = "vi".to_string();

    let (api_type, api_version) = detect_api_version(&http, &jar, &ua).await;

    // 1. getLoginInfo
    let ts = now_ms();
    let enc = ParamsEncryptor::new(api_type, &imei, ts).ok_or("Không tạo được ParamsEncryptor")?;
    let login_payload = json!({
        "computer_name": "Web",
        "imei": imei,
        "language": language,
        "ts": ts,
    });
    let encrypted_data = enc
        .encode_data_b64(&login_payload.to_string())
        .ok_or("Mã hoá tham số login thất bại")?;

    let mut sign_map = BTreeMap::new();
    sign_map.insert("zcid".into(), enc.zcid.clone());
    sign_map.insert("zcid_ext".into(), enc.zcid_ext.clone());
    sign_map.insert("enc_ver".into(), enc.enc_ver.clone());
    sign_map.insert("params".into(), encrypted_data.clone());
    sign_map.insert("type".into(), api_type.to_string());
    sign_map.insert("client_version".into(), api_version.to_string());
    let signkey = get_sign_key("getlogininfo", &sign_map);

    let mut login_url = Url::parse("https://wpa.chat.zalo.me/api/login/getLoginInfo").unwrap();
    {
        let mut qp = login_url.query_pairs_mut();
        for (k, v) in &sign_map {
            qp.append_pair(k, v);
        }
        qp.append_pair("signkey", &signkey);
        qp.append_pair("nretry", "0");
        qp.append_pair("zpw_ver", &api_version.to_string());
        qp.append_pair("zpw_type", &api_type.to_string());
    }

    let (st1, body1) = zalo_request(&http, &jar, &ua, Method::GET, login_url.as_str(), None, None, None).await?;
    if st1 >= 400 {
        return Err(format!("getLoginInfo HTTP {}", st1));
    }
    let outer1: Value = serde_json::from_str(&body1).map_err(|e| format!("getLoginInfo JSON: {}", e))?;
    let enc_resp_str = outer1
        .get("data")
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            let msg = outer1
                .get("error_message")
                .and_then(|m| m.as_str())
                .unwrap_or("Phiên đăng nhập không hợp lệ");
            format!("Đăng nhập thất bại: {}", msg)
        })?;
    let decrypted_login = decrypt_resp(&enc.encrypt_key, enc_resp_str)
        .ok_or_else(|| "Không giải mã được phản hồi getLoginInfo".to_string())?;
    let login_info = decrypted_login
        .get("data")
        .cloned()
        .ok_or_else(|| "Thiếu trường data trong getLoginInfo".to_string())?;

    // 2. getServerInfo
    let mut srv_sign = BTreeMap::new();
    srv_sign.insert("imei".into(), imei.clone());
    srv_sign.insert("type".into(), api_type.to_string());
    srv_sign.insert("client_version".into(), api_version.to_string());
    srv_sign.insert("computer_name".into(), "Web".into());
    let srv_signkey = get_sign_key("getserverinfo", &srv_sign);

    let mut srv_url = Url::parse("https://wpa.chat.zalo.me/api/login/getServerInfo").unwrap();
    {
        let mut qp = srv_url.query_pairs_mut();
        qp.append_pair("imei", &imei);
        qp.append_pair("type", &api_type.to_string());
        qp.append_pair("client_version", &api_version.to_string());
        qp.append_pair("computer_name", "Web");
        qp.append_pair("signkey", &srv_signkey);
    }
    let (st2, body2) = zalo_request(&http, &jar, &ua, Method::GET, srv_url.as_str(), None, None, None).await?;
    if st2 >= 400 {
        return Err(format!("getServerInfo HTTP {}", st2));
    }
    let outer2: Value = serde_json::from_str(&body2).map_err(|e| format!("getServerInfo JSON: {}", e))?;
    let srv_data = outer2
        .get("data")
        .ok_or_else(|| "Thiếu dữ liệu getServerInfo".to_string())?;

    let secret_key = login_info
        .get("zpw_enk")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Thiếu zpw_enk".to_string())?
        .to_string();
    let uid = val_to_string(login_info.get("uid"));
    if uid.is_empty() {
        return Err("Thiếu uid đăng nhập".into());
    }
    let service_map = login_info
        .get("zpw_service_map_v3")
        .cloned()
        .unwrap_or(Value::Null);
    let ws_urls: Vec<String> = login_info
        .get("zpw_ws")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if ws_urls.is_empty() {
        return Err("Không nhận được danh sách máy chủ WebSocket (zpw_ws)".into());
    }

    let settings = srv_data
        .get("setttings")
        .or_else(|| srv_data.get("settings"))
        .cloned()
        .unwrap_or(Value::Null);
    let extra_ver = srv_data.get("extra_ver").cloned().unwrap_or(Value::Null);

    Ok(ZaloSession {
        http,
        cookies: jar,
        imei,
        user_agent: ua,
        language,
        api_type,
        api_version,
        uid,
        secret_key,
        service_map,
        ws_urls,
        settings,
        extra_ver,
    })
}

pub enum QrLoginProgress {
    Generated(String), // data:image/png;base64,...
    Scanned { name: String, avatar: String },
    Declined,
    Expired,
}

/// Quy trình đăng nhập bằng mã QR chính chủ id.zalo.me
pub async fn run_qr_login<F>(
    mut cancel_rx: watch::Receiver<bool>,
    mut on_progress: F,
) -> Result<(Credentials, ZaloSession), String>
where
    F: FnMut(QrLoginProgress) + Send,
{
    loop {
        if *cancel_rx.borrow() {
            return Err("Đã huỷ đăng nhập QR".into());
        }
        let http = build_http_client()?;
        let jar = ZaloCookieJar::default();
        let ua = DEFAULT_UA.to_string();

        // 1. Tải trang login để lấy version main-x.y.z.js
        let mut h_page = HeaderMap::new();
        h_page.insert("Referer", HeaderValue::from_static("https://chat.zalo.me/"));
        let (_, html) = zalo_request(
            &http,
            &jar,
            &ua,
            Method::GET,
            "https://id.zalo.me/account?continue=https%3A%2F%2Fchat.zalo.me%2F",
            Some(h_page),
            None,
            None,
        )
        .await?;

        let login_ver = extract_login_js_version(&html).ok_or("Không lấy được phiên bản trang đăng nhập Zalo")?;

        let mut h_pc = HeaderMap::new();
        h_pc.insert(
            "Referer",
            HeaderValue::from_static("https://id.zalo.me/account?continue=https%3A%2F%2Fzalo.me%2Fpc"),
        );

        // 2. logininfo & verify-client
        let _ = zalo_request(
            &http,
            &jar,
            &ua,
            Method::POST,
            "https://id.zalo.me/account/logininfo",
            Some(h_pc.clone()),
            Some(vec![
                ("continue".into(), "https://zalo.me/pc".into()),
                ("v".into(), login_ver.clone()),
            ]),
            None,
        )
        .await;

        let _ = zalo_request(
            &http,
            &jar,
            &ua,
            Method::POST,
            "https://id.zalo.me/account/verify-client",
            Some(h_pc.clone()),
            Some(vec![
                ("type".into(), "device".into()),
                ("continue".into(), "https://zalo.me/pc".into()),
                ("v".into(), login_ver.clone()),
            ]),
            None,
        )
        .await;

        // 3. qr/generate
        let (_, gen_txt) = zalo_request(
            &http,
            &jar,
            &ua,
            Method::POST,
            "https://id.zalo.me/account/authen/qr/generate",
            Some(h_pc),
            Some(vec![
                ("continue".into(), "https://zalo.me/pc".into()),
                ("v".into(), login_ver.clone()),
            ]),
            None,
        )
        .await?;
        let gen_json: Value = serde_json::from_str(&gen_txt).map_err(|e| e.to_string())?;
        let qr_data = gen_json.get("data").ok_or("Không tạo được mã QR")?;
        let code = qr_data
            .get("code")
            .and_then(|v| v.as_str())
            .ok_or("Thiếu mã code QR")?
            .to_string();
        let raw_img = qr_data
            .get("image")
            .and_then(|v| v.as_str())
            .ok_or("Thiếu ảnh QR")?;
        let data_uri = if raw_img.starts_with("data:image") {
            raw_img.to_string()
        } else {
            format!("data:image/png;base64,{}", raw_img)
        };
        on_progress(QrLoginProgress::Generated(data_uri));

        let mut h_chat = HeaderMap::new();
        h_chat.insert(
            "Referer",
            HeaderValue::from_static("https://id.zalo.me/account?continue=https%3A%2F%2Fchat.zalo.me%2F"),
        );

        // 4. waiting-scan (long-poll tối đa ~100s)
        let deadline = tokio::time::Instant::now() + Duration::from_secs(100);
        let scan_data = loop {
            let fut = zalo_request(
                &http,
                &jar,
                &ua,
                Method::POST,
                "https://id.zalo.me/account/authen/qr/waiting-scan",
                Some(h_chat.clone()),
                Some(vec![
                    ("code".into(), code.clone()),
                    ("continue".into(), "https://chat.zalo.me/".into()),
                    ("v".into(), login_ver.clone()),
                ]),
                None,
            );
            tokio::select! {
                _ = cancel_rx.changed() => {
                    if *cancel_rx.borrow() {
                        return Err("Đã huỷ đăng nhập QR".into());
                    }
                }
                _ = tokio::time::sleep_until(deadline) => {
                    on_progress(QrLoginProgress::Expired);
                    break None;
                }
                res = fut => {
                    let (_, txt) = res?;
                    let v: Value = serde_json::from_str(&txt).unwrap_or(Value::Null);
                    if v.get("error_code").and_then(|c| c.as_i64()) == Some(8) {
                        continue;
                    }
                    break v.get("data").cloned();
                }
            }
        };

        let Some(sd) = scan_data else {
            // Hết hạn -> vòng lặp tự tạo mã QR mới
            continue;
        };

        on_progress(QrLoginProgress::Scanned {
            name: sd
                .get("display_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            avatar: sd
                .get("avatar")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        });

        // 5. waiting-confirm
        let confirm_val = loop {
            let fut = zalo_request(
                &http,
                &jar,
                &ua,
                Method::POST,
                "https://id.zalo.me/account/authen/qr/waiting-confirm",
                Some(h_chat.clone()),
                Some(vec![
                    ("code".into(), code.clone()),
                    ("gToken".into(), String::new()),
                    ("gAction".into(), "CONFIRM_QR".into()),
                    ("continue".into(), "https://chat.zalo.me/".into()),
                    ("v".into(), login_ver.clone()),
                ]),
                None,
            );
            tokio::select! {
                _ = cancel_rx.changed() => {
                    if *cancel_rx.borrow() {
                        return Err("Đã huỷ đăng nhập QR".into());
                    }
                }
                _ = tokio::time::sleep_until(deadline) => {
                    on_progress(QrLoginProgress::Expired);
                    break None;
                }
                res = fut => {
                    let (_, txt) = res?;
                    let v: Value = serde_json::from_str(&txt).unwrap_or(Value::Null);
                    if v.get("error_code").and_then(|c| c.as_i64()) == Some(8) {
                        continue;
                    }
                    break Some(v);
                }
            }
        };

        let Some(cf) = confirm_val else {
            continue;
        };
        let err_code = cf.get("error_code").and_then(|c| c.as_i64()).unwrap_or(-1);
        if err_code == -13 {
            on_progress(QrLoginProgress::Declined);
            return Err("Bạn đã từ chối đăng nhập trên điện thoại.".into());
        }
        if err_code != 0 {
            return Err(format!("Xác nhận QR thất bại (mã {})", err_code));
        }

        // 6. checksession & jr/userinfo để hoàn tất cấp phát cookie zpw_sek
        let _ = zalo_request(
            &http,
            &jar,
            &ua,
            Method::GET,
            "https://id.zalo.me/account/checksession?continue=https%3A%2F%2Fchat.zalo.me%2Findex.html",
            Some(h_chat),
            None,
            None,
        )
        .await?;

        let (_, uinfo_txt) = zalo_request(
            &http,
            &jar,
            &ua,
            Method::GET,
            "https://jr.chat.zalo.me/jr/userinfo",
            None,
            None,
            None,
        )
        .await?;
        let uinfo: Value = serde_json::from_str(&uinfo_txt).map_err(|e| e.to_string())?;
        if !uinfo
            .get("data")
            .and_then(|d| d.get("logged"))
            .and_then(|l| l.as_bool())
            .unwrap_or(false)
        {
            return Err("Không xác thực được phiên đăng nhập QR".into());
        }

        let imei = generate_zalo_uuid(&ua);
        let cred = Credentials {
            cookie: jar.to_json(),
            imei,
            user_agent: ua,
        };
        let session = login_with_credentials(&cred).await?;
        return Ok((cred, session));
    }
}

fn extract_login_js_version(html: &str) -> Option<String> {
    let prefix = "https://stc-zlogin.zdn.vn/main-";
    let idx = html.find(prefix)?;
    let after = &html[idx + prefix.len()..];
    let end = after.find(".js")?;
    let ver = &after[..end];
    if !ver.is_empty() && ver.chars().all(|c| c.is_ascii_digit() || c == '.') {
        Some(ver.to_string())
    } else {
        None
    }
}

pub fn val_to_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct PasteImageInput {
    pub base64: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

impl ZaloSession {
    pub fn service_base(&self, key: &str) -> Option<String> {
        let v = self.service_map.get(key)?;
        if let Some(s) = v.as_str() {
            return Some(s.trim_end_matches('/').to_string());
        }
        v.as_array()?
            .first()?
            .as_str()
            .map(|s| s.trim_end_matches('/').to_string())
    }

    pub fn make_url(&self, base: &str, extra_params: &[(&str, &str)]) -> Result<String, String> {
        let mut u = Url::parse(base).map_err(|e| format!("Bad base url {}: {}", base, e))?;
        {
            let mut qp = u.query_pairs_mut();
            for (k, v) in extra_params {
                qp.append_pair(k, v);
            }
        }
        let has_ver = u.query_pairs().any(|(k, _)| k == "zpw_ver");
        let has_type = u.query_pairs().any(|(k, _)| k == "zpw_type");
        {
            let mut qp = u.query_pairs_mut();
            if !has_ver {
                qp.append_pair("zpw_ver", &self.api_version.to_string());
            }
            if !has_type {
                qp.append_pair("zpw_type", &self.api_type.to_string());
            }
        }
        Ok(u.to_string())
    }

    fn enc(&self, payload: &Value) -> Result<String, String> {
        encode_aes(&self.secret_key, &payload.to_string())
            .ok_or_else(|| "Mã hoá AES tham số thất bại".to_string())
    }

    fn resolve_encrypted(&self, status: u16, body: &str) -> Result<Value, String> {
        if status >= 400 {
            return Err(format!("Request failed with status code {}", status));
        }
        let outer: Value = serde_json::from_str(body).map_err(|e| format!("Parse outer JSON: {}", e))?;
        let outer_code = outer.get("error_code").and_then(|c| c.as_i64()).unwrap_or(0);
        if outer_code != 0 {
            let msg = outer
                .get("error_message")
                .and_then(|m| m.as_str())
                .unwrap_or("Zalo API error");
            return Err(format!("{} ({})", msg, outer_code));
        }
        let data_str = outer
            .get("data")
            .and_then(|d| d.as_str())
            .ok_or_else(|| "Phản hồi Zalo thiếu chuỗi mã hoá data".to_string())?;
        let dec_str = decode_aes(&self.secret_key, data_str)
            .ok_or_else(|| "Giải mã AES phản hồi thất bại".to_string())?;
        let inner: Value = serde_json::from_str(&dec_str).map_err(|e| format!("Parse inner JSON: {}", e))?;
        let inner_code = inner.get("error_code").and_then(|c| c.as_i64()).unwrap_or(0);
        if inner_code != 0 {
            let msg = inner
                .get("error_message")
                .and_then(|m| m.as_str())
                .unwrap_or("Zalo inner error");
            return Err(format!("{} ({})", msg, inner_code));
        }
        Ok(inner.get("data").cloned().unwrap_or(Value::Null))
    }

    pub async fn api_get(&self, base_url: &str, extra_qp: &[(&str, &str)]) -> Result<Value, String> {
        let url = self.make_url(base_url, extra_qp)?;
        let (st, txt) = zalo_request(
            &self.http,
            &self.cookies,
            &self.user_agent,
            Method::GET,
            &url,
            None,
            None,
            None,
        )
        .await?;
        self.resolve_encrypted(st, &txt)
    }

    pub async fn api_post(&self, base_url: &str, extra_qp: &[(&str, &str)], encrypted_params: String) -> Result<Value, String> {
        let url = self.make_url(base_url, extra_qp)?;
        let (st, txt) = zalo_request(
            &self.http,
            &self.cookies,
            &self.user_agent,
            Method::POST,
            &url,
            None,
            Some(vec![("params".into(), encrypted_params)]),
            None,
        )
        .await?;
        self.resolve_encrypted(st, &txt)
    }

    // ---------- 12 API chức năng của ứng dụng ----------

    pub async fn fetch_account_info(&self) -> Result<Value, String> {
        let base = format!(
            "{}/api/social/profile/me-v2",
            self.service_base("profile").ok_or("Missing profile service")?
        );
        self.api_get(&base, &[]).await
    }

    pub async fn get_user_info(&self, uids: &[String]) -> Result<Value, String> {
        let base = format!(
            "{}/api/social/friend/getprofiles/v2",
            self.service_base("profile").ok_or("Missing profile service")?
        );
        let mapped: Vec<String> = uids
            .iter()
            .map(|id| if id.contains('_') { id.clone() } else { format!("{}_0", id) })
            .collect();
        let pb_ver = self.extra_ver.get("phonebook").cloned().unwrap_or(json!(0));
        let params = json!({
            "phonebook_version": pb_ver,
            "friend_pversion_map": mapped,
            "avatar_size": 120,
            "language": self.language,
            "show_online_status": 1,
            "imei": self.imei,
        });
        self.api_post(&base, &[], self.enc(&params)?).await
    }

    pub async fn get_group_info(&self, gids: &[String]) -> Result<Value, String> {
        let base = format!(
            "{}/api/group/getmg-v2",
            self.service_base("group").ok_or("Missing group service")?
        );
        let mut map = serde_json::Map::new();
        for g in gids {
            map.insert(g.clone(), json!(0));
        }
        let params = json!({
            "gridVerMap": Value::Object(map).to_string(),
        });
        self.api_post(&base, &[], self.enc(&params)?).await
    }

    pub async fn get_labels(&self) -> Result<Vec<Value>, String> {
        let base = format!(
            "{}/api/convlabel/get",
            self.service_base("label").ok_or("Missing label service")?
        );
        let enc = self.enc(&json!({ "imei": self.imei }))?;
        let data = self.api_get(&base, &[("params", &enc)]).await?;
        let label_data_val = match data.get("labelData") {
            Some(Value::String(s)) => serde_json::from_str::<Value>(s).unwrap_or(json!([])),
            Some(v) => v.clone(),
            None => json!([]),
        };
        Ok(label_data_val.as_array().cloned().unwrap_or_default())
    }

    pub async fn get_archived_chat_list(&self) -> Result<Value, String> {
        let base = format!(
            "{}/api/archivedchat/list",
            self.service_base("label").ok_or("Missing label service")?
        );
        let enc = self.enc(&json!({ "version": 1, "imei": self.imei }))?;
        self.api_get(&base, &[("params", &enc)]).await
    }

    pub async fn get_pin_conversations(&self) -> Result<Value, String> {
        let base = format!(
            "{}/api/pinconvers/list",
            self.service_base("conversation").ok_or("Missing conversation service")?
        );
        let enc = self.enc(&json!({ "imei": self.imei }))?;
        self.api_get(&base, &[("params", &enc)]).await
    }

    pub async fn set_pinned_conversation(&self, pin: bool, thread_id: &str, is_group: bool) -> Result<Value, String> {
        let base = format!(
            "{}/api/pinconvers/updatev2",
            self.service_base("conversation").ok_or("Missing conversation service")?
        );
        let conv_id = if is_group {
            format!("g{}", thread_id)
        } else {
            format!("u{}", thread_id)
        };
        let params = json!({
            "actionType": if pin { 1 } else { 2 },
            "conversations": [conv_id],
        });
        self.api_post(&base, &[], self.enc(&params)?).await
    }

    pub async fn get_group_chat_history(&self, group_id: &str, count: u32) -> Result<Value, String> {
        let base = format!(
            "{}/api/group/history",
            self.service_base("group").ok_or("Missing group service")?
        );
        let enc = self.enc(&json!({ "grid": group_id, "count": count }))?;
        let data = self.api_get(&base, &[("params", &enc)]).await?;
        if let Some(s) = data.as_str() {
            serde_json::from_str(s).map_err(|e| e.to_string())
        } else {
            Ok(data)
        }
    }

    pub async fn send_seen_event(&self, raw: &RawMsgMeta, is_group: bool) -> Result<(), String> {
        let base = if is_group {
            format!(
                "{}/api/group/seenv2",
                self.service_base("group").ok_or("Missing group service")?
            )
        } else {
            format!(
                "{}/api/message/seenv2",
                self.service_base("chat").ok_or("Missing chat service")?
            )
        };
        let thread_id = if is_group { &raw.id_to } else { &raw.uid_from };
        let di = if raw.id_to == self.uid { "0" } else { raw.id_to.as_str() };
        let msg_item = json!({
            "cmi": raw.cli_msg_id,
            "gmi": raw.msg_id,
            "si": raw.uid_from,
            "di": di,
            "mt": raw.msg_type,
            "st": 0,
            "at": 0,
            "cmd": 0,
            "ts": 0,
        });
        let msg_infos = if is_group {
            json!({ "data": [msg_item], "grid": thread_id })
        } else {
            json!({ "data": [msg_item], "senderId": thread_id })
        };
        let params = if is_group {
            json!({ "msgInfos": msg_infos.to_string(), "imei": self.imei })
        } else {
            json!({ "msgInfos": msg_infos.to_string() })
        };
        let _ = self.api_post(&base, &[("nretry", "0")], self.enc(&params)?).await?;
        Ok(())
    }

    pub async fn search_sticker_ids(&self, keyword: &str) -> Result<Vec<i64>, String> {
        let base = format!(
            "{}/api/message/sticker/suggest/stickers",
            self.service_base("sticker").ok_or("Missing sticker service")?
        );
        let enc = self.enc(&json!({
            "keyword": keyword,
            "gif": 1,
            "guggy": 0,
            "imei": self.imei,
        }))?;
        let data = self.api_get(&base, &[("params", &enc)]).await?;
        let ids = data
            .get("sugg_sticker")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| s.get("sticker_id").and_then(|id| id.as_i64()))
                    .collect()
            })
            .unwrap_or_default();
        Ok(ids)
    }

    pub async fn get_sticker_detail(&self, sid: i64) -> Result<StickerRef, String> {
        let base = format!(
            "{}/api/message/sticker/sticker_detail",
            self.service_base("sticker").ok_or("Missing sticker service")?
        );
        let enc = self.enc(&json!({ "sid": sid }))?;
        let d = self.api_get(&base, &[("params", &enc)]).await?;
        let id = d.get("id").and_then(|v| v.as_i64()).unwrap_or(sid);
        let cate_id = d.get("cateId").and_then(|v| v.as_i64()).unwrap_or(0);
        let r#type = d.get("type").and_then(|v| v.as_i64()).unwrap_or(1);
        let url = d
            .get("stickerWebpUrl")
            .or_else(|| d.get("stickerUrl"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid={}&size=130", id));
        let text = d
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        Ok(StickerRef {
            id,
            cate_id,
            r#type,
            url,
            text,
        })
    }

    pub async fn send_sticker(&self, s: &StickerRef, thread_id: &str, is_group: bool) -> Result<Value, String> {
        let base = if is_group {
            format!(
                "{}/api/group/sticker",
                self.service_base("group").ok_or("Missing group service")?
            )
        } else {
            format!(
                "{}/api/message/sticker",
                self.service_base("chat").ok_or("Missing chat service")?
            )
        };
        let mut map = serde_json::Map::new();
        map.insert("stickerId".into(), json!(s.id));
        map.insert("cateId".into(), json!(s.cate_id));
        map.insert("type".into(), json!(s.r#type));
        map.insert("clientId".into(), json!(now_ms()));
        map.insert("imei".into(), json!(self.imei));
        map.insert("zsource".into(), json!(101));
        if is_group {
            map.insert("grid".into(), json!(thread_id));
        } else {
            map.insert("toid".into(), json!(thread_id));
        }
        self.api_post(&base, &[("nretry", "0")], self.enc(&Value::Object(map))?)
            .await
    }

    pub async fn send_heart_reaction(&self, thread_id: &str, is_group: bool, msg_id: &str, cli_msg_id: &str) -> Result<Value, String> {
        let base = if is_group {
            format!(
                "{}/api/group/reaction",
                self.service_base("reaction").ok_or("Missing reaction service")?
            )
        } else {
            format!(
                "{}/api/message/reaction",
                self.service_base("reaction").ok_or("Missing reaction service")?
            )
        };
        let g_id: i64 = msg_id.parse().unwrap_or(0);
        let c_id: i64 = cli_msg_id.parse().unwrap_or(0);
        let inner_msg = json!({
            "rMsg": [{
                "gMsgID": g_id,
                "cMsgID": c_id,
                "msgType": 1,
            }],
            "rIcon": "/-heart",
            "rType": 5,
            "source": 6,
        });
        let params = if is_group {
            json!({
                "react_list": [{
                    "message": inner_msg.to_string(),
                    "clientId": now_ms(),
                }],
                "grid": thread_id,
                "imei": self.imei,
            })
        } else {
            json!({
                "react_list": [{
                    "message": inner_msg.to_string(),
                    "clientId": now_ms(),
                }],
                "toid": thread_id,
            })
        };
        self.api_post(&base, &[], self.enc(&params)?).await
    }

    pub async fn send_text(&self, thread_id: &str, is_group: bool, text: &str) -> Result<Value, String> {
        let base = if is_group {
            format!(
                "{}/api/group/sendmsg",
                self.service_base("group").ok_or("Missing group service")?
            )
        } else {
            format!(
                "{}/api/message/sms",
                self.service_base("chat").ok_or("Missing chat service")?
            )
        };
        let params = if is_group {
            json!({
                "message": text,
                "clientId": now_ms(),
                "ttl": 0,
                "visibility": 0,
                "grid": thread_id,
            })
        } else {
            json!({
                "message": text,
                "clientId": now_ms(),
                "imei": self.imei,
                "ttl": 0,
                "toid": thread_id,
            })
        };
        self.api_post(&base, &[("nretry", "0")], self.enc(&params)?).await
    }

    pub async fn upload_and_send_images(
        &self,
        thread_id: &str,
        is_group: bool,
        caption: &str,
        images: &[PasteImageInput],
    ) -> Result<(), String> {
        let file_base = self.service_base("file").ok_or("Missing file service")?;
        let chunk_size = self
            .settings
            .get("features")
            .and_then(|f| f.get("sharefile"))
            .and_then(|s| s.get("chunk_size_file"))
            .and_then(|c| c.as_u64())
            .unwrap_or(2_097_152) as usize;

        let scope = if is_group { "group" } else { "message" };
        let type_param = if is_group { "11" } else { "2" };
        let upload_base = format!("{}/api/{}/photo_original/upload", file_base, scope);
        let send_base = format!("{}/api/{}/photo_original/send", file_base, scope);

        let mut uploaded = Vec::with_capacity(images.len());
        let mut client_id = now_ms();

        for (idx, im) in images.iter().enumerate() {
            let raw_bytes = B64
                .decode(im.base64.trim())
                .map_err(|e| format!("Ảnh base64 lỗi: {}", e))?;
            let total_size = raw_bytes.len();
            let ext = im
                .mime
                .split('/')
                .nth(1)
                .unwrap_or("png")
                .replace("jpeg", "jpg");
            let file_name = format!("paste_{}_{}.{}", now_ms(), idx, ext);
            let total_chunk = total_size.div_ceil(chunk_size).max(1);
            let this_cid = client_id;
            client_id += 1;

            let mut last_res = Value::Null;
            for chunk_idx in 0..total_chunk {
                let start = chunk_idx * chunk_size;
                let end = ((chunk_idx + 1) * chunk_size).min(total_size);
                let slice = Arc::new(raw_bytes[start..end].to_vec());
                let fname_clone = file_name.clone();

                let mut pmap = serde_json::Map::new();
                if is_group {
                    pmap.insert("grid".into(), json!(thread_id));
                } else {
                    pmap.insert("toid".into(), json!(thread_id));
                }
                pmap.insert("totalChunk".into(), json!(total_chunk));
                pmap.insert("fileName".into(), json!(file_name));
                pmap.insert("clientId".into(), json!(this_cid));
                pmap.insert("totalSize".into(), json!(total_size));
                pmap.insert("imei".into(), json!(self.imei));
                pmap.insert("isE2EE".into(), json!(0));
                pmap.insert("jxl".into(), json!(0));
                pmap.insert("chunkId".into(), json!(chunk_idx + 1));

                let enc_p = self.enc(&Value::Object(pmap))?;
                let upload_url = self.make_url(&upload_base, &[("type", type_param), ("params", &enc_p)])?;

                let factory = Box::new(move || {
                    let part = Part::bytes((*slice).clone())
                        .file_name(fname_clone.clone())
                        .mime_str("application/octet-stream")
                        .unwrap();
                    Form::new().part("chunkContent", part)
                });

                let (st, txt) = zalo_request(
                    &self.http,
                    &self.cookies,
                    &self.user_agent,
                    Method::POST,
                    &upload_url,
                    None,
                    None,
                    Some(factory),
                )
                .await?;
                last_res = self.resolve_encrypted(st, &txt)?;
            }

            uploaded.push((im, total_size, last_res));
        }

        let is_multi = uploaded.len() > 1;
        let group_layout_id = now_ms().to_string();
        let mut send_cid = now_ms();

        // Nếu gửi nhiều ảnh kèm chữ -> gửi chữ riêng giống zca-js
        let mut desc_for_photo = caption.to_string();
        if is_multi && !caption.trim().is_empty() {
            let _ = self.send_text(thread_id, is_group, caption).await?;
            desc_for_photo.clear();
        }

        for (i, (im, total_size, up)) in uploaded.into_iter().enumerate() {
            let normal_url = val_to_string(up.get("normalUrl"));
            let hd_url = val_to_string(up.get("hdUrl"));
            let thumb_url = val_to_string(up.get("thumbUrl"));
            let photo_id = up.get("photoId").cloned().unwrap_or(json!(0));

            let mut p = serde_json::Map::new();
            p.insert("photoId".into(), photo_id);
            p.insert("clientId".into(), json!(send_cid.to_string()));
            send_cid += 1;
            p.insert("desc".into(), json!(desc_for_photo));
            p.insert("width".into(), json!(im.width.max(1)));
            p.insert("height".into(), json!(im.height.max(1)));
            if is_group {
                p.insert("grid".into(), json!(thread_id));
                p.insert("oriUrl".into(), json!(normal_url));
            } else {
                p.insert("toid".into(), json!(thread_id));
                p.insert("normalUrl".into(), json!(normal_url));
            }
            p.insert("rawUrl".into(), json!(val_to_string(up.get("normalUrl"))));
            p.insert("hdUrl".into(), json!(hd_url));
            p.insert("thumbUrl".into(), json!(thumb_url));
            p.insert("hdSize".into(), json!(total_size.to_string()));
            p.insert("zsource".into(), json!(-1));
            p.insert("ttl".into(), json!(0));
            p.insert("jcp".into(), json!("{\"convertible\":\"jxl\"}"));
            if is_multi {
                p.insert("groupLayoutId".into(), json!(group_layout_id));
                p.insert("isGroupLayout".into(), json!(1));
                p.insert("idInGroup".into(), json!(i));
                p.insert("totalItemInGroup".into(), json!(images.len()));
                p.insert(
                    "extMsgProp".into(),
                    json!(format!("{{\"groupMediaMsg\":{{\"groupLayoutId\":\"{}\"}}}}", group_layout_id)),
                );
            }
            let _ = self
                .api_post(&send_base, &[("nretry", "0")], self.enc(&Value::Object(p))?)
                .await?;
        }

        Ok(())
    }
}
