use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use axum::http::{HeaderMap, header};

const SESSION_COOKIE_NAME: &str = "aavin_session";
const SESSION_TTL_SECS: u64 = 10 * 365 * 24 * 3600;
const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
const RATE_LIMIT_MAX_FAILURES: u32 = 10;

pub struct OperatorAuth {
    token: String,
    hmac_key: [u8; 32],
    failures: Mutex<HashMap<String, Vec<Instant>>>,
}

impl OperatorAuth {
    pub fn load_or_init(data_dir: &Path) -> Result<Self> {
        let token = if let Ok(env_tok) = std::env::var("AAVIN_API_TOKEN")
            && !env_tok.trim().is_empty()
        {
            env_tok.trim().to_string()
        } else {
            let token_path = data_dir.join(".aavin_api_token");
            anyhow::ensure!(
                !token_path.is_symlink(),
                "operator token must not be a symlink"
            );
            if let Ok(existing) = fs::read_to_string(&token_path)
                && !existing.trim().is_empty()
            {
                existing.trim().to_string()
            } else {
                let generated = generate_hex_token_32()?;
                fs::create_dir_all(data_dir)?;
                let mut f = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&token_path)
                    .with_context(|| format!("create {}", token_path.display()))?;
                use std::io::Write;
                f.write_all(generated.as_bytes())?;
                f.write_all(b"\n")?;
                generated
            }
        };

        let mut mac_input = Vec::with_capacity(token.len() + 16);
        mac_input.extend_from_slice(b"aavin-session:");
        mac_input.extend_from_slice(token.as_bytes());
        let hmac_key = sha256(&mac_input);

        Ok(Self {
            token,
            hmac_key,
            failures: Mutex::new(HashMap::new()),
        })
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn verify_token(&self, candidate: &str) -> bool {
        let cand = candidate.trim();
        !cand.is_empty() && constant_time_eq(cand.as_bytes(), self.token.as_bytes())
    }

    pub fn is_token_header_authorized(&self, headers: &HeaderMap) -> bool {
        if let Some(auth_val) = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
        {
            let trimmed = auth_val.trim();
            if trimmed.len() >= 7
                && trimmed[..7].eq_ignore_ascii_case("bearer ")
                && self.verify_token(&trimmed[7..])
            {
                return true;
            }
        }
        if let Some(hdr_tok) = headers.get("x-aavin-token").and_then(|v| v.to_str().ok())
            && self.verify_token(hdr_tok)
        {
            return true;
        }
        false
    }

    pub fn is_cookie_authorized(&self, headers: &HeaderMap) -> bool {
        if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
            for part in cookie_hdr.split(';') {
                let kv = part.trim();
                if let Some(val) = kv.strip_prefix(&format!("{SESSION_COOKIE_NAME}="))
                    && self.verify_session_value(val.trim())
                {
                    return true;
                }
            }
        }
        false
    }

    pub fn is_authorized_headers(&self, headers: &HeaderMap) -> bool {
        self.is_token_header_authorized(headers) || self.is_cookie_authorized(headers)
    }

    pub fn check_rate_limit(&self, client_key: &str) -> Result<(), u64> {
        let now = Instant::now();
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        let entries = map.entry(client_key.to_string()).or_default();
        entries.retain(|&ts| now.duration_since(ts) < RATE_LIMIT_WINDOW);
        if entries.len() >= RATE_LIMIT_MAX_FAILURES as usize {
            let oldest = entries[0];
            let rem = RATE_LIMIT_WINDOW
                .saturating_sub(now.duration_since(oldest))
                .as_secs()
                .max(1);
            return Err(rem);
        }
        Ok(())
    }

    pub fn record_failure(&self, client_key: &str) {
        let now = Instant::now();
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 1024 {
            map.retain(|_, v| {
                v.retain(|&ts| now.duration_since(ts) < RATE_LIMIT_WINDOW);
                !v.is_empty()
            });
        }
        let entries = map.entry(client_key.to_string()).or_default();
        entries.retain(|&ts| now.duration_since(ts) < RATE_LIMIT_WINDOW);
        entries.push(now);
    }

    pub fn clear_failures(&self, client_key: &str) {
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(client_key);
    }

    pub fn mint_session_cookie(&self) -> String {
        let now_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let exp = now_s + SESSION_TTL_SECS;
        let payload = exp.to_string();
        let mac_hex = to_hex(&hmac_sha256(&self.hmac_key, payload.as_bytes()));
        if Self::cookie_secure_enabled() {
            format!(
                "{SESSION_COOKIE_NAME}={payload}.{mac_hex}; HttpOnly; SameSite=Strict; Secure; Path=/; Max-Age={SESSION_TTL_SECS}"
            )
        } else {
            format!(
                "{SESSION_COOKIE_NAME}={payload}.{mac_hex}; HttpOnly; SameSite=Strict; Path=/; Max-Age={SESSION_TTL_SECS}"
            )
        }
    }

    pub fn cookie_secure_enabled() -> bool {
        std::env::var("AAVIN_COOKIE_SECURE")
            .ok()
            .is_some_and(|v| crate::config::parse_bool_env(&v))
    }

    pub fn clear_session_cookie() -> String {
        if Self::cookie_secure_enabled() {
            "aavin_session=; HttpOnly; SameSite=Strict; Secure; Path=/; Max-Age=0".to_string()
        } else {
            "aavin_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0".to_string()
        }
    }

    fn verify_session_value(&self, raw: &str) -> bool {
        let Some((exp_str, mac_hex)) = raw.split_once('.') else {
            return false;
        };
        let Ok(exp) = exp_str.parse::<u64>() else {
            return false;
        };
        let now_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if now_s >= exp {
            return false;
        }
        let expected_hex = to_hex(&hmac_sha256(&self.hmac_key, exp_str.as_bytes()));
        constant_time_eq(mac_hex.as_bytes(), expected_hex.as_bytes())
    }
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn generate_hex_token_32() -> Result<String> {
    let mut buf = [0u8; 32];
    let mut f = OpenOptions::new().read(true).open("/dev/urandom")?;
    f.read_exact(&mut buf)?;
    Ok(to_hex(&buf))
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let h = sha256(key);
        key_block[..32].copy_from_slice(&h);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }
    let mut inner = Vec::with_capacity(64 + msg.len());
    inner.extend_from_slice(&ipad);
    inner.extend_from_slice(msg);
    let inner_hash = sha256(&inner);

    let mut outer = Vec::with_capacity(64 + 32);
    outer.extend_from_slice(&opad);
    outer.extend_from_slice(&inner_hash);
    sha256(&outer)
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        let vals = [a, b, c, d, e, f, g, hh];
        for i in 0..8 {
            h[i] = h[i].wrapping_add(vals[i]);
        }
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_sha256_matches_rfc4231_case1() {
        let key = [0x0bu8; 20];
        let msg = b"Hi There";
        let mac = to_hex(&hmac_sha256(&key, msg));
        assert_eq!(
            mac,
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    #[test]
    fn session_cookie_rejects_tampering_and_rate_limits() {
        let dir = std::env::temp_dir().join(format!("aavin_auth_unit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let auth = OperatorAuth::load_or_init(&dir).unwrap();
        assert_eq!(auth.token().len(), 64);

        let cookie = auth.mint_session_cookie();
        let val = cookie
            .split(';')
            .next()
            .unwrap()
            .strip_prefix("aavin_session=")
            .unwrap();
        assert!(auth.verify_session_value(val));
        assert!(!auth.verify_session_value(&format!("{val}x")));
        assert!(!auth.verify_session_value("1.0000"));

        for _ in 0..10 {
            assert!(auth.check_rate_limit("1.2.3.4").is_ok());
            auth.record_failure("1.2.3.4");
        }
        assert!(auth.check_rate_limit("1.2.3.4").is_err());
        auth.clear_failures("1.2.3.4");
        assert!(auth.check_rate_limit("1.2.3.4").is_ok());

        let _ = fs::remove_dir_all(&dir);
    }
}
