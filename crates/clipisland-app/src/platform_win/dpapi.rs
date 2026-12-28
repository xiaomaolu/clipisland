use clipisland_core::model::{CoreError, Result};
use clipisland_core::privacy::KeyProtector;
use windows::Win32::Foundation::LocalFree;
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

/// Windows DPAPI key protector (FR-008 & FR-012):
/// Encrypts the local master AES-256 key bound to the current Windows user account.
pub struct WindowsDpapiProtector;

impl KeyProtector for WindowsDpapiProtector {
    fn protect(&self, raw_key: &[u8]) -> Result<Vec<u8>> {
        let mut input = CRYPT_INTEGER_BLOB {
            cbData: raw_key.len() as u32,
            pbData: raw_key.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptProtectData(
                &mut input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
            .map_err(|e| CoreError::Crypto(format!("DPAPI protect failed: {e}")))?;

            let slice = std::slice::from_raw_parts(output.pbData, output.cbData as usize);
            let result = slice.to_vec();
            let _ = LocalFree(windows::Win32::Foundation::HLOCAL(output.pbData as _));
            Ok(result)
        }
    }

    fn unprotect(&self, protected: &[u8]) -> Result<Vec<u8>> {
        let mut input = CRYPT_INTEGER_BLOB {
            cbData: protected.len() as u32,
            pbData: protected.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(
                &mut input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
            .map_err(|e| CoreError::Crypto(format!("DPAPI unprotect failed: {e}")))?;

            let slice = std::slice::from_raw_parts(output.pbData, output.cbData as usize);
            let result = slice.to_vec();
            let _ = LocalFree(windows::Win32::Foundation::HLOCAL(output.pbData as _));
            Ok(result)
        }
    }
}
