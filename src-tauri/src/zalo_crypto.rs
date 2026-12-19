use aes::{
    cipher::{block_padding::Pkcs7, typenum::U16, BlockDecryptMut, BlockEncryptMut, KeyIvInit},
    Aes128, Aes192, Aes256,
};
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    AesGcm,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use flate2::read::{DeflateDecoder, ZlibDecoder};
use md5::{Digest, Md5};
use rand::Rng;
use serde_json::Value;
use std::{collections::BTreeMap, io::Read};
use uuid::Uuid;

type Aes128CbcEnc = cbc::Encryptor<Aes128>;
type Aes192CbcEnc = cbc::Encryptor<Aes192>;
type Aes256CbcEnc = cbc::Encryptor<Aes256>;

type Aes128CbcDec = cbc::Decryptor<Aes128>;
type Aes192CbcDec = cbc::Decryptor<Aes192>;
type Aes256CbcDec = cbc::Decryptor<Aes256>;

type Aes128Gcm16 = AesGcm<Aes128, U16>;
type Aes256Gcm16 = AesGcm<Aes256, U16>;

pub fn md5_hex(input: &str) -> String {
    let mut hasher = Md5::new();
    hasher.update(input.as_bytes());
    let res = hasher.finalize();
    bytes_to_hex(&res, false)
}

pub fn bytes_to_hex(bytes: &[u8], upper: bool) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        if upper {
            s.push_str(&format!("{:02X}", b));
        } else {
            s.push_str(&format!("{:02x}", b));
        }
    }
    s
}

/// Giải mã `%XX` giống hệt `decodeURIComponent` của JS (KHÔNG biến dấu `+` thành khoảng trắng)
pub fn decode_uri_component(input: &str) -> String {
    if !input.contains('%') {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn get_sign_key(type_name: &str, params: &BTreeMap<String, String>) -> String {
    let mut a = String::from("zsecure");
    a.push_str(type_name);
    for v in params.values() {
        a.push_str(v);
    }
    md5_hex(&a)
}

pub fn generate_zalo_uuid(user_agent: &str) -> String {
    format!("{}-{}", Uuid::new_v4(), md5_hex(user_agent))
}

pub fn aes_cbc_encrypt_zero_iv(key: &[u8], plaintext: &[u8]) -> Option<Vec<u8>> {
    let iv = [0u8; 16];
    match key.len() {
        16 => Some(Aes128CbcEnc::new_from_slices(key, &iv).ok()?.encrypt_padded_vec_mut::<Pkcs7>(plaintext)),
        24 => Some(Aes192CbcEnc::new_from_slices(key, &iv).ok()?.encrypt_padded_vec_mut::<Pkcs7>(plaintext)),
        32 => Some(Aes256CbcEnc::new_from_slices(key, &iv).ok()?.encrypt_padded_vec_mut::<Pkcs7>(plaintext)),
        _ => None,
    }
}

pub fn aes_cbc_decrypt_zero_iv(key: &[u8], ciphertext: &[u8]) -> Option<Vec<u8>> {
    let iv = [0u8; 16];
    match key.len() {
        16 => Aes128CbcDec::new_from_slices(key, &iv).ok()?.decrypt_padded_vec_mut::<Pkcs7>(ciphertext).ok(),
        24 => Aes192CbcDec::new_from_slices(key, &iv).ok()?.decrypt_padded_vec_mut::<Pkcs7>(ciphertext).ok(),
        32 => Aes256CbcDec::new_from_slices(key, &iv).ok()?.decrypt_padded_vec_mut::<Pkcs7>(ciphertext).ok(),
        _ => None,
    }
}

pub fn encode_aes(secret_key_b64: &str, plaintext: &str) -> Option<String> {
    let key = B64.decode(secret_key_b64.trim()).ok()?;
    let enc = aes_cbc_encrypt_zero_iv(&key, plaintext.as_bytes())?;
    Some(B64.encode(enc))
}

pub fn decode_aes(secret_key_b64: &str, data: &str) -> Option<String> {
    let unescaped = decode_uri_component(data.trim());
    let key = B64.decode(secret_key_b64.trim()).ok()?;
    let cipher = B64.decode(unescaped.trim()).ok()?;
    let plain = aes_cbc_decrypt_zero_iv(&key, &cipher)?;
    String::from_utf8(plain).ok()
}

pub fn decrypt_resp(utf8_key: &str, data: &str) -> Option<Value> {
    let unescaped = decode_uri_component(data.trim());
    let cipher = B64.decode(unescaped.trim()).ok()?;
    let plain = aes_cbc_decrypt_zero_iv(utf8_key.as_bytes(), &cipher)?;
    let s = String::from_utf8(plain).ok()?;
    serde_json::from_str(&s).ok()
}

pub struct ParamsEncryptor {
    pub zcid: String,
    pub zcid_ext: String,
    pub enc_ver: String,
    pub encrypt_key: String,
}

impl ParamsEncryptor {
    pub fn new(api_type: u32, imei: &str, first_launch_time: i64) -> Option<Self> {
        let msg = format!("{},{},{}", api_type, imei, first_launch_time);
        let zcid_key = b"3FC4F0D2AB50057BCE0D90D9187A22B1";
        let zcid_bytes = aes_cbc_encrypt_zero_iv(zcid_key, msg.as_bytes())?;
        let zcid = bytes_to_hex(&zcid_bytes, true);

        let mut rng = rand::thread_rng();
        let len: usize = rng.gen_range(6..=12);
        let mut zcid_ext = String::with_capacity(len);
        for _ in 0..len {
            let v: u8 = rng.gen_range(0..16);
            zcid_ext.push(char::from_digit(v as u32, 16).unwrap_or('a'));
        }

        let md5_upper = md5_hex(&zcid_ext).to_uppercase();
        let (n_even, _) = split_even_odd(&md5_upper);
        let (a_even, mut s_odd) = split_even_odd(&zcid);
        s_odd.reverse();

        let mut encrypt_key = String::with_capacity(32);
        for c in n_even.into_iter().take(8) {
            encrypt_key.push(c);
        }
        for c in a_even.into_iter().take(12) {
            encrypt_key.push(c);
        }
        for c in s_odd.into_iter().take(12) {
            encrypt_key.push(c);
        }

        Some(Self {
            zcid,
            zcid_ext,
            enc_ver: "v2".to_string(),
            encrypt_key,
        })
    }

    pub fn encode_data_b64(&self, json_str: &str) -> Option<String> {
        let enc = aes_cbc_encrypt_zero_iv(self.encrypt_key.as_bytes(), json_str.as_bytes())?;
        Some(B64.encode(enc))
    }
}

fn split_even_odd(s: &str) -> (Vec<char>, Vec<char>) {
    let mut even = Vec::new();
    let mut odd = Vec::new();
    for (idx, ch) in s.chars().enumerate() {
        if idx % 2 == 0 {
            even.push(ch);
        } else {
            odd.push(ch);
        }
    }
    (even, odd)
}

/// Giải mã gói sự kiện WebSocket của Zalo (`encrypt`: 0, 1, 2, 3)
pub fn decode_event_data(parsed: &Value, cipher_key_b64: Option<&str>) -> Result<Value, String> {
    let raw_data = parsed
        .get("data")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Missing data string".to_string())?;
    let encrypt_type = parsed
        .get("encrypt")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "Missing encrypt number".to_string())?;

    if encrypt_type == 0 {
        return serde_json::from_str(raw_data).map_err(|e| e.to_string());
    }

    let b64_str = if encrypt_type == 1 {
        raw_data.to_string()
    } else {
        decode_uri_component(raw_data)
    };
    let decoded_buf = B64.decode(b64_str.trim()).map_err(|e| format!("B64 err: {}", e))?;

    let decrypted_buf = if encrypt_type == 1 {
        decoded_buf
    } else {
        let ck_str = cipher_key_b64.ok_or_else(|| "Missing cipher_key".to_string())?;
        if decoded_buf.len() < 48 {
            return Err("Invalid encrypted event length (<48)".into());
        }
        let key_bytes = B64.decode(ck_str.trim()).map_err(|e| format!("Key B64 err: {}", e))?;
        let iv = &decoded_buf[0..16];
        let aad = &decoded_buf[16..32];
        let ciphertext = &decoded_buf[32..];
        let payload = Payload {
            msg: ciphertext,
            aad,
        };
        match key_bytes.len() {
            16 => {
                let cipher = Aes128Gcm16::new_from_slice(&key_bytes).map_err(|e| e.to_string())?;
                cipher
                    .decrypt(iv.into(), payload)
                    .map_err(|_| "AES-128-GCM decrypt failed".to_string())?
            }
            32 => {
                let cipher = Aes256Gcm16::new_from_slice(&key_bytes).map_err(|e| e.to_string())?;
                cipher
                    .decrypt(iv.into(), payload)
                    .map_err(|_| "AES-256-GCM decrypt failed".to_string())?
            }
            other => return Err(format!("Unsupported GCM key len: {}", other)),
        }
    };

    let json_bytes = if encrypt_type == 3 {
        decrypted_buf
    } else {
        inflate_bytes(&decrypted_buf)?
    };

    serde_json::from_slice(&json_bytes).map_err(|e| format!("JSON parse err: {}", e))
}

fn inflate_bytes(input: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    if ZlibDecoder::new(input).read_to_end(&mut out).is_ok() && !out.is_empty() {
        return Ok(out);
    }
    out.clear();
    DeflateDecoder::new(input)
        .read_to_end(&mut out)
        .map_err(|e| format!("Inflate err: {}", e))?;
    Ok(out)
}
