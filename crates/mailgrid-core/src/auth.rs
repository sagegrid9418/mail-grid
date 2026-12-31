use rand::RngCore;
use sha2::{Digest, Sha256};

const SHA256_PREFIX: &[u8] = b"sha256:";

pub fn normalize_address(input: &str) -> Result<String, String> {
    let v = input.trim().to_ascii_lowercase();
    if v.len() > 254 || v.len() < 3 || v.matches('@').count() != 1 {
        return Err("enter a valid email address".to_string());
    }
    if v.chars()
        .any(|c| matches!(c, ' ' | '\t' | '\r' | '\n' | '<' | '>' | ';' | ',' | '/'))
    {
        return Err("enter a valid email address".to_string());
    }
    let mut parts = v.splitn(2, '@');
    let local = parts.next().unwrap_or("");
    let domain = parts.next().unwrap_or("");
    if local.is_empty() || domain.is_empty() {
        return Err("enter a valid email address".to_string());
    }
    Ok(v)
}

pub fn generate_password() -> String {
    let mut buf = [0u8; 18];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
}

/// Prehash new passwords with SHA-256 so bcrypt imposes no 72-byte limit.
/// Keeps exact binary format compatibility with Go's `sha256:<bcrypt>` hashes.
pub fn hash_password(password: &str) -> Result<Vec<u8>, String> {
    let digest = Sha256::digest(password.as_bytes());
    let hashed = bcrypt::hash(digest.as_slice(), bcrypt::DEFAULT_COST)
        .map_err(|e| format!("password hash failed: {e}"))?;
    let mut out = Vec::with_capacity(SHA256_PREFIX.len() + hashed.len());
    out.extend_from_slice(SHA256_PREFIX);
    out.extend_from_slice(hashed.as_bytes());
    Ok(out)
}

/// Verifies both `sha256:`-prefixed bcrypt hashes and legacy raw bcrypt hashes.
pub fn verify_password(password: &str, stored_hash: &[u8]) -> bool {
    if let Some(rest) = stored_hash.strip_prefix(SHA256_PREFIX) {
        let Ok(hash_str) = std::str::from_utf8(rest) else {
            return false;
        };
        let digest = Sha256::digest(password.as_bytes());
        bcrypt::verify(digest.as_slice(), hash_str).unwrap_or(false)
    } else {
        let Ok(hash_str) = std::str::from_utf8(stored_hash) else {
            return false;
        };
        bcrypt::verify(password.as_bytes(), hash_str).unwrap_or(false)
    }
}
