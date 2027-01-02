//! Signed checkpoint snapshots recording a compaction horizon `VV_c`.
//!
//! Checkpoints are signed with Ed25519 (via `ring`) over a SHA-256 digest of the canonical payload
//! (`vv`, `content_hash`, compacted `ops`, `public_key`). Any tampering fails verification cleanly.

use ring::digest::{digest, SHA256};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};

use crate::codec::{put_ops, put_u32, put_u64, put_vv, Reader};
use crate::error::SyncError;
use crate::log::{materialize_ops, VersionVector};
use crate::op::StampedOp;

const SIGN_DOMAIN: &[u8] = b"BIMS-CKPT-V1";
const CKPT_MAGIC: &[u8; 4] = b"BMCK";
const CKPT_VERSION: u32 = 1;

/// A signed compaction snapshot at horizon `vv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    /// Compaction horizon `VV_c`.
    pub vv: VersionVector,
    /// Exact `Document::content_hash()` of the materialized live state.
    pub content_hash: u64,
    /// Minimal canonical stamped ops representing the live state at `vv`.
    pub ops: Vec<StampedOp>,
    /// Ed25519 public key (32 bytes) that produced `signature`.
    pub public_key: [u8; 32],
    /// SHA-256 digest of the canonical payload (`vv`, `content_hash`, `ops`, `public_key`).
    pub sha256: [u8; 32],
    /// Ed25519 signature over `b"BIMS-CKPT-V1" || sha256`.
    pub signature: [u8; 64],
}

impl Checkpoint {
    /// Generates a new Ed25519 PKCS#8 private key for signing project checkpoints.
    pub fn generate_signing_key() -> Result<Vec<u8>, SyncError> {
        let rng = SystemRandom::new();
        let doc = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| SyncError::Corrupt("failed to generate checkpoint Ed25519 signing key".to_string()))?;
        Ok(doc.as_ref().to_vec())
    }

    /// Creates and signs a checkpoint at horizon `vv` over `ops` using a PKCS#8 Ed25519 key.
    pub fn sign(vv: VersionVector, ops: Vec<StampedOp>, pkcs8: &[u8]) -> Result<Checkpoint, SyncError> {
        for op in &ops {
            op.check().map_err(|why| SyncError::Protocol(format!("invalid checkpoint op: {why}")))?;
            let max_c = vv.get(&op.stamp.peer).copied().unwrap_or(0);
            if op.stamp.counter > max_c {
                return Err(SyncError::Protocol(format!(
                    "checkpoint op ({}, {}) exceeds horizon counter {max_c}",
                    op.stamp.counter, op.stamp.peer
                )));
            }
        }
        let keypair = Ed25519KeyPair::from_pkcs8(pkcs8)
            .map_err(|_| SyncError::Corrupt("invalid checkpoint Ed25519 PKCS#8 key".to_string()))?;
        let public_key: [u8; 32] = keypair
            .public_key()
            .as_ref()
            .try_into()
            .map_err(|_| SyncError::Corrupt("unexpected Ed25519 public key length".to_string()))?;
        let content_hash = materialize_ops(ops.iter().map(|o| (o.stamp, &o.op))).doc.content_hash();
        let payload = payload_bytes(&vv, content_hash, &ops, &public_key);
        let sha = digest(&SHA256, &payload);
        let sha256: [u8; 32] = sha.as_ref().try_into().unwrap();
        let mut msg = Vec::with_capacity(SIGN_DOMAIN.len() + sha256.len());
        msg.extend_from_slice(SIGN_DOMAIN);
        msg.extend_from_slice(&sha256);
        let sig = keypair.sign(&msg);
        let signature: [u8; 64] = sig.as_ref().try_into().unwrap();
        Ok(Checkpoint { vv, content_hash, ops, public_key, sha256, signature })
    }

    /// Verifies the SHA-256 digest, Ed25519 signature, horizon bounds, and live `content_hash`.
    pub fn verify(&self) -> Result<(), String> {
        for (&peer, &counter) in &self.vv {
            if counter == 0 || counter > crate::op::MAX_COUNTER {
                return Err(format!("checkpoint horizon has out-of-range counter {counter} for peer {peer}"));
            }
        }
        for op in &self.ops {
            op.check()?;
            let max_c = self.vv.get(&op.stamp.peer).copied().unwrap_or(0);
            if op.stamp.counter > max_c {
                return Err(format!(
                    "checkpoint op ({}, {}) exceeds horizon counter {max_c}",
                    op.stamp.counter, op.stamp.peer
                ));
            }
        }
        let payload = payload_bytes(&self.vv, self.content_hash, &self.ops, &self.public_key);
        let actual_sha = digest(&SHA256, &payload);
        if actual_sha.as_ref() != self.sha256 {
            return Err("checkpoint SHA-256 integrity check failed".to_string());
        }
        let mut msg = Vec::with_capacity(SIGN_DOMAIN.len() + self.sha256.len());
        msg.extend_from_slice(SIGN_DOMAIN);
        msg.extend_from_slice(&self.sha256);
        UnparsedPublicKey::new(&ED25519, &self.public_key)
            .verify(&msg, &self.signature)
            .map_err(|_| "checkpoint Ed25519 signature verification failed".to_string())?;
        let computed_hash = materialize_ops(self.ops.iter().map(|o| (o.stamp, &o.op))).doc.content_hash();
        if computed_hash != self.content_hash {
            return Err(format!(
                "checkpoint content_hash mismatch: expected {:016x}, got {:016x}",
                self.content_hash, computed_hash
            ));
        }
        Ok(())
    }

    /// Encodes the checkpoint canonically into bytes for SQLite storage or wire framing.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(CKPT_MAGIC);
        put_u32(&mut out, CKPT_VERSION);
        self.put_body(&mut out);
        out
    }

    /// Appends the canonical checkpoint body (without magic/version) to `out`.
    pub(crate) fn put_body(&self, out: &mut Vec<u8>) {
        put_vv(out, &self.vv);
        put_u64(out, self.content_hash);
        put_ops(out, &self.ops);
        out.extend_from_slice(&self.public_key);
        out.extend_from_slice(&self.sha256);
        out.extend_from_slice(&self.signature);
    }

    /// Decodes a checkpoint from canonical bytes (checks magic, version, and trailing bytes).
    pub fn decode(bytes: &[u8]) -> Result<Checkpoint, String> {
        let mut r = Reader::new(bytes);
        let magic = r.u32().map_err(|_| "checkpoint too short".to_string())?;
        if magic.to_le_bytes() != *CKPT_MAGIC {
            return Err("bad checkpoint magic".to_string());
        }
        let ver = r.u32()?;
        if ver != CKPT_VERSION {
            return Err(format!("unsupported checkpoint version {ver}"));
        }
        let ckpt = Checkpoint::read_body(&mut r)?;
        r.finish()?;
        Ok(ckpt)
    }

    /// Reads the canonical checkpoint body from `r`.
    pub(crate) fn read_body(r: &mut Reader<'_>) -> Result<Checkpoint, String> {
        let vv = r.vv()?;
        let content_hash = r.u64()?;
        let ops = r.ops()?;
        let public_key = r.fixed::<32>()?;
        let sha256 = r.fixed::<32>()?;
        let signature = r.fixed::<64>()?;
        Ok(Checkpoint { vv, content_hash, ops, public_key, sha256, signature })
    }

    /// Lowercase hex of `sha256`.
    pub fn sha256_hex(&self) -> String {
        hex_encode(&self.sha256)
    }

    /// Lowercase hex of `public_key`.
    pub fn public_key_hex(&self) -> String {
        hex_encode(&self.public_key)
    }

    /// Lowercase hex of `signature`.
    pub fn signature_hex(&self) -> String {
        hex_encode(&self.signature)
    }
}

fn payload_bytes(vv: &VersionVector, content_hash: u64, ops: &[StampedOp], public_key: &[u8; 32]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(SIGN_DOMAIN);
    put_vv(&mut out, vv);
    put_u64(&mut out, content_hash);
    put_ops(&mut out, ops);
    out.extend_from_slice(public_key);
    out
}

/// Encodes bytes as lowercase hexadecimal.
pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Decodes lowercase/uppercase hexadecimal into bytes.
pub(crate) fn hex_decode(text: &str) -> Result<Vec<u8>, String> {
    if !text.len().is_multiple_of(2) {
        return Err("hex string has odd length".to_string());
    }
    let val = |b: u8| -> Result<u8, String> {
        match b {
            b'0'..=b'9' => Ok(b - b'0'),
            b'a'..=b'f' => Ok(b - b'a' + 10),
            b'A'..=b'F' => Ok(b - b'A' + 10),
            _ => Err(format!("invalid hex byte `{}`", b as char)),
        }
    };
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        out.push((val(chunk[0])? << 4) | val(chunk[1])?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::op::{SyncOp, SyncValue};
    use crate::Stamp;

    #[test]
    fn sign_encode_decode_verify_and_tamper_detection() {
        let key = Checkpoint::generate_signing_key().unwrap();
        let vv = VersionVector::from([(7, 5)]);
        let ops = vec![
            StampedOp { stamp: Stamp { counter: 1, peer: 7 }, op: SyncOp::Create { name: "W1".into(), kind: "Wall".into() } },
            StampedOp {
                stamp: Stamp { counter: 2, peer: 7 },
                op: SyncOp::Set { name: "W1".into(), key: "height".into(), value: SyncValue::Num(3.0) },
            },
        ];
        let ckpt = Checkpoint::sign(vv, ops, &key).unwrap();
        ckpt.verify().unwrap();
        let encoded = ckpt.encode();
        let decoded = Checkpoint::decode(&encoded).unwrap();
        assert_eq!(decoded, ckpt);
        decoded.verify().unwrap();

        let mut bad_hash = ckpt.clone();
        bad_hash.content_hash ^= 1;
        assert!(bad_hash.verify().is_err());

        let mut bad_sig = ckpt.clone();
        bad_sig.signature[0] ^= 0xff;
        assert!(bad_sig.verify().is_err());

        let mut bad_op = ckpt.clone();
        bad_op.ops[1].op = SyncOp::Set { name: "W1".into(), key: "height".into(), value: SyncValue::Num(4.0) };
        assert!(bad_op.verify().is_err());

        assert_eq!(hex_decode(&hex_encode(&[0x00, 0xab, 0xff])).unwrap(), vec![0x00, 0xab, 0xff]);
    }
}
