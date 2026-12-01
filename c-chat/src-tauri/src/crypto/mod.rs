pub mod e2e;

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use std::path::Path;
use std::fs;
use thiserror::Error;
use sha2::{Sha256, Digest};
use tracing::{info, warn, debug, error};

#[derive(Error, Debug)]
pub enum CryptoError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Key error: {0}")]
    Key(String),
    #[error("Encryption error: {0}")]
    Encryption(String),
}

pub type Result<T> = std::result::Result<T, CryptoError>;

/// Manages the local identity keypair (ed25519)
pub struct Identity {
    signing_key: SigningKey,
}

impl Identity {
    /// Load existing identity from file, or generate new one
    pub fn load_or_generate(path: &Path) -> Result<Self> {
        if path.exists() {
            info!(path = %path.display(), "Loading existing identity key");
            match Self::load_from_file(path) {
                Ok(identity) => {
                    info!(
                        public_key = %hex::encode(identity.public_key_bytes()),
                        "Identity loaded successfully"
                    );
                    Ok(identity)
                }
                Err(e) => {
                    error!(path = %path.display(), error = %e, "Failed to load identity key");
                    Err(e)
                }
            }
        } else {
            info!(path = %path.display(), "No identity key found, generating new one");
            let identity = Self::generate_and_save(path)?;
            info!(
                public_key = %hex::encode(identity.public_key_bytes()),
                "New identity key generated and saved"
            );
            Ok(identity)
        }
    }

    /// Generate a new random keypair and save to file
    fn generate_and_save(path: &Path) -> Result<Self> {
        let mut csprng = rand::thread_rng();
        let signing_key = SigningKey::generate(&mut csprng);

        // Create parent directories if they don't exist
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        // Save raw 32 bytes of the secret key
        fs::write(path, signing_key.to_bytes())?;
        // Restrict file permissions to owner-only (0600) on Unix
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        debug!(path = %path.display(), "Saved new ed25519 identity key to disk");

        Ok(Self { signing_key })
    }

    /// Load keypair from file (32 bytes secret key)
    fn load_from_file(path: &Path) -> Result<Self> {
        let bytes = fs::read(path)?;
        if bytes.len() != 32 {
            warn!(
                path = %path.display(),
                actual_size = bytes.len(),
                "Identity key file has invalid size (expected 32 bytes)"
            );
            return Err(CryptoError::Key(format!(
                "Invalid key file size: expected 32 bytes, got {}",
                bytes.len()
            )));
        }
        let mut key_bytes = [0u8; 32];
        key_bytes.copy_from_slice(&bytes);
        let signing_key = SigningKey::from_bytes(&key_bytes);
        Ok(Self { signing_key })
    }

    /// Get the public verifying key
    pub fn public_key(&self) -> VerifyingKey {
        self.signing_key.verifying_key()
    }

    /// Get the signing key bytes
    pub fn signing_key_bytes(&self) -> &[u8; 32] {
        self.signing_key.as_bytes()
    }

    /// Get public key bytes
    pub fn public_key_bytes(&self) -> [u8; 32] {
        self.public_key().to_bytes()
    }

    /// Sign an arbitrary message with the identity key (ed25519).
    pub fn sign(&self, msg: &[u8]) -> [u8; 64] {
        self.signing_key.sign(msg).to_bytes()
    }

    /// Derive a 6-digit safety code from two public keys
    /// Used for out-of-band verification between peers
    pub fn derive_safety_code(key_a: &[u8; 32], key_b: &[u8; 32]) -> String {
        // Sort keys deterministically (so both sides get same code)
        let (first, second) = if key_a < key_b {
            (key_a, key_b)
        } else {
            (key_b, key_a)
        };

        let mut hasher = Sha256::new();
        hasher.update(b"cchat-safety-code-v1");
        hasher.update(first);
        hasher.update(second);
        let hash = hasher.finalize();

        // Take first 3 bytes, convert to 6-digit number
        let num = u32::from_be_bytes([0, hash[0], hash[1], hash[2]]) % 1_000_000;
        let code = format!("{:06}", num);
        debug!(safety_code = %code, "Derived safety code from key pair");
        code
    }
}

/// Verify an ed25519 signature over `msg` against a 32-byte public key.
pub fn verify_signature(pubkey: &[u8; 32], msg: &[u8], signature: &[u8]) -> bool {
    let Ok(vk) = VerifyingKey::from_bytes(pubkey) else {
        return false;
    };
    let Ok(sig) = Signature::from_slice(signature) else {
        return false;
    };
    vk.verify(msg, &sig).is_ok()
}
