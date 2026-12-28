//! Embedded SIL Open Font License 1.1 variable fonts compressed with zlib:
//! - Inter Variable (`inter-var.ttf.z`): Latin, numerals, UI punctuation
//! - Noto Sans SC Variable (`noto-sans-sc-var.ttf.z`): 20,992 CJK Unified Ideographs + CJK punctuation (`wght` 400..700)
//! - JetBrains Mono Variable (`jetbrains-mono-var.ttf.z`): monospace code, JSON, paths, color values

#![cfg_attr(not(windows), allow(dead_code))]

use flate2::read::ZlibDecoder;
use std::io::Read;
use std::sync::OnceLock;

const INTER_Z: &[u8] = include_bytes!("../assets/fonts/inter-var.ttf.z");
const NOTO_SC_Z: &[u8] = include_bytes!("../assets/fonts/noto-sans-sc-var.ttf.z");
const JETBRAINS_MONO_Z: &[u8] = include_bytes!("../assets/fonts/jetbrains-mono-var.ttf.z");

pub struct EmbeddedFontBytes {
    pub inter: Vec<u8>,
    pub noto_sans_sc: Vec<u8>,
    pub jetbrains_mono: Vec<u8>,
}

fn inflate_zlib(compressed: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = ZlibDecoder::new(compressed);
    let mut out = Vec::new();
    decoder
        .read_to_end(&mut out)
        .map_err(|e| format!("failed to decompress embedded font: {e}"))?;
    if out.len() < 12 {
        return Err("decompressed font too small".to_string());
    }
    Ok(out)
}

/// Decompresses all 3 embedded OpenType variable fonts once per process and keeps them in memory
/// for zero-install DirectWrite `IDWriteInMemoryFontFileLoader` registration.
pub fn embedded_fonts() -> &'static EmbeddedFontBytes {
    static CACHE: OnceLock<EmbeddedFontBytes> = OnceLock::new();
    CACHE.get_or_init(|| EmbeddedFontBytes {
        inter: inflate_zlib(INTER_Z).unwrap_or_default(),
        noto_sans_sc: inflate_zlib(NOTO_SC_Z).unwrap_or_default(),
        jetbrains_mono: inflate_zlib(JETBRAINS_MONO_Z).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_valid_sfnt(bytes: &[u8]) -> bool {
        bytes.len() > 1024
            && (&bytes[0..4] == b"\x00\x01\x00\x00" || &bytes[0..4] == b"OTTO")
    }

    #[test]
    fn embedded_ofl_variable_fonts_decompress_to_valid_truetype() {
        let fonts = embedded_fonts();
        assert!(is_valid_sfnt(&fonts.inter), "Inter TTF header invalid");
        assert!(
            is_valid_sfnt(&fonts.noto_sans_sc),
            "Noto Sans SC TTF header invalid"
        );
        assert!(
            is_valid_sfnt(&fonts.jetbrains_mono),
            "JetBrains Mono TTF header invalid"
        );
        // Verify each font carries a variable `fvar` table for smooth 400/500/600 weights
        assert!(fonts.inter.windows(4).any(|w| w == b"fvar"));
        assert!(fonts.noto_sans_sc.windows(4).any(|w| w == b"fvar"));
        assert!(fonts.jetbrains_mono.windows(4).any(|w| w == b"fvar"));
    }
}
