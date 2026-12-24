use anyhow::{bail, Result};
use rand::RngCore;
use ring::hmac;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use tracing::info;

/// Device identity stored on disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceIdentity {
    pub device_id: String,
    pub device_name: String,
}

/// Paired device record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairedDevice {
    pub device_id: String,
    pub device_name: String,
    pub shared_secret: String, // hex-encoded
}

/// Auth store: manages device identity and paired devices.
#[derive(Debug, Serialize, Deserialize)]
pub struct AuthStore {
    pub identity: DeviceIdentity,
    pub paired_devices: HashMap<String, PairedDevice>,
    #[serde(skip)]
    path: PathBuf,
}

impl AuthStore {
    /// Load or create an auth store at the given path.
    pub fn load_or_create(path: PathBuf, device_name: &str) -> Result<Self> {
        if path.exists() {
            let data = std::fs::read_to_string(&path)?;
            let mut store: AuthStore = serde_json::from_str(&data)?;
            store.path = path;
            Ok(store)
        } else {
            let device_id = generate_device_id();
            let store = AuthStore {
                identity: DeviceIdentity {
                    device_id,
                    device_name: device_name.to_string(),
                },
                paired_devices: HashMap::new(),
                path,
            };
            store.save()?;
            info!("Created new device identity: {}", store.identity.device_id);
            Ok(store)
        }
    }

    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let data = serde_json::to_string_pretty(self)?;
        std::fs::write(&self.path, data)?;
        Ok(())
    }

    /// Add a paired device with a shared secret.
    pub fn pair_device(&mut self, device_id: &str, device_name: &str) -> Result<String> {
        let secret = generate_shared_secret();
        let paired = PairedDevice {
            device_id: device_id.to_string(),
            device_name: device_name.to_string(),
            shared_secret: hex::encode(&secret),
        };
        self.paired_devices.insert(device_id.to_string(), paired);
        self.save()?;
        Ok(hex::encode(&secret))
    }

    /// Verify an auth challenge response.
    pub fn verify_challenge(&self, device_id: &str, nonce: &[u8], proof: &[u8]) -> Result<bool> {
        let paired = match self.paired_devices.get(device_id) {
            Some(p) => p,
            None => bail!("device {} not paired", device_id),
        };
        let secret = hex::decode(&paired.shared_secret)?;
        let key = hmac::Key::new(hmac::HMAC_SHA256, &secret);
        Ok(hmac::verify(&key, nonce, proof).is_ok())
    }

    /// Create a challenge response for a given nonce.
    pub fn create_challenge_response(
        &self,
        remote_device_id: &str,
        nonce: &[u8],
    ) -> Result<Vec<u8>> {
        let paired = match self.paired_devices.get(remote_device_id) {
            Some(p) => p,
            None => bail!("device {} not paired", remote_device_id),
        };
        let secret = hex::decode(&paired.shared_secret)?;
        let key = hmac::Key::new(hmac::HMAC_SHA256, &secret);
        let tag = hmac::sign(&key, nonce);
        Ok(tag.as_ref().to_vec())
    }
}

fn generate_device_id() -> String {
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

fn generate_shared_secret() -> Vec<u8> {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.to_vec()
}

/// Generate a nonce for auth challenges.
pub fn generate_nonce() -> Vec<u8> {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.to_vec()
}
