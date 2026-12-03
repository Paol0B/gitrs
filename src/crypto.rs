//! Master key, AEAD for reversible secrets, hashes and random tokens.

use std::io::Write;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::{Digest, Sha256};

#[derive(Clone)]
pub struct MasterKey {
    key: [u8; 32],
}

impl MasterKey {
    /// Loads `master.key` or creates it (32 random bytes, mode 0600).
    pub fn load_or_create(path: &Path) -> Result<Self, String> {
        if path.exists() {
            let bytes =
                std::fs::read(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
            let key: [u8; 32] = bytes
                .as_slice()
                .try_into()
                .map_err(|_| format!("{} must contain exactly 32 bytes", path.display()))?;
            return Ok(Self { key });
        }
        let mut key = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut key);
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(path)
            .map_err(|e| format!("creating {}: {e}", path.display()))?;
        f.write_all(&key)
            .and_then(|_| f.sync_all())
            .map_err(|e| format!("writing {}: {e}", path.display()))?;
        Ok(Self { key })
    }

    #[cfg(test)]
    pub fn for_tests() -> Self {
        Self { key: [7u8; 32] }
    }

    fn subkey(&self, purpose: &str) -> [u8; 32] {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.key).expect("hmac key");
        mac.update(purpose.as_bytes());
        mac.finalize().into_bytes().into()
    }

    /// XChaCha20-Poly1305 with a random 24-byte nonce; output = nonce || ciphertext.
    pub fn encrypt(&self, plaintext: &[u8]) -> Vec<u8> {
        let cipher = XChaCha20Poly1305::new_from_slice(&self.subkey("aead")).expect("key size");
        let mut nonce = [0u8; 24];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        let ct = cipher
            .encrypt(&XNonce::from(nonce), plaintext)
            .expect("encryption cannot fail");
        let mut out = nonce.to_vec();
        out.extend_from_slice(&ct);
        out
    }

    pub fn decrypt(&self, data: &[u8]) -> Option<Vec<u8>> {
        if data.len() < 24 {
            return None;
        }
        let cipher = XChaCha20Poly1305::new_from_slice(&self.subkey("aead")).ok()?;
        let nonce: [u8; 24] = data[..24].try_into().ok()?;
        cipher.decrypt(&XNonce::from(nonce), &data[24..]).ok()
    }

    pub fn encrypt_str(&self, s: &str) -> Vec<u8> {
        self.encrypt(s.as_bytes())
    }

    pub fn decrypt_str(&self, data: &[u8]) -> Option<String> {
        self.decrypt(data).and_then(|v| String::from_utf8(v).ok())
    }

    /// Keyed MAC for derived values (CSRF tokens, stable fake identifiers).
    pub fn mac(&self, purpose: &str, data: &[u8]) -> Vec<u8> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(&self.subkey(purpose)).expect("hmac key");
        mac.update(data);
        mac.finalize().into_bytes().to_vec()
    }
}

pub fn sha256(data: &[u8]) -> Vec<u8> {
    Sha256::digest(data).to_vec()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("hmac key");
    mac.update(msg);
    mac.finalize().into_bytes().to_vec()
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    rand::rngs::OsRng.fill_bytes(&mut b);
    b
}

pub fn b64url(data: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(data)
}

pub fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).ok()
}

const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

/// Random alphanumeric string (rejection sampling, unbiased).
pub fn random_alnum(len: usize) -> String {
    let mut out = String::with_capacity(len);
    let mut rng = rand::rngs::OsRng;
    while out.len() < len {
        let b = (rng.next_u32() & 0xff) as u8;
        if (b as usize) < ALNUM.len() * 4 {
            out.push(ALNUM[(b as usize) % ALNUM.len()] as char);
        }
    }
    out
}

/// Secret token with a GitLab-style prefix: 256 bits of entropy.
pub fn new_token(prefix: &str) -> String {
    format!("{prefix}{}", random_alnum(43))
}

pub fn hash_token(token: &str) -> Vec<u8> {
    sha256(token.as_bytes())
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aead_roundtrip_and_tamper() {
        let k = MasterKey::for_tests();
        let ct = k.encrypt(b"secret");
        assert_eq!(k.decrypt(&ct).unwrap(), b"secret");
        let mut bad = ct.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(k.decrypt(&bad).is_none());
        assert_ne!(k.encrypt(b"secret"), ct);
    }

    #[test]
    fn tokens() {
        let t = new_token("glpat-");
        assert!(t.starts_with("glpat-") && t.len() == 49);
        assert!(constant_time_eq(b"ab", b"ab") && !constant_time_eq(b"ab", b"ac"));
    }
}
