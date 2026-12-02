use base64::{Engine, engine::general_purpose::STANDARD as B64};
use crypto_box::aead::{Aead, AeadCore};
use crypto_box::{PublicKey, SalsaBox, SecretKey};
use rand_core::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(transparent)]
pub struct Sealed(pub String);

#[derive(Debug, PartialEq, Eq)]
pub enum SealError { BadKey, BadData }

impl std::fmt::Display for SealError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self { SealError::BadKey => "bad key", SealError::BadData => "bad data" })
    }
}
impl std::error::Error for SealError {}

/// One device's X25519 key pair.
pub struct KeyPair { secret: SecretKey }

#[derive(Debug, PartialEq)]
pub struct Opened { pub from: String, pub at_ms: u64, pub data: Vec<u8> }

impl KeyPair {
    pub fn generate() -> KeyPair { KeyPair { secret: SecretKey::generate(&mut OsRng) } }
    pub fn public_b64(&self) -> String { B64.encode(self.secret.public_key().as_bytes()) }
    pub fn secret_b64(&self) -> String { B64.encode(self.secret.to_bytes()) }
    pub fn from_secret_b64(s: &str) -> Result<KeyPair, SealError> {
        let bytes: [u8; 32] = B64.decode(s).ok().and_then(|b| b.try_into().ok()).ok_or(SealError::BadKey)?;
        Ok(KeyPair { secret: SecretKey::from(bytes) })
    }
}

fn public(b64: &str) -> Result<PublicKey, SealError> {
    let bytes: [u8; 32] = B64.decode(b64).ok().and_then(|b| b.try_into().ok()).ok_or(SealError::BadKey)?;
    Ok(PublicKey::from(bytes))
}

/// Encrypts `plain` from `from` to the holder of `to_pub_b64`, bound to `ctx` (what the box is for, e.g.
/// `peer:<conn>`) and to the sender's clock `at_ms`. The result, in base64, is the sender's public key, a nonce
/// and the ciphertext. `BadKey` when `to_pub_b64` is not a 32-byte base64 key; `BadData` when `ctx` is longer than
/// 65535 bytes.
pub fn seal(from: &KeyPair, to_pub_b64: &str, ctx: &str, at_ms: u64, plain: &[u8]) -> Result<Sealed, SealError> {
    let ctx_len = u16::try_from(ctx.len()).map_err(|_| SealError::BadData)?;
    let sbox = SalsaBox::new(&public(to_pub_b64)?, &from.secret);
    let nonce = SalsaBox::generate_nonce(&mut OsRng);
    let mut inner = Vec::with_capacity(2 + ctx.len() + 8 + plain.len());
    inner.extend_from_slice(&ctx_len.to_be_bytes());
    inner.extend_from_slice(ctx.as_bytes());
    inner.extend_from_slice(&at_ms.to_be_bytes());
    inner.extend_from_slice(plain);
    let cipher = sbox.encrypt(&nonce, inner.as_slice()).map_err(|_| SealError::BadData)?;
    let mut wire = Vec::with_capacity(32 + 24 + cipher.len());
    wire.extend_from_slice(from.secret.public_key().as_bytes());
    wire.extend_from_slice(&nonce);
    wire.extend_from_slice(&cipher);
    Ok(Sealed(B64.encode(wire)))
}

/// Opens a box sealed to `keys`: `from` is the sender's public key (base64), proven by the box itself, `at_ms` the
/// time the sender stamped, `data` the plaintext. `BadData` when the box was not sealed to `keys`, was altered,
/// names a key other than the one that made it, or was bound to a context other than `ctx`.
pub fn open(keys: &KeyPair, sealed: &Sealed, ctx: &str) -> Result<Opened, SealError> {
    let wire = B64.decode(&sealed.0).map_err(|_| SealError::BadData)?;
    if wire.len() < 32 + 24 { return Err(SealError::BadData) }
    let (from, rest) = wire.split_at(32);
    let (nonce, cipher) = rest.split_at(24);
    let from: [u8; 32] = from.try_into().map_err(|_| SealError::BadData)?;
    let sbox = SalsaBox::new(&PublicKey::from(from), &keys.secret);
    let inner = sbox.decrypt(nonce.into(), cipher).map_err(|_| SealError::BadData)?;
    let ctx_len = u16::from_be_bytes(inner.get(..2).ok_or(SealError::BadData)?.try_into().map_err(|_| SealError::BadData)?) as usize;
    if inner.get(2..2 + ctx_len) != Some(ctx.as_bytes()) { return Err(SealError::BadData) }
    let at = inner.get(2 + ctx_len..10 + ctx_len).ok_or(SealError::BadData)?;
    let at_ms = u64::from_be_bytes(at.try_into().map_err(|_| SealError::BadData)?);
    Ok(Opened { from: B64.encode(from), at_ms, data: inner[10 + ctx_len..].to_vec() })
}

/// Six digits both ends of a link compute from the two public keys, in either order: equal codes on both screens
/// mean nobody in between swapped a key.
pub fn verification_code(a_pub_b64: &str, b_pub_b64: &str) -> String {
    let (lo, hi) = if a_pub_b64 <= b_pub_b64 { (a_pub_b64, b_pub_b64) } else { (b_pub_b64, a_pub_b64) };
    let h = Sha256::new().chain_update(lo).chain_update("|").chain_update(hi).finalize();
    format!("{:06}", u32::from_be_bytes([h[0], h[1], h[2], h[3]]) % 1_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_opens_only_for_its_recipient_and_names_its_sender() {
        let (ana, bob) = (KeyPair::generate(), KeyPair::generate());
        let s = seal(&ana, &bob.public_b64(), "peer:k1", 42, b"Vamos colaborar").unwrap();
        assert_eq!(open(&bob, &s, "peer:k1").unwrap(), Opened { from: ana.public_b64(), at_ms: 42, data: b"Vamos colaborar".to_vec() });
        assert_eq!(open(&KeyPair::generate(), &s, "peer:k1"), Err(SealError::BadData));
    }

    #[test]
    fn a_box_moved_to_another_context_does_not_open() {
        let (ana, bob) = (KeyPair::generate(), KeyPair::generate());
        let s = seal(&ana, &bob.public_b64(), "peer:k1", 1, b"oi").unwrap();
        assert_eq!(open(&bob, &s, "peer:k2"), Err(SealError::BadData));
    }

    #[test]
    fn a_box_claiming_another_sender_does_not_open() {
        let (ana, bob, eve) = (KeyPair::generate(), KeyPair::generate(), KeyPair::generate());
        let s = seal(&eve, &bob.public_b64(), "peer:k1", 1, b"oi").unwrap();
        let mut wire = B64.decode(&s.0).unwrap();
        wire[..32].copy_from_slice(&B64.decode(ana.public_b64()).unwrap());
        assert_eq!(open(&bob, &Sealed(B64.encode(wire)), "peer:k1"), Err(SealError::BadData));
    }

    #[test]
    fn both_ends_get_the_same_verification_code() {
        let (a, b) = (KeyPair::generate().public_b64(), KeyPair::generate().public_b64());
        let code = verification_code(&a, &b);
        assert_eq!(code, verification_code(&b, &a));
        assert_eq!(code.len(), 6);
        assert_ne!(code, verification_code(&a, &KeyPair::generate().public_b64()));
    }

    #[test]
    fn secret_survives_a_round_trip() {
        let k = KeyPair::generate();
        assert_eq!(KeyPair::from_secret_b64(&k.secret_b64()).unwrap().public_b64(), k.public_b64());
    }

    #[test]
    fn bad_public_key_is_rejected() {
        assert!(matches!(seal(&KeyPair::generate(), "not-base64!", "c", 0, b"x"), Err(SealError::BadKey)));
    }
}
