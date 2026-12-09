//! Implementation of the GNOME Keyring / GCR `sx-aes-1` SecretExchange protocol.
//!
//! Matches `gcr-secret-exchange.c` and `oo7` 0.7.x (`server/src/gnome/secret_exchange.rs`):
//! - RFC 3526 Group 5 (1536-bit MODP) Diffie-Hellman key agreement (g = 2)
//! - 192-byte big-endian zero-padded shared secret -> HKDF-SHA256 (empty salt/info) -> 16-byte AES-128 key
//! - AES-128-CBC with PKCS#7 padding and random 16-byte IV
//! - Base64 key-value wire format prefixed with `[sx-aes-1]\n`

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use hkdf::Hkdf;
use num_bigint::BigUint;
use sha2::Sha256;
use std::collections::HashMap;
use std::fmt;
use std::sync::LazyLock;
use zeroize::{Zeroize, Zeroizing};

type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;
type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

pub const PROTOCOL_HEADER: &str = "[sx-aes-1]";
const KEY_PUBLIC: &str = "public";
const KEY_SECRET: &str = "secret";
const KEY_IV: &str = "iv";

/// RFC 3526 Group 5 (1536-bit MODP) prime (192 bytes, big-endian).
const DH_PRIME_BYTES: [u8; 192] = [
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xC9, 0x0F, 0xDA, 0xA2, 0x21, 0x68, 0xC2, 0x34,
    0xC4, 0xC6, 0x62, 0x8B, 0x80, 0xDC, 0x1C, 0xD1, 0x29, 0x02, 0x4E, 0x08, 0x8A, 0x67, 0xCC, 0x74,
    0x02, 0x0B, 0xBE, 0xA6, 0x3B, 0x13, 0x9B, 0x22, 0x51, 0x4A, 0x08, 0x79, 0x8E, 0x34, 0x04, 0xDD,
    0xEF, 0x95, 0x19, 0xB3, 0xCD, 0x3A, 0x43, 0x1B, 0x30, 0x2B, 0x0A, 0x6D, 0xF2, 0x5F, 0x14, 0x37,
    0x4F, 0xE1, 0x35, 0x6D, 0x6D, 0x51, 0xC2, 0x45, 0xE4, 0x85, 0xB5, 0x76, 0x62, 0x5E, 0x7E, 0xC6,
    0xF4, 0x4C, 0x42, 0xE9, 0xA6, 0x37, 0xED, 0x6B, 0x0B, 0xFF, 0x5C, 0xB6, 0xF4, 0x06, 0xB7, 0xED,
    0xEE, 0x38, 0x6B, 0xFB, 0x5A, 0x89, 0x9F, 0xA5, 0xAE, 0x9F, 0x24, 0x11, 0x7C, 0x4B, 0x1F, 0xE6,
    0x49, 0x28, 0x66, 0x51, 0xEC, 0xE4, 0x5B, 0x3D, 0xC2, 0x00, 0x7C, 0xB8, 0xA1, 0x63, 0xBF, 0x05,
    0x98, 0xDA, 0x48, 0x36, 0x1C, 0x55, 0xD3, 0x9A, 0x69, 0x16, 0x3F, 0xA8, 0xFD, 0x24, 0xCF, 0x5F,
    0x83, 0x65, 0x5D, 0x23, 0xDC, 0xA3, 0xAD, 0x96, 0x1C, 0x62, 0xF3, 0x56, 0x20, 0x85, 0x52, 0xBB,
    0x9E, 0xD5, 0x29, 0x07, 0x70, 0x96, 0x96, 0x6D, 0x67, 0x0C, 0x35, 0x4E, 0x4A, 0xBC, 0x98, 0x04,
    0xF1, 0x74, 0x6C, 0x08, 0xCA, 0x23, 0x73, 0x27, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
];

const DH_PRIVATE_KEY_LEN: usize = 128;
const DH_SHARED_SECRET_LEN: usize = 192;
const AES_KEY_LEN: usize = 16;
const AES_IV_LEN: usize = 16;

static DH_PRIME: LazyLock<BigUint> = LazyLock::new(|| BigUint::from_bytes_be(&DH_PRIME_BYTES));
static DH_GENERATOR: LazyLock<BigUint> = LazyLock::new(|| BigUint::from(2u8));

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretExchangeError {
    RandomFailure(String),
    InvalidFormat(String),
    MissingField(&'static str),
    InvalidBase64(&'static str),
    InvalidKeyLength,
    InvalidIvLength,
    InvalidCiphertext,
}

impl fmt::Display for SecretExchangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RandomFailure(msg) => write!(f, "CSPRNG failure: {msg}"),
            Self::InvalidFormat(msg) => write!(f, "invalid sx-aes-1 payload: {msg}"),
            Self::MissingField(field) => write!(f, "missing sx-aes-1 field '{field}'"),
            Self::InvalidBase64(field) => write!(f, "invalid base64 in sx-aes-1 field '{field}'"),
            Self::InvalidKeyLength => write!(f, "invalid AES-128 key length (expected 16 bytes)"),
            Self::InvalidIvLength => write!(f, "invalid AES-128 IV length (expected 16 bytes)"),
            Self::InvalidCiphertext => {
                write!(f, "AES-128-CBC decryption or PKCS#7 unpadding failed")
            }
        }
    }
}

impl std::error::Error for SecretExchangeError {}

/// Ephemeral DH-1536 keypair used for one `sx-aes-1` exchange.
pub struct DhKeyPair {
    private_key: Zeroizing<Vec<u8>>,
    public_key: Vec<u8>,
}

impl DhKeyPair {
    pub fn generate() -> Result<Self, SecretExchangeError> {
        let mut priv_bytes = Zeroizing::new(vec![0u8; DH_PRIVATE_KEY_LEN]);
        getrandom::fill(&mut priv_bytes)
            .map_err(|e| SecretExchangeError::RandomFailure(e.to_string()))?;
        Ok(Self::from_private_key(priv_bytes))
    }

    pub fn from_private_key(private_key: Zeroizing<Vec<u8>>) -> Self {
        let priv_uint = BigUint::from_bytes_be(&private_key);
        let pub_uint = DH_GENERATOR.modpow(&priv_uint, &DH_PRIME);
        let public_key = pub_uint.to_bytes_be();
        Self {
            private_key,
            public_key,
        }
    }

    pub fn public_key(&self) -> &[u8] {
        &self.public_key
    }

    /// Encode initial peer exchange string (`[sx-aes-1]\npublic=...`).
    pub fn begin_payload(&self) -> String {
        format!(
            "{PROTOCOL_HEADER}\n{KEY_PUBLIC}={}",
            BASE64_STANDARD.encode(&self.public_key)
        )
    }

    /// Derive the 16-byte AES-128 transport key from the peer's public key bytes.
    pub fn derive_aes_key(
        &self,
        peer_public_key: &[u8],
    ) -> Result<Zeroizing<[u8; AES_KEY_LEN]>, SecretExchangeError> {
        if peer_public_key.is_empty() {
            return Err(SecretExchangeError::InvalidFormat(
                "peer public key is empty".into(),
            ));
        }

        let peer_pub = BigUint::from_bytes_be(peer_public_key);
        let one = BigUint::from(1u8);
        let p_minus_1 = &*DH_PRIME - &one;
        if peer_pub <= one || peer_pub >= p_minus_1 {
            return Err(SecretExchangeError::InvalidFormat(
                "peer public key out of range (must satisfy 1 < peer_pub < p - 1)".into(),
            ));
        }
        let priv_uint = BigUint::from_bytes_be(&self.private_key);
        let shared = peer_pub.modpow(&priv_uint, &DH_PRIME);

        let mut shared_bytes = Zeroizing::new(shared.to_bytes_be());
        if shared_bytes.len() > DH_SHARED_SECRET_LEN {
            return Err(SecretExchangeError::InvalidFormat(
                "DH shared secret exceeds 192 bytes".into(),
            ));
        }

        let mut ikm = Zeroizing::new(vec![0u8; DH_SHARED_SECRET_LEN]);
        let offset = DH_SHARED_SECRET_LEN - shared_bytes.len();
        ikm[offset..].copy_from_slice(&shared_bytes);
        shared_bytes.zeroize();

        let (_, hk) = Hkdf::<Sha256>::extract(None, &ikm);
        let mut okm = Zeroizing::new([0u8; AES_KEY_LEN]);
        hk.expand(&[], okm.as_mut())
            .expect("16-byte HKDF-SHA256 expand cannot fail");

        Ok(okm)
    }

    /// Perform the responder side of `sx-aes-1`: parse the initiator's payload,
    /// derive the AES-128 key, encrypt `plaintext` (may be empty for unencrypted
    /// keyrings), and format the final `[sx-aes-1]` response payload.
    pub fn respond_with_secret(
        &self,
        peer_exchange: &str,
        plaintext: &[u8],
    ) -> Result<String, SecretExchangeError> {
        let fields = decode_exchange(peer_exchange)?;
        let peer_pub = fields
            .get(KEY_PUBLIC)
            .ok_or(SecretExchangeError::MissingField(KEY_PUBLIC))?;
        let aes_key = self.derive_aes_key(peer_pub)?;

        let mut iv = [0u8; AES_IV_LEN];
        getrandom::fill(&mut iv).map_err(|e| SecretExchangeError::RandomFailure(e.to_string()))?;

        let ciphertext = encrypt_aes_128_cbc(plaintext, &aes_key, &iv);
        Ok(format!(
            "{PROTOCOL_HEADER}\n{KEY_PUBLIC}={}\n{KEY_SECRET}={}\n{KEY_IV}={}",
            BASE64_STANDARD.encode(&self.public_key),
            BASE64_STANDARD.encode(&ciphertext),
            BASE64_STANDARD.encode(iv),
        ))
    }
}

/// Encrypt `plaintext` with AES-128-CBC + PKCS#7 padding.
/// An empty slice produces a valid 16-byte PKCS#7 block so `oo7-daemon`
/// decrypts it back to `b""` (unencrypted keyring).
pub fn encrypt_aes_128_cbc(
    plaintext: &[u8],
    key: &[u8; AES_KEY_LEN],
    iv: &[u8; AES_IV_LEN],
) -> Vec<u8> {
    Aes128CbcEnc::new(key.into(), iv.into()).encrypt_padded_vec_mut::<Pkcs7>(plaintext)
}

/// Decrypt an AES-128-CBC + PKCS#7 payload into a zeroizing buffer.
pub fn decrypt_aes_128_cbc(
    ciphertext: &[u8],
    key: &[u8],
    iv: &[u8],
) -> Result<Zeroizing<Vec<u8>>, SecretExchangeError> {
    if key.len() != AES_KEY_LEN {
        return Err(SecretExchangeError::InvalidKeyLength);
    }
    if iv.len() != AES_IV_LEN {
        return Err(SecretExchangeError::InvalidIvLength);
    }
    if ciphertext.is_empty() || !ciphertext.len().is_multiple_of(16) {
        return Err(SecretExchangeError::InvalidCiphertext);
    }

    let decrypted = Aes128CbcDec::new_from_slices(key, iv)
        .map_err(|_| SecretExchangeError::InvalidKeyLength)?
        .decrypt_padded_vec_mut::<Pkcs7>(ciphertext)
        .map_err(|_| SecretExchangeError::InvalidCiphertext)?;

    Ok(Zeroizing::new(decrypted))
}

/// Parse an `[sx-aes-1]` key-value payload into raw decoded byte fields.
pub fn decode_exchange(payload: &str) -> Result<HashMap<String, Vec<u8>>, SecretExchangeError> {
    let trimmed = payload.trim_start();
    let rest = trimmed
        .strip_prefix(PROTOCOL_HEADER)
        .ok_or_else(|| SecretExchangeError::InvalidFormat("missing [sx-aes-1] header".into()))?;

    let mut map = HashMap::new();
    for raw_line in rest.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(SecretExchangeError::InvalidFormat(format!(
                "malformed line '{line}'"
            )));
        };
        let key_clean = key.trim();
        let decoded = BASE64_STANDARD
            .decode(value.trim())
            .map_err(|_| SecretExchangeError::InvalidBase64(static_field_name(key_clean)))?;
        if decoded.is_empty() {
            return Err(SecretExchangeError::InvalidFormat(format!(
                "empty decoded field '{key_clean}'"
            )));
        }
        map.insert(key_clean.to_string(), decoded);
    }

    Ok(map)
}

/// Decrypt the `secret` field from a completed `[sx-aes-1]` exchange using a pre-derived AES key.
pub fn retrieve_secret(
    payload: &str,
    aes_key: &[u8],
) -> Result<Zeroizing<Vec<u8>>, SecretExchangeError> {
    let fields = decode_exchange(payload)?;
    let secret = fields
        .get(KEY_SECRET)
        .ok_or(SecretExchangeError::MissingField(KEY_SECRET))?;
    let iv = fields
        .get(KEY_IV)
        .ok_or(SecretExchangeError::MissingField(KEY_IV))?;
    decrypt_aes_128_cbc(secret, aes_key, iv)
}

/// Convenience helper for headless `--check`: runs a full ephemeral DH + HKDF + AES-128-CBC
/// round-trip across both non-empty and empty passwords.
pub fn run_self_test() -> Result<(), SecretExchangeError> {
    let initiator = DhKeyPair::generate()?;
    let responder = DhKeyPair::generate()?;
    let init_payload = initiator.begin_payload();

    for sample in [b"".as_slice(), b"kanso-test-secret".as_slice()] {
        let response = responder.respond_with_secret(&init_payload, sample)?;
        let fields = decode_exchange(&response)?;
        let resp_pub = fields
            .get(KEY_PUBLIC)
            .ok_or(SecretExchangeError::MissingField(KEY_PUBLIC))?;
        let init_aes = initiator.derive_aes_key(resp_pub)?;
        let decrypted = retrieve_secret(&response, &init_aes[..])?;
        if decrypted.as_slice() != sample {
            return Err(SecretExchangeError::InvalidCiphertext);
        }
    }

    Ok(())
}

fn static_field_name(key: &str) -> &'static str {
    match key {
        KEY_PUBLIC => KEY_PUBLIC,
        KEY_SECRET => KEY_SECRET,
        KEY_IV => KEY_IV,
        _ => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exact reference vector from upstream oo7 0.7.3 (`server/src/gnome/secret_exchange.rs`).
    #[test]
    fn decrypts_oo7_reference_vector() {
        let exchange = "[sx-aes-1]\n\
public=/V6FpknNXlOGJwPqXtN0RaED2bS5JyYbftv7WbD0gWiVTMoNgxkAuOX2g+zUO/4TdfBJ6viPRcNdYV+KcxskGvhYouFXs+IgKqNO0MF0CNnWra1I6G56SM4Bgstkx9M5J+1f83l/BTAxlLsAppeLkqEEVSQoy9jXhPOrl5XlIzF2DvriYh+FInB7SFz4VzE3KVq40p7tA9+iAVQg1o9qkQHLazFb1DfbWRgvhDVhwNkk1fIlepIeM426gdmHIAxP\n\
secret=DBeLBvEgGuGygDm+XnkxyQ==\n\
iv=8e3N+gx553PgQlfTKRK3JA==";

        let aes_key = [
            204u8, 53, 139, 40, 55, 167, 183, 240, 191, 252, 186, 174, 28, 36, 229, 26,
        ];

        let decrypted = retrieve_secret(exchange, &aes_key).expect("must decrypt oo7 test vector");
        assert_eq!(decrypted.as_slice(), b"password");
    }

    #[test]
    fn roundtrip_empty_short_block_and_unicode_passwords() {
        let initiator = DhKeyPair::generate().unwrap();
        let responder = DhKeyPair::generate().unwrap();
        let init_payload = initiator.begin_payload();

        let cases = [
            "",
            "a",
            "password",
            "exactly-16-bytes",
            "p@ssw0rd-with-ünicode-🔐-and-extra-length-beyond-32-bytes!",
        ];

        for pw in cases {
            let final_payload = responder
                .respond_with_secret(&init_payload, pw.as_bytes())
                .unwrap();
            let fields = decode_exchange(&final_payload).unwrap();
            assert_eq!(fields[KEY_SECRET].len() % 16, 0);
            assert!(!fields[KEY_SECRET].is_empty());

            let init_key = initiator.derive_aes_key(&fields[KEY_PUBLIC]).unwrap();
            let decrypted = retrieve_secret(&final_payload, &init_key[..]).unwrap();
            assert_eq!(decrypted.as_slice(), pw.as_bytes(), "mismatch for '{pw}'");
        }
    }

    #[test]
    fn rejects_malformed_exchange_strings() {
        assert!(decode_exchange("not-sx-aes-1\npublic=AAAA").is_err());
        assert!(decode_exchange("[sx-aes-1]\npublic=!!!invalid!!!").is_err());
        let responder = DhKeyPair::generate().unwrap();
        assert!(responder
            .respond_with_secret("[sx-aes-1]\n", b"pw")
            .is_err());
    }

    #[test]
    fn self_test_passes() {
        run_self_test().expect("self-test should pass");
    }

    #[test]
    fn rejects_invalid_or_trivial_peer_dh_public_keys() {
        let kp = DhKeyPair::generate().unwrap();
        let one = BigUint::from(1u8);
        let p_minus_1 = &*DH_PRIME - &one;
        let p_plus_1 = &*DH_PRIME + &one;

        for bad in [
            vec![],
            vec![0u8],
            vec![1u8],
            p_minus_1.to_bytes_be(),
            DH_PRIME.to_bytes_be(),
            p_plus_1.to_bytes_be(),
        ] {
            assert!(
                matches!(
                    kp.derive_aes_key(&bad),
                    Err(SecretExchangeError::InvalidFormat(_))
                ),
                "expected InvalidFormat for peer_pub len={}",
                bad.len()
            );
        }
    }
}
