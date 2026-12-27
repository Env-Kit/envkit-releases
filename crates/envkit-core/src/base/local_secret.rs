//! A small secret kept in the data folder (the own-domain Cloudflare token, #220).
//!
//! Windows: sealed with DPAPI for the current user (CryptProtectData), so a copy of the file is
//! useless on another account or machine. Elsewhere the file's own permissions (0600) are the
//! protection, as for `config.toml`, `mcp.json` and `share.json`. The sealed form is a string
//! with a scheme prefix, so a later cipher can be added without guessing what a file holds.

use base64::Engine as _;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// The secret as it goes in the file.
pub fn seal(secret: &str) -> Result<String, String> {
    #[cfg(windows)]
    {
        Ok(format!("dpapi:{}", B64.encode(dpapi::protect(secret.as_bytes())?)))
    }
    #[cfg(not(windows))]
    {
        Ok(format!("plain:{}", B64.encode(secret.as_bytes())))
    }
}

/// The secret back, or `None` when the file's value can't be read on this machine/account.
pub fn unseal(sealed: &str) -> Option<String> {
    let (scheme, body) = sealed.split_once(':')?;
    let bytes = B64.decode(body).ok()?;
    let plain = match scheme {
        "plain" => bytes,
        #[cfg(windows)]
        "dpapi" => dpapi::unprotect(&bytes)?,
        _ => return None,
    };
    String::from_utf8(plain).ok()
}

#[cfg(windows)]
mod dpapi {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

    fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr().cast_mut() }
    }

    /// Copies the output blob and frees it (LocalFree, as the API asks).
    fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        if out.pbData.is_null() {
            return Vec::new();
        }
        // SAFETY: the API returned `cbData` bytes at `pbData`, ours to free once copied.
        let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
        unsafe { LocalFree(out.pbData.cast()) };
        v
    }

    pub fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
        let input = blob(data);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: input points at `data` for the call; out is written by the API.
        let ok = unsafe { CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out) };
        if ok == 0 {
            return Err(format!("Windows couldn't encrypt it ({})", std::io::Error::last_os_error()));
        }
        Ok(take(out))
    }

    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        let input = blob(data);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: as in protect.
        let ok = unsafe { CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out) };
        (ok != 0).then(|| take(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seals_and_unseals() {
        let s = seal("cf-token-123").unwrap();
        assert!(!s.contains("cf-token-123"));
        assert_eq!(unseal(&s).as_deref(), Some("cf-token-123"));
        assert_eq!(unseal("plain:Y2Y="), Some("cf".to_string()));
        assert_eq!(unseal("nope"), None);
        assert_eq!(unseal("future:AAAA"), None);
        assert_eq!(unseal("plain:not base64!"), None);
        // Garbage behind the DPAPI scheme: refused, never a panic (on unix the scheme is unknown).
        assert_eq!(unseal("dpapi:AAECAwQFBgcICQ=="), None);
        assert_eq!(unseal("dpapi:"), None);
    }
}
