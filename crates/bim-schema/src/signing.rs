//! Ed25519 manifest + `.wasm` SHA-256 signing and verification helpers for trade packages
//! (spec/plugins.md, "Trade packages, signing & semver ABI").
//!
//! Signed message bytes:
//! `canonical_manifest_json_without_signature_sorted_keys` (UTF-8), optionally followed by
//! `\n<lowercase-hex-sha256-of-wasm-engine>` when the manifest declares `"engine"`.
//!
//! Both `public_key` (32 raw Ed25519 bytes) and `signature` (64 raw Ed25519 bytes) are encoded
//! with strict standard RFC 4648 base64 (with `=` padding, rejecting whitespace and non-zero
//! trailing pad bits).

use std::fs;
use std::path::{Component, Path};

use ring::digest::{digest, SHA256};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};

use crate::json::{self, Json};

/// Length of an Ed25519 raw public key in bytes.
pub const ED25519_PUBLIC_KEY_LEN: usize = 32;
/// Length of an Ed25519 raw signature in bytes.
pub const ED25519_SIGNATURE_LEN: usize = 64;

/// Computes lowercase hexadecimal SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let d = digest(&SHA256, bytes);
    let mut out = String::with_capacity(64);
    for &b in d.as_ref() {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Encodes `bytes` as standard RFC 4648 base64 with `=` padding.
pub fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((n >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Decodes strict standard RFC 4648 base64 (no whitespace, exact padding, zero trailing pad bits).
pub fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let bytes = input.as_bytes();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if bytes.len() % 4 != 0 {
        return Err("invalid base64: length must be a multiple of 4".to_string());
    }
    let val = |b: u8| -> Result<u8, String> {
        match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(format!("invalid base64 character `{}`", b as char)),
        }
    };
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let chunks = bytes.chunks_exact(4);
    let total = chunks.len();
    for (idx, chunk) in chunks.enumerate() {
        let is_last = idx + 1 == total;
        let pad = match (chunk[2] == b'=', chunk[3] == b'=') {
            (false, false) => 0,
            (false, true) => 1,
            (true, true) => 2,
            (true, false) => return Err("invalid base64 padding".to_string()),
        };
        if pad > 0 && !is_last {
            return Err("invalid base64 padding before end of input".to_string());
        }
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        if pad == 2 {
            if (b & 0x0f) != 0 {
                return Err("invalid base64: non-zero trailing padding bits".to_string());
            }
            out.push((a << 2) | (b >> 4));
        } else if pad == 1 {
            let c = val(chunk[2])?;
            if (c & 0x03) != 0 {
                return Err("invalid base64: non-zero trailing padding bits".to_string());
            }
            out.push((a << 2) | (b >> 4));
            out.push(((b & 0x0f) << 4) | (c >> 2));
        } else {
            let c = val(chunk[2])?;
            let d = val(chunk[3])?;
            out.push((a << 2) | (b >> 4));
            out.push(((b & 0x0f) << 4) | (c >> 2));
            out.push(((c & 0x03) << 6) | d);
        }
    }
    Ok(out)
}

/// Generates a fresh Ed25519 PKCS#8 private key document.
pub fn generate_ed25519_keypair_pkcs8() -> Result<Vec<u8>, String> {
    let rng = SystemRandom::new();
    let doc = Ed25519KeyPair::generate_pkcs8(&rng)
        .map_err(|_| "failed to generate Ed25519 keypair".to_string())?;
    Ok(doc.as_ref().to_vec())
}

fn keypair_from_bytes(key: &[u8]) -> Result<Ed25519KeyPair, String> {
    if key.len() == 32 {
        let seed: [u8; 32] = key.try_into().expect("checked 32 bytes");
        Ed25519KeyPair::from_seed_unchecked(&seed)
            .map_err(|_| "invalid Ed25519 32-byte seed".to_string())
    } else {
        Ed25519KeyPair::from_pkcs8(key)
            .map_err(|_| "invalid Ed25519 PKCS#8 private key".to_string())
    }
}

/// Returns the 32-byte raw Ed25519 public key for a PKCS#8 private key or 32-byte seed.
pub fn ed25519_public_key_bytes(key: &[u8]) -> Result<[u8; ED25519_PUBLIC_KEY_LEN], String> {
    let kp = keypair_from_bytes(key)?;
    kp.public_key()
        .as_ref()
        .try_into()
        .map_err(|_| "unexpected Ed25519 public key length".to_string())
}

/// Returns the canonical bytes signed by Ed25519 for a `trade.json` object:
/// compact sorted-key JSON without `"signature"`, plus `\n<sha256-hex>` if `engine_bytes` is `Some`.
pub(crate) fn signing_payload(manifest: &Json, engine_sha256_hex: Option<&str>) -> Vec<u8> {
    let mut canonical = String::new();
    json::write_canonical(manifest, &mut canonical, Some("signature"));
    let mut out = canonical.into_bytes();
    if let Some(hex) = engine_sha256_hex {
        out.push(b'\n');
        out.extend_from_slice(hex.as_bytes());
    }
    out
}

/// Verifies raw base64 `public_key` and `signature` against `manifest` and optional `engine_bytes`.
pub(crate) fn verify_parsed_manifest(
    manifest: &Json,
    public_key_b64: &str,
    signature_b64: &str,
    engine_bytes: Option<&[u8]>,
) -> Result<(), String> {
    let pk = base64_decode(public_key_b64)
        .map_err(|e| format!("invalid `public_key` base64: {e}"))?;
    if pk.len() != ED25519_PUBLIC_KEY_LEN {
        return Err(format!(
            "invalid `public_key` length: expected {ED25519_PUBLIC_KEY_LEN} bytes, got {}",
            pk.len()
        ));
    }
    let sig = base64_decode(signature_b64)
        .map_err(|e| format!("invalid `signature` base64: {e}"))?;
    if sig.len() != ED25519_SIGNATURE_LEN {
        return Err(format!(
            "invalid `signature` length: expected {ED25519_SIGNATURE_LEN} bytes, got {}",
            sig.len()
        ));
    }
    let engine_hex = engine_bytes.map(sha256_hex);
    let payload = signing_payload(manifest, engine_hex.as_deref());
    UnparsedPublicKey::new(&ED25519, &pk)
        .verify(&payload, &sig)
        .map_err(|_| "Ed25519 signature verification failed".to_string())
}

/// Signs `manifest_json` (injecting `"public_key"` and `"signature"`) with an Ed25519 PKCS#8
/// private key or deterministic 32-byte seed, binding optional `engine_bytes` via SHA-256 hex.
pub fn sign_package_manifest(
    manifest_json: &str,
    engine_bytes: Option<&[u8]>,
    key: &[u8],
) -> Result<String, String> {
    let kp = keypair_from_bytes(key)?;
    let pk_b64 = base64_encode(kp.public_key().as_ref());
    let parsed = json::parse(manifest_json).map_err(|e| format!("malformed manifest JSON: {e}"))?;
    let Json::Object(mut members) = parsed else {
        return Err("manifest must be a JSON object".to_string());
    };
    members.retain(|(k, _)| k != "public_key" && k != "signature");
    members.push(("public_key".to_string(), Json::Str(pk_b64)));
    let without_sig = Json::Object(members);
    let engine_hex = engine_bytes.map(sha256_hex);
    let payload = signing_payload(&without_sig, engine_hex.as_deref());
    let sig_b64 = base64_encode(kp.sign(&payload).as_ref());
    let Json::Object(mut signed_members) = without_sig else {
        unreachable!();
    };
    signed_members.push(("signature".to_string(), Json::Str(sig_b64)));
    Ok(Json::Object(signed_members).to_canonical_json())
}

/// Reads `engine_rel` from inside `package_dir`, rejecting path traversal and escaping symlinks.
pub(crate) fn read_confined_engine(package_dir: &Path, engine_rel: &str) -> Result<Vec<u8>, String> {
    let rel = Path::new(engine_rel);
    if rel.is_absolute()
        || rel.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(format!("`engine` path `{engine_rel}` escapes the package directory"));
    }
    let root = package_dir
        .canonicalize()
        .map_err(|e| format!("cannot resolve package directory: {e}"))?;
    let full = package_dir.join(rel);
    let canonical = full
        .canonicalize()
        .map_err(|e| format!("cannot read signed engine `{engine_rel}`: {e}"))?;
    if !canonical.starts_with(&root) {
        return Err(format!("signed engine `{engine_rel}` escapes the package directory"));
    }
    fs::read(&canonical).map_err(|e| format!("cannot read signed engine `{engine_rel}`: {e}"))
}

/// Signs `<package_dir>/trade.json` in place using `key` (PKCS#8 Ed25519 key or 32-byte seed),
/// binding the package's `.wasm` `engine` file (if declared) by SHA-256.
pub fn sign_package(package_dir: &Path, key: &[u8]) -> Result<(), String> {
    let manifest_path = package_dir.join("trade.json");
    let text = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let parsed = json::parse(&text).map_err(|e| format!("malformed manifest JSON: {e}"))?;
    let engine_rel = match &parsed {
        Json::Object(members) => match members.iter().find(|(k, _)| k == "engine") {
            Some((_, Json::Str(s))) => Some(s.clone()),
            Some((_, other)) => {
                return Err(format!("`engine` must be a string, found {}", other.type_name()))
            }
            None => None,
        },
        _ => return Err("manifest must be a JSON object".to_string()),
    };
    let engine_bytes = match engine_rel {
        Some(rel) => Some(read_confined_engine(package_dir, &rel)?),
        None => None,
    };
    let signed_json = sign_package_manifest(&text, engine_bytes.as_deref(), key)?;
    fs::write(&manifest_path, signed_json)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))
}

/// Validates `<package_dir>/trade.json` (including ABI semver range and Ed25519 signature over
/// the manifest and `.wasm` engine bytes if present). Returns `Ok(true)` if signed and verified,
/// `Ok(false)` if unsigned, or `Err(reason)` if malformed or tampered.
pub fn verify_package(package_dir: &Path) -> Result<bool, String> {
    let dir_name = package_dir
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("{}: invalid package directory name", package_dir.display()))?;
    let manifest_path = package_dir.join("trade.json");
    let pkg = crate::package::read_package(std::ffi::OsStr::new(dir_name), &manifest_path)?;
    Ok(pkg.info.signed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trip_and_strict_rejections() {
        for raw in [b"".as_slice(), b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar", &[0, 255, 128, 63]] {
            let enc = base64_encode(raw);
            assert_eq!(base64_decode(&enc).unwrap(), raw);
        }
        for bad in ["abc", "ab=c", "ab==AAAA", "ab!=", "a b=", "a==="] {
            assert!(base64_decode(bad).is_err(), "{bad:?}");
        }
        // Non-zero trailing pad bits (`'B'` has low nibble 0001 instead of 0000).
        assert!(base64_decode("AB==").is_err());
        assert!(base64_decode("AAB=").is_err());
    }

    #[test]
    fn sign_and_verify_manifest_and_engine_detects_tampering() {
        let seed = [42u8; 32];
        let manifest = r#"{"package":"fire","version":"1.0.0","abi":"openbim:trade@^1.0","kinds":{"fire:Sprinkler":{"props":{"x":"num"}}},"engine":"fire.wasm"}"#;
        let wasm = b"\0asm\x01\0\0\0sample-payload";
        let signed = sign_package_manifest(manifest, Some(wasm), &seed).unwrap();
        let parsed = json::parse(&signed).unwrap();
        let Json::Object(ref members) = parsed else { panic!() };
        let pk = match members.iter().find(|(k, _)| k == "public_key").unwrap() {
            (_, Json::Str(s)) => s.as_str(),
            _ => panic!(),
        };
        let sig = match members.iter().find(|(k, _)| k == "signature").unwrap() {
            (_, Json::Str(s)) => s.as_str(),
            _ => panic!(),
        };
        verify_parsed_manifest(&parsed, pk, sig, Some(wasm)).unwrap();
        // Tampered wasm rejected.
        assert!(verify_parsed_manifest(&parsed, pk, sig, Some(b"\0asm\x01\0\0\0tampered")).is_err());
        // Missing wasm rejected.
        assert!(verify_parsed_manifest(&parsed, pk, sig, None).is_err());
        // Tampered manifest rejected.
        let tampered = signed.replace("1.0.0", "1.0.1");
        let t_parsed = json::parse(&tampered).unwrap();
        assert!(verify_parsed_manifest(&t_parsed, pk, sig, Some(wasm)).is_err());
    }
}
