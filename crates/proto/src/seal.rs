use base64::{Engine, engine::general_purpose::STANDARD as B64};
use crypto_box::{PublicKey, SecretKey};
use rand_core::OsRng;
use serde::{Deserialize, Serialize};

/// Base64 of a sealed box: only the recipient's secret key opens it.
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

impl KeyPair {
    pub fn generate() -> KeyPair { KeyPair { secret: SecretKey::generate(&mut OsRng) } }
    pub fn public_b64(&self) -> String { B64.encode(self.secret.public_key().as_bytes()) }
    pub fn secret_b64(&self) -> String { B64.encode(self.secret.to_bytes()) }
    pub fn from_secret_b64(s: &str) -> Result<KeyPair, SealError> {
        let bytes: [u8; 32] = B64.decode(s).ok().and_then(|b| b.try_into().ok()).ok_or(SealError::BadKey)?;
        Ok(KeyPair { secret: SecretKey::from(bytes) })
    }
}

pub fn seal(recipient_pub_b64: &str, plain: &[u8]) -> Result<Sealed, SealError> {
    let bytes: [u8; 32] = B64.decode(recipient_pub_b64).ok().and_then(|b| b.try_into().ok()).ok_or(SealError::BadKey)?;
    let sealed = PublicKey::from(bytes).seal(&mut OsRng, plain).map_err(|_| SealError::BadData)?;
    Ok(Sealed(B64.encode(sealed)))
}

pub fn open(keys: &KeyPair, sealed: &Sealed) -> Result<Vec<u8>, SealError> {
    let bytes = B64.decode(&sealed.0).map_err(|_| SealError::BadData)?;
    keys.secret.unseal(&bytes).map_err(|_| SealError::BadData)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_text_opens_only_with_the_right_key() {
        let bob = KeyPair::generate();
        let s = seal(&bob.public_b64(), b"Vamos colaborar").unwrap();
        assert_eq!(open(&bob, &s).unwrap(), b"Vamos colaborar");
        assert!(matches!(open(&KeyPair::generate(), &s), Err(SealError::BadData)));
    }

    #[test]
    fn secret_survives_a_round_trip() {
        let k = KeyPair::generate();
        assert_eq!(KeyPair::from_secret_b64(&k.secret_b64()).unwrap().public_b64(), k.public_b64());
    }

    #[test]
    fn bad_public_key_is_rejected() {
        assert!(matches!(seal("not-base64!", b"x"), Err(SealError::BadKey)));
    }
}
