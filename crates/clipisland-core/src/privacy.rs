use crate::config::PrivacyConfig;
use crate::model::{CaptureContext, ClipboardItem, CoreError, Result};
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use rand::RngCore;
use std::path::Path;

const ENC_MAGIC: &[u8; 4] = b"CIE1"; // ClipIsland Encrypted v1
const NONCE_LEN: usize = 12;

/// Platform-specific key protection abstraction.
/// On Windows, implemented with `CryptProtectData` / `CryptUnprotectData` (DPAPI).
pub trait KeyProtector: Send + Sync {
    fn protect(&self, raw_key: &[u8]) -> Result<Vec<u8>>;
    fn unprotect(&self, protected: &[u8]) -> Result<Vec<u8>>;
}

/// Pass-through key protector used only in non-Windows unit tests.
pub struct PlainKeyProtector;

impl KeyProtector for PlainKeyProtector {
    fn protect(&self, raw_key: &[u8]) -> Result<Vec<u8>> {
        Ok(raw_key.to_vec())
    }

    fn unprotect(&self, protected: &[u8]) -> Result<Vec<u8>> {
        Ok(protected.to_vec())
    }
}

/// Privacy & encryption service matching PRD Section 10 `IPrivacy` & FR-012.
pub struct PrivacyService {
    config: PrivacyConfig,
    cipher: Option<Aes256Gcm>,
}

impl PrivacyService {
    pub fn new(config: PrivacyConfig) -> Self {
        Self {
            config,
            cipher: None,
        }
    }

    pub fn update_config(&mut self, config: PrivacyConfig) {
        self.config = config;
    }

    pub fn config(&self) -> &PrivacyConfig {
        &self.config
    }

    pub fn is_encryption_active(&self) -> bool {
        self.config.encrypt_db && self.cipher.is_some()
    }

    /// Loads or creates a 256-bit local master key wrapped with `KeyProtector` (DPAPI on Windows).
    pub fn init_encryption(
        &mut self,
        key_file: &Path,
        protector: &dyn KeyProtector,
    ) -> Result<()> {
        if !self.config.encrypt_db {
            self.cipher = None;
            return Ok(());
        }

        let key_bytes = if key_file.exists() {
            let wrapped = std::fs::read(key_file)?;
            protector.unprotect(&wrapped)?
        } else {
            if let Some(parent) = key_file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut key = vec![0u8; 32];
            rand::thread_rng().fill_bytes(&mut key);
            let wrapped = protector.protect(&key)?;
            std::fs::write(key_file, wrapped)?;
            key
        };

        if key_bytes.len() != 32 {
            return Err(CoreError::Crypto("invalid master key length".into()));
        }

        let cipher = Aes256Gcm::new_from_slice(&key_bytes)
            .map_err(|e| CoreError::Crypto(e.to_string()))?;
        self.cipher = Some(cipher);
        Ok(())
    }

    /// Returns `false` if the capture comes from an excluded password manager, banking window,
    /// secure desktop (UAC), or user-configured exclusion rule.
    pub fn should_record(&self, ctx: &CaptureContext) -> bool {
        if ctx.is_secure_desktop {
            return false;
        }

        if let Some(app) = &ctx.source_app {
            let lower = app.to_ascii_lowercase();
            if self
                .config
                .excluded_processes
                .iter()
                .any(|p| p.to_ascii_lowercase() == lower)
            {
                return false;
            }
        }

        if let Some(path) = &ctx.process_path {
            let lower = path.to_ascii_lowercase();
            if self
                .config
                .excluded_path_prefixes
                .iter()
                .any(|pref| !pref.is_empty() && lower.starts_with(&pref.to_ascii_lowercase()))
            {
                return false;
            }
            if let Some(file_name) = Path::new(path).file_name().and_then(|s| s.to_str()) {
                let lower_name = file_name.to_ascii_lowercase();
                if self
                    .config
                    .excluded_processes
                    .iter()
                    .any(|p| p.to_ascii_lowercase() == lower_name)
                {
                    return false;
                }
            }
        }

        if let Some(title) = &ctx.window_title {
            let lower = title.to_lowercase();
            if self
                .config
                .excluded_title_keywords
                .iter()
                .any(|kw| !kw.is_empty() && lower.contains(&kw.to_lowercase()))
            {
                return false;
            }
        }

        true
    }

    /// Lightweight heuristic to flag likely credentials/tokens as `sensitive` so they are
    /// masked by default in the list UI (FR-008 & FR-012).
    pub fn detect_sensitive_text(&self, text: &str) -> bool {
        let trimmed = text.trim();
        if trimmed.len() < 12 || trimmed.len() > 2048 {
            return false;
        }
        let lower = trimmed.to_ascii_lowercase();
        let secret_prefixes = [
            "ghp_",
            "github_pat_",
            "sk-",
            "sk_live_",
            "cf_live_",
            "akia",
            "-----begin private key",
            "-----begin rsa private key",
            "-----begin openssh private key",
        ];
        if secret_prefixes.iter().any(|p| lower.contains(p)) {
            return true;
        }
        let kv_keywords = ["api_key=", "api_token=", "secret_key=", "password=", "bearer "];
        kv_keywords.iter().any(|k| lower.contains(k))
    }

    /// Applies UI masking to sensitive items when `mask_by_default` is enabled.
    pub fn mask_item(&self, mut item: ClipboardItem) -> ClipboardItem {
        if item.sensitive && self.config.mask_by_default {
            item.preview = "敏感内容（已脱敏）".to_string();
            item.window_title = None;
        }
        item
    }

    pub fn encrypt_bytes(&self, plaintext: &[u8]) -> Result<Vec<u8>> {
        let Some(cipher) = &self.cipher else {
            return Ok(plaintext.to_vec());
        };
        let mut nonce_bytes = [0u8; NONCE_LEN];
        rand::thread_rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = cipher
            .encrypt(nonce, plaintext)
            .map_err(|e| CoreError::Crypto(e.to_string()))?;

        let mut out = Vec::with_capacity(ENC_MAGIC.len() + NONCE_LEN + ciphertext.len());
        out.extend_from_slice(ENC_MAGIC);
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    pub fn decrypt_bytes(&self, data: &[u8]) -> Result<Vec<u8>> {
        if data.len() < ENC_MAGIC.len() + NONCE_LEN || &data[..ENC_MAGIC.len()] != ENC_MAGIC {
            return Ok(data.to_vec());
        }
        let cipher = self
            .cipher
            .as_ref()
            .ok_or_else(|| CoreError::Crypto("encryption key not initialized".into()))?;
        let nonce = Nonce::from_slice(&data[ENC_MAGIC.len()..ENC_MAGIC.len() + NONCE_LEN]);
        let ciphertext = &data[ENC_MAGIC.len() + NONCE_LEN..];
        cipher
            .decrypt(nonce, ciphertext)
            .map_err(|e| CoreError::Crypto(e.to_string()))
    }
}

/// Optional zero-fill overwrite before unlink for sensitive temp/blob deletion.
pub fn remove_file_maybe_secure(path: &Path, secure: bool) {
    if !path.exists() {
        return;
    }
    if secure {
        if let Ok(meta) = std::fs::metadata(path) {
            let len = meta.len().min(8 * 1024 * 1024) as usize;
            if len > 0 {
                let _ = std::fs::write(path, vec![0u8; len]);
            }
        }
    }
    let _ = std::fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn excludes_password_managers_and_banking_windows() {
        let svc = PrivacyService::new(PrivacyConfig::default());

        assert!(!svc.should_record(&CaptureContext {
            source_app: Some("1Password.exe".into()),
            ..Default::default()
        }));
        assert!(!svc.should_record(&CaptureContext {
            source_app: Some("msedge.exe".into()),
            window_title: Some("招商银行网上银行 - Edge".into()),
            ..Default::default()
        }));
        assert!(!svc.should_record(&CaptureContext {
            is_secure_desktop: true,
            ..Default::default()
        }));
        assert!(svc.should_record(&CaptureContext {
            source_app: Some("Code.exe".into()),
            window_title: Some("main.rs - ClipIsland".into()),
            ..Default::default()
        }));
    }

    #[test]
    fn encrypts_and_decrypts_roundtrip() {
        let dir = tempdir().unwrap();
        let mut cfg = PrivacyConfig::default();
        cfg.encrypt_db = true;
        let mut svc = PrivacyService::new(cfg);
        svc.init_encryption(&dir.path().join("master.key"), &PlainKeyProtector)
            .unwrap();

        let enc = svc.encrypt_bytes(b"super secret clipboard payload").unwrap();
        assert_ne!(&enc, b"super secret clipboard payload");
        let dec = svc.decrypt_bytes(&enc).unwrap();
        assert_eq!(dec, b"super secret clipboard payload");
    }
}
