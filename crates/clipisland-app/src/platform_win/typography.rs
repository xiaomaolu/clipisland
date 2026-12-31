//! Native Windows DirectWrite in-memory typography engine:
//! - Loads embedded SIL OFL 1.1 variable fonts (`Inter` + `Noto Sans SC` + `JetBrains Mono`)
//!   purely in memory via `IDWriteFactory5::CreateInMemoryFontFileLoader` (zero installation).
//! - Configures `IDWriteFontFallbackBuilder` so Latin/numerals use `Inter`, CJK uses
//!   `Noto Sans SC` (optical scale 0.97 for macOS-like baseline/x-height harmony) with smooth
//!   continuous Regular (400) / Medium (500) / SemiBold (600) weights, and emojis/rare scripts
//!   fall back seamlessly to Windows System Font Fallback.
//! - Applies theme-tuned Direct2D grayscale + `NATURAL_SYMMETRIC` rendering params to eliminate
//!   thin/washed-out white text on dark obsidian glass surfaces.

use crate::embedded_fonts::embedded_fonts;
use std::cell::RefCell;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Graphics::Direct2D::{
    ID2D1RenderTarget, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory5, IDWriteFontCollection,
    IDWriteFontCollection1, IDWriteFontFallback, IDWriteFontFileLoader,
    IDWriteInMemoryFontFileLoader, IDWriteRenderingParams, IDWriteTextFormat, IDWriteTextFormat1,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_PIXEL_GEOMETRY_FLAT,
    DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_UNICODE_RANGE,
};

#[derive(Clone)]
pub struct TypographyContext {
    pub dwrite: IDWriteFactory,
    collection: Option<IDWriteFontCollection1>,
    ui_fallback: Option<IDWriteFontFallback>,
    mono_fallback: Option<IDWriteFontFallback>,
    dark_params: Option<IDWriteRenderingParams>,
    light_params: Option<IDWriteRenderingParams>,
    // Keep the registered in-memory loader alive for the lifetime of the shared factory.
    _loader: Option<IDWriteInMemoryFontFileLoader>,
}

thread_local! {
    static SHARED_TYPOGRAPHY: RefCell<Option<TypographyContext>> = const { RefCell::new(None) };
    static WIDE_SCRATCH: RefCell<Vec<u16>> = RefCell::new(Vec::with_capacity(256));
}

/// Drops the shared thread-local DirectWrite context on the UI thread before process exit.
pub fn release_thread_context() {
    SHARED_TYPOGRAPHY.with(|slot| {
        let _ = slot.borrow_mut().take();
    });
}

/// Encodes `text` into UTF-16 inside a reusable thread-local scratch buffer (zero heap
/// allocations on steady-state rendering frames).
pub fn with_wide_scratch<R>(text: &str, f: impl FnOnce(&[u16]) -> R) -> R {
    WIDE_SCRATCH.with(|cell| {
        if let Ok(mut buf) = cell.try_borrow_mut() {
            buf.clear();
            buf.extend(text.encode_utf16());
            f(&buf)
        } else {
            let tmp: Vec<u16> = text.encode_utf16().collect();
            f(&tmp)
        }
    })
}

impl TypographyContext {
    /// Returns the UI-thread shared typography context, initializing embedded in-memory fonts once.
    pub fn shared() -> windows::core::Result<Self> {
        if let Some(existing) = SHARED_TYPOGRAPHY.with(|slot| slot.borrow().clone()) {
            return Ok(existing);
        }
        let ctx = Self::init()?;
        SHARED_TYPOGRAPHY.with(|slot| *slot.borrow_mut() = Some(ctx.clone()));
        Ok(ctx)
    }

    fn init() -> windows::core::Result<Self> {
        unsafe {
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            // Theme-tuned grayscale rendering params for per-pixel alpha glass & light surfaces:
            // - Dark obsidian glass: lower gamma (1.62) + higher enhanced contrast (0.90) gives
            //   white/silver text full, crisp CoreText-like stroke weight without color fringing.
            // - Light alabaster surface: balanced gamma (1.85) + crisp contrast (0.55).
            let dark_params = dwrite
                .CreateCustomRenderingParams(
                    1.62,
                    0.90,
                    0.0,
                    DWRITE_PIXEL_GEOMETRY_FLAT,
                    DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                )
                .ok();
            let light_params = dwrite
                .CreateCustomRenderingParams(
                    1.85,
                    0.55,
                    0.0,
                    DWRITE_PIXEL_GEOMETRY_FLAT,
                    DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                )
                .ok();

            let (collection, ui_fallback, mono_fallback, loader) =
                match init_in_memory_fonts(&dwrite) {
                    Ok((col, ui_fb, mono_fb, ldr)) => (Some(col), Some(ui_fb), Some(mono_fb), Some(ldr)),
                    Err(_) => (None, None, None, None),
                };

            Ok(Self {
                dwrite,
                collection,
                ui_fallback,
                mono_fallback,
                dark_params,
                light_params,
                _loader: loader,
            })
        }
    }

    /// Creates a UI text format using embedded `Inter` + `Noto Sans SC` (with system fallback),
    /// gracefully falling back to `Segoe UI Variable` if in-memory font APIs are unavailable.
    pub fn create_ui_format(
        &self,
        weight: DWRITE_FONT_WEIGHT,
        size: f32,
    ) -> windows::core::Result<IDWriteTextFormat> {
        unsafe {
            let (family, col_opt) = if let Some(ref col) = self.collection {
                let base_col: IDWriteFontCollection = col.clone().into();
                (w!("Inter"), Some(base_col))
            } else {
                (w!("Segoe UI Variable"), None)
            };

            let fmt = self.dwrite.CreateTextFormat(
                family,
                col_opt.as_ref(),
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("zh-CN"),
            )?;
            if let Some(ref fb) = self.ui_fallback {
                if let Ok(fmt1) = fmt.cast::<IDWriteTextFormat1>() {
                    let _ = fmt1.SetFontFallback(fb);
                }
            }
            Ok(fmt)
        }
    }

    /// Creates a monospace text format using embedded `JetBrains Mono` + `Noto Sans SC`.
    pub fn create_mono_format(&self, size: f32) -> windows::core::Result<IDWriteTextFormat> {
        unsafe {
            let (family, col_opt) = if let Some(ref col) = self.collection {
                let base_col: IDWriteFontCollection = col.clone().into();
                (w!("JetBrains Mono"), Some(base_col))
            } else {
                (w!("Cascadia Mono"), None)
            };

            let fmt = self.dwrite.CreateTextFormat(
                family,
                col_opt.as_ref(),
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("zh-CN"),
            )?;
            if let Some(ref fb) = self.mono_fallback {
                if let Ok(fmt1) = fmt.cast::<IDWriteTextFormat1>() {
                    let _ = fmt1.SetFontFallback(fb);
                }
            }
            Ok(fmt)
        }
    }

    /// Configures Direct2D render target for crisp grayscale anti-aliasing and theme-tuned contrast.
    pub fn apply_render_target_tuning(&self, rt: &ID2D1RenderTarget, dark_mode: bool) {
        unsafe {
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let params = if dark_mode {
                self.dark_params.as_ref()
            } else {
                self.light_params.as_ref()
            };
            if let Some(p) = params {
                rt.SetTextRenderingParams(p);
            }
        }
    }

    /// Attaches a DirectWrite character-granularity ellipsis trimming sign (`…`) to a text format
    /// so overflowing single-line labels truncate cleanly instead of slicing glyphs mid-character.
    pub fn apply_ellipsis_trimming(&self, fmt: &IDWriteTextFormat) {
        unsafe {
            if let Ok(sign) = self.dwrite.CreateEllipsisTrimmingSign(fmt) {
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                let _ = fmt.SetTrimming(&trimming, &sign);
            }
        }
    }

    /// Measures single-line layout width (DIPs) using the reusable UTF-16 scratch buffer.
    pub fn measure_text_width(&self, fmt: &IDWriteTextFormat, text: &str, max_width: f32) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        with_wide_scratch(text, |wide| unsafe {
            if let Ok(layout) = self.dwrite.CreateTextLayout(wide, fmt, max_width, 28.0) {
                let mut metrics = DWRITE_TEXT_METRICS::default();
                if layout.GetMetrics(&mut metrics).is_ok() {
                    return metrics.widthIncludingTrailingWhitespace.min(max_width);
                }
            }
            0.0
        })
    }
}

unsafe fn init_in_memory_fonts(
    dwrite: &IDWriteFactory,
) -> windows::core::Result<(
    IDWriteFontCollection1,
    IDWriteFontFallback,
    IDWriteFontFallback,
    IDWriteInMemoryFontFileLoader,
)> {
    let factory5: IDWriteFactory5 = dwrite.cast()?;
    let loader: IDWriteInMemoryFontFileLoader = factory5.CreateInMemoryFontFileLoader()?;
    let loader_base: IDWriteFontFileLoader = loader.clone().into();
    factory5.RegisterFontFileLoader(&loader_base)?;

    let fonts = embedded_fonts();
    let builder = factory5.CreateFontSetBuilder()?;
    for data in [&fonts.inter, &fonts.noto_sans_sc, &fonts.jetbrains_mono] {
        if !data.is_empty() {
            let file = loader.CreateInMemoryFontFileReference(
                &factory5,
                data.as_ptr() as *const _,
                data.len() as u32,
                None,
            )?;
            builder.AddFontFile(&file)?;
        }
    }

    let font_set = builder.CreateFontSet()?;
    let collection: IDWriteFontCollection1 = factory5.CreateFontCollectionFromFontSet(&font_set)?;
    let col_base: IDWriteFontCollection = collection.clone().into();
    let sys_fallback = factory5.GetSystemFontFallback()?;

    let latin_ranges = [DWRITE_UNICODE_RANGE {
        first: 0x0000,
        last: 0x2FFF,
    }];
    let cjk_ranges = [
        DWRITE_UNICODE_RANGE {
            first: 0x3000,
            last: 0x9FFF,
        },
        DWRITE_UNICODE_RANGE {
            first: 0xF900,
            last: 0xFAFF,
        },
        DWRITE_UNICODE_RANGE {
            first: 0xFF00,
            last: 0xFFEF,
        },
    ];

    let build_fallback = |primary_family: PCWSTR| -> windows::core::Result<IDWriteFontFallback> {
        let fb = factory5.CreateFontFallbackBuilder()?;
        let primary_list = [primary_family.as_ptr()];
        fb.AddMapping(
            &latin_ranges,
            &primary_list,
            &col_base,
            w!("en-US"),
            PCWSTR::null(),
            1.0,
        )?;
        let cjk_list = [w!("Noto Sans SC").as_ptr()];
        // Slight 0.97 optical scale aligns CJK ideograph visual height cleanly with Inter x-height
        fb.AddMapping(
            &cjk_ranges,
            &cjk_list,
            &col_base,
            w!("zh-CN"),
            PCWSTR::null(),
            0.97,
        )?;
        fb.AddMappings(&sys_fallback)?;
        fb.CreateFontFallback()
    };

    let ui_fallback = build_fallback(w!("Inter"))?;
    let mono_fallback = build_fallback(w!("JetBrains Mono"))?;
    Ok((collection, ui_fallback, mono_fallback, loader))
}
