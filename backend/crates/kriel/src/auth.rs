use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use argon2::password_hash::rand_core::OsRng as PwOsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};

use crate::crypto::{random_token, sha256_hex};

pub const SESSION_COOKIE: &str = "kriel_session";
pub const SESSION_TTL_SECS: i64 = 7 * 24 * 3600;

pub fn hash_password(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut PwOsRng);
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(19456, 2, 1, None).map_err(|e| e.to_string())?);
    argon2
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else { return false };
    Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(19456, 2, 1, None).unwrap_or_default())
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub fn new_session_token() -> String {
    random_token(32)
}

pub fn hash_token(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

pub fn new_csrf_token() -> String {
    random_token(24)
}

pub fn new_api_token() -> String {
    format!("kriel_{}", random_token(32))
}

/// Sliding-window login rate limiter: 5 failed attempts per IP per 5 minutes.
pub struct LoginLimiter {
    attempts: Mutex<HashMap<IpAddr, VecDeque<Instant>>>,
    max_failures: usize,
    window: Duration,
}

impl LoginLimiter {
    pub fn new() -> Self {
        LoginLimiter { attempts: Mutex::new(HashMap::new()), max_failures: 5, window: Duration::from_secs(300) }
    }
    /// Returns Err(retry_after_secs) if this IP is currently blocked.
    pub fn check(&self, ip: IpAddr) -> Result<(), u64> {
        let mut map = self.attempts.lock().unwrap();
        let now = Instant::now();
        let q = map.entry(ip).or_default();
        while let Some(front) = q.front() {
            if now.duration_since(*front) > self.window {
                q.pop_front();
            } else {
                break;
            }
        }
        if q.len() >= self.max_failures {
            let oldest = *q.front().unwrap();
            let remaining = self.window.saturating_sub(now.duration_since(oldest));
            Err(remaining.as_secs().max(1))
        } else {
            Ok(())
        }
    }
    pub fn record_failure(&self, ip: IpAddr) {
        let mut map = self.attempts.lock().unwrap();
        let q = map.entry(ip).or_default();
        q.push_back(Instant::now());
        if q.len() > self.max_failures * 2 {
            q.pop_front();
        }
    }
    pub fn record_success(&self, ip: IpAddr) {
        self.attempts.lock().unwrap().remove(&ip);
    }
    pub fn clear(&self) {
        self.attempts.lock().unwrap().clear();
    }
}

impl Default for LoginLimiter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_roundtrip() {
        let h = hash_password("correct horse battery").unwrap();
        assert!(verify_password("correct horse battery", &h));
        assert!(!verify_password("wrong", &h));
        assert!(h.starts_with("$argon2id$"));
    }

    #[test]
    fn limiter_blocks_after_failures() {
        let l = LoginLimiter::new();
        let ip: IpAddr = "127.0.0.1".parse().unwrap();
        for _ in 0..5 {
            assert!(l.check(ip).is_ok());
            l.record_failure(ip);
        }
        assert!(l.check(ip).is_err());
        l.record_success(ip);
        assert!(l.check(ip).is_ok());
    }
}
