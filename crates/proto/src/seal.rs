use serde::{Deserialize, Serialize};

/// Base64 of a sealed box: only the recipient's secret key opens it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(transparent)]
pub struct Sealed(pub String);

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
