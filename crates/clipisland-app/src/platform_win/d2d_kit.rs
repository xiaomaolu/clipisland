//! Shared high-performance Direct2D & DirectWrite resource caches.
//!
//! Eliminates per-frame `CreateSolidColorBrush` and `IDWriteTextFormat` COM allocations
//! across desktop cards, settings, detail editors, and overlays, and enforces universal
//! DirectWrite ellipsis trimming so text never clips mid-glyph on tight viewports.

use crate::platform_win::typography::{with_wide_scratch, TypographyContext};
use std::cell::RefCell;
use std::collections::HashMap;
use windows::core::Interface;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1RenderTarget, ID2D1SolidColorBrush, D2D1_DRAW_TEXT_OPTIONS_CLIP,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};

/// HRESULT for `D2DERR_RECREATE_TARGET` (GPU reset / RDP reconnect / sleep wake).
pub const D2DERR_RECREATE_TARGET_HR: i32 = 0x8899_000Cu32 as i32;

/// Returns true when a Direct2D `EndDraw` result requires recreating the render target.
#[inline]
pub fn is_device_lost(res: &windows::core::Result<()>) -> bool {
    matches!(res, Err(e) if e.code().0 == D2DERR_RECREATE_TARGET_HR)
}

#[inline]
fn quantize_rgba(rgba: [f32; 4]) -> u32 {
    let r = (rgba[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    let g = (rgba[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    let b = (rgba[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    let a = (rgba[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    (r << 24) | (g << 16) | (b << 8) | a
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum CachedFontKind {
    UiNormal,
    UiMedium,
    UiSemiBold,
    UiBold,
    Mono,
}

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum CachedAlign {
    Leading,
    Center,
    Trailing,
    CenterMiddle,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct TextFormatKey {
    kind: CachedFontKind,
    /// Font size in tenths of a DIP (e.g. `125` = `12.5`).
    size_tenths: u16,
    align: CachedAlign,
    wrap: bool,
}

const MAX_BRUSHES_PER_TARGET: usize = 96;
const MAX_CACHED_TARGETS: usize = 16;
const MAX_CACHED_FORMATS: usize = 96;

thread_local! {
    static BRUSH_POOLS: RefCell<HashMap<usize, HashMap<u32, ID2D1SolidColorBrush>>> =
        RefCell::new(HashMap::new());
    static TEXT_FORMATS: RefCell<HashMap<TextFormatKey, IDWriteTextFormat>> =
        RefCell::new(HashMap::new());
}

/// Drops all cached brushes belonging to `rt` (must be called before releasing or recreating a render target).
pub fn release_render_target_brushes(rt: &ID2D1RenderTarget) {
    let ptr = rt.as_raw() as usize;
    BRUSH_POOLS.with(|pools| {
        pools.borrow_mut().remove(&ptr);
    });
}

/// Returns a cached solid-color brush bound to `rt`, avoiding per-frame COM allocations.
pub unsafe fn cached_brush(
    rt: &ID2D1RenderTarget,
    rgba: [f32; 4],
) -> Option<ID2D1SolidColorBrush> {
    let rt_ptr = rt.as_raw() as usize;
    let key = quantize_rgba(rgba);
    let existing = BRUSH_POOLS.with(|pools| {
        pools
            .borrow()
            .get(&rt_ptr)
            .and_then(|m| m.get(&key).cloned())
    });
    if existing.is_some() {
        return existing;
    }

    let color = D2D1_COLOR_F {
        r: rgba[0],
        g: rgba[1],
        b: rgba[2],
        a: rgba[3],
    };
    let created = rt.CreateSolidColorBrush(&color, None).ok()?;
    BRUSH_POOLS.with(|pools| {
        let mut guard = pools.borrow_mut();
        if guard.len() >= MAX_CACHED_TARGETS && !guard.contains_key(&rt_ptr) {
            guard.clear();
        }
        let map = guard.entry(rt_ptr).or_default();
        if map.len() >= MAX_BRUSHES_PER_TARGET {
            map.clear();
        }
        map.insert(key, created.clone());
    });
    Some(created)
}

/// Returns a cached `IDWriteTextFormat` with automatic character-ellipsis trimming attached.
pub fn cached_text_format(
    typo: &TypographyContext,
    kind: CachedFontKind,
    size: f32,
    align: CachedAlign,
    wrap: bool,
) -> Option<IDWriteTextFormat> {
    let key = TextFormatKey {
        kind,
        size_tenths: (size.clamp(6.0, 96.0) * 10.0).round() as u16,
        align,
        wrap,
    };
    let existing = TEXT_FORMATS.with(|cache| cache.borrow().get(&key).cloned());
    if existing.is_some() {
        return existing;
    }

    let fmt = match kind {
        CachedFontKind::UiNormal => typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, size),
        CachedFontKind::UiMedium => typo.create_ui_format(DWRITE_FONT_WEIGHT_MEDIUM, size),
        CachedFontKind::UiSemiBold => typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, size),
        CachedFontKind::UiBold => typo.create_ui_format(DWRITE_FONT_WEIGHT_BOLD, size),
        CachedFontKind::Mono => typo.create_mono_format(size),
    }
    .ok()?;

    unsafe {
        let _ = fmt.SetWordWrapping(if wrap {
            DWRITE_WORD_WRAPPING_WRAP
        } else {
            DWRITE_WORD_WRAPPING_NO_WRAP
        });
        let text_align: DWRITE_TEXT_ALIGNMENT = match align {
            CachedAlign::Leading => DWRITE_TEXT_ALIGNMENT_LEADING,
            CachedAlign::Center | CachedAlign::CenterMiddle => DWRITE_TEXT_ALIGNMENT_CENTER,
            CachedAlign::Trailing => DWRITE_TEXT_ALIGNMENT_TRAILING,
        };
        let _ = fmt.SetTextAlignment(text_align);
        if align == CachedAlign::CenterMiddle {
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }
        typo.apply_ellipsis_trimming(&fmt);
    }

    TEXT_FORMATS.with(|cache| {
        let mut map = cache.borrow_mut();
        if map.len() >= MAX_CACHED_FORMATS {
            map.clear();
        }
        map.insert(key, fmt.clone());
    });
    Some(fmt)
}

/// Converts `DWRITE_FONT_WEIGHT` to `CachedFontKind` for convenient call sites.
#[inline]
pub fn ui_font_kind(weight: DWRITE_FONT_WEIGHT) -> CachedFontKind {
    if weight.0 >= DWRITE_FONT_WEIGHT_BOLD.0 {
        CachedFontKind::UiBold
    } else if weight.0 >= DWRITE_FONT_WEIGHT_SEMI_BOLD.0 {
        CachedFontKind::UiSemiBold
    } else if weight.0 >= DWRITE_FONT_WEIGHT_MEDIUM.0 {
        CachedFontKind::UiMedium
    } else {
        CachedFontKind::UiNormal
    }
}

/// Draws clipped UTF-16 text using the shared thread-local scratch buffer (zero heap allocation).
pub unsafe fn draw_text_clipped(
    rt: &ID2D1RenderTarget,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
) {
    with_wide_scratch(text, |wide| {
        rt.DrawText(wide, fmt, &rect, brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, Default::default());
    });
}
