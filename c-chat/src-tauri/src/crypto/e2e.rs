// End-to-end encryption module
//
// Uses X25519 Diffie-Hellman key exchange to derive a shared secret,
// then AES-256-GCM for authenticated encryption of message payloads.
// Wire format: nonce (12 bytes) || ciphertext+tag

use aes_gcm::{
    aead::Aead,
    Aes256Gcm, KeyInit, Nonce,
};
use x25519_dalek::{PublicKey, StaticSecret};
use sha2::{Sha256, Digest};
use rand::RngCore;
use tracing::{debug, warn};

use super::CryptoError;

/// Represents an E2E encryption session with a specific peer.
///
/// Each session holds a symmetric key derived from an X25519 DH exchange.
/// The key is used for AES-256-GCM encrypt/decrypt operations.
pub struct E2eSession {
    shared_secret: [u8; 32],
}

impl E2eSession {
    /// Create a new session from our X25519 secret key and the peer's public key.
    ///
    /// Performs a Diffie-Hellman exchange and derives a 256-bit symmetric key
    /// using SHA-256 with a domain separator.
    pub fn new(our_secret: &StaticSecret, their_public: &PublicKey) -> Self {
        let shared = our_secret.diffie_hellman(their_public);

        // Derive a proper encryption key from the raw DH output
        let mut hasher = Sha256::new();
        hasher.update(b"cchat-e2e-key-v1");
        hasher.update(shared.as_bytes());
        let key: [u8; 32] = hasher.finalize().into();

        debug!(
            key_fingerprint = %hex::encode(&key[..4]),
            "E2E session established"
        );

        Self { shared_secret: key }
    }

    /// Encrypt a plaintext payload.
    ///
    /// Returns `nonce (12 bytes) || ciphertext + GCM auth tag`.
    /// A fresh random nonce is generated for every call.
    pub fn encrypt(&self, plaintext: &[u8]) -> super::Result<Vec<u8>> {
        let cipher = Aes256Gcm::new_from_slice(&self.shared_secret)
            .map_err(|e| CryptoError::Encryption(format!("Failed to init cipher: {e}")))?;

        let mut nonce_bytes = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);

        let ciphertext = cipher
            .encrypt(nonce, plaintext)
            .map_err(|e| CryptoError::Encryption(format!("Encryption failed: {e}")))?;

        // Prepend nonce to ciphertext: nonce || ciphertext
        let mut output = Vec::with_capacity(12 + ciphertext.len());
        output.extend_from_slice(&nonce_bytes);
        output.extend_from_slice(&ciphertext);

        Ok(output)
    }

    /// Decrypt a payload produced by [`encrypt`](Self::encrypt).
    ///
    /// Expects the format: `nonce (12 bytes) || ciphertext + GCM auth tag`.
    pub fn decrypt(&self, data: &[u8]) -> super::Result<Vec<u8>> {
        if data.len() < 12 {
            warn!(data_len = data.len(), "Decrypt input too short (< 12 bytes)");
            return Err(CryptoError::Encryption(
                "Data too short: expected at least 12 bytes for nonce".into(),
            ));
        }

        let cipher = Aes256Gcm::new_from_slice(&self.shared_secret)
            .map_err(|e| CryptoError::Encryption(format!("Failed to init cipher: {e}")))?;

        let nonce = Nonce::from_slice(&data[..12]);
        let ciphertext = &data[12..];

        cipher
            .decrypt(nonce, ciphertext)
            .map_err(|e| {
                warn!("AES-GCM decryption failed (authentication error)");
                CryptoError::Encryption(format!("Decryption failed: {e}"))
            })
    }
}

/// Generate a new random X25519 static secret (for DH key exchange).
pub fn generate_x25519_secret() -> StaticSecret {
    StaticSecret::random_from_rng(rand::thread_rng())
}

/// Derive the X25519 public key from a secret key.
pub fn x25519_public_key(secret: &StaticSecret) -> PublicKey {
    PublicKey::from(secret)
}

/// Encrypt with a raw 256-bit key (used for group messaging).
/// Output format: `nonce (12 bytes) || ciphertext + GCM auth tag`.
pub fn encrypt_with_key(key: &[u8; 32], plaintext: &[u8]) -> super::Result<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| CryptoError::Encryption(format!("Failed to init cipher: {e}")))?;

    let mut nonce_bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(nonce, plaintext)
        .map_err(|e| CryptoError::Encryption(format!("Encryption failed: {e}")))?;

    let mut output = Vec::with_capacity(12 + ciphertext.len());
    output.extend_from_slice(&nonce_bytes);
    output.extend_from_slice(&ciphertext);
    Ok(output)
}

/// Decrypt with a raw 256-bit key (used for group messaging).
pub fn decrypt_with_key(key: &[u8; 32], data: &[u8]) -> super::Result<Vec<u8>> {
    if data.len() < 12 {
        return Err(CryptoError::Encryption(
            "Data too short: expected at least 12 bytes for nonce".into(),
        ));
    }
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| CryptoError::Encryption(format!("Failed to init cipher: {e}")))?;
    let nonce = Nonce::from_slice(&data[..12]);
    cipher.decrypt(nonce, &data[12..]).map_err(|e| {
        debug!("Group message decryption failed");
        CryptoError::Encryption(format!("Decryption failed: {e}"))
    })
}
