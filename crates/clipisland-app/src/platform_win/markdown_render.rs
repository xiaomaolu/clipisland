//! Shared pure-Rust Direct2D + DirectWrite Markdown renderer and hit-tester.
//!
//! Used by both Desktop Sticky Note cards (`widget_card_view.rs`) and the Settings "便签"
//! split-pane preview (`notes_view.rs`) so Markdown notes render consistently everywhere with:
//! - True word-wrapping and smooth vertical scrolling (`scroll_y` + subtle scrollbar)
//! - Headings (`#` / `##` / `###`), checklists (`- [ ]` / `- [x]` + `!` high-priority + strikethrough
//!   when checked), unordered/ordered lists, blockquotes, fenced code blocks, and horizontal rules
//! - Rich inline formatting (`**bold**`, `*italic*`, `~~strike~~`, `` `code` `` with pill backdrop,
//!   and `[label](url)` clickable links)
//! - Exact visual-space hit regions for checkboxes (preserving 0-based source `line_idx`) and links.

use crate::platform_win::d2d_kit;
use crate::platform_win::typography::{with_wide_scratch, TypographyContext};
use clipisland_core::markdown::{flatten_inline_utf16, parse_markdown, InlineRun, MdBlock};
use windows::core::w;
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1RenderTarget, ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, IDWriteTextLayout, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_HIT_TEST_METRICS,
    DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_WRAP,
};

#[derive(Clone, Copy, Debug)]
pub struct MdRenderStyle {
    pub base_font_size: f32,
    pub text_col: [f32; 4],
    pub muted_col: [f32; 4],
    pub accent_col: [f32; 4],
    pub rule_col: [f32; 4],
    pub code_bg_col: [f32; 4],
    pub opacity: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MdHitTarget {
    Checkbox(usize),
    Link(String),
}

#[derive(Clone, Debug, Default)]
pub struct MdRenderOutcome {
    pub total_content_height: f32,
    pub hit_regions: Vec<(D2D_RECT_F, MdHitTarget)>,
}

impl MdRenderOutcome {
    pub fn hit_test(&self, x: f32, y: f32) -> Option<&MdHitTarget> {
        self.hit_regions
            .iter()
            .find(|(r, _)| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom)
            .map(|(_, t)| t)
    }
}

fn pt(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

fn rect_intersects(a: D2D_RECT_F, b: D2D_RECT_F) -> bool {
    a.right > b.left && a.left < b.right && a.bottom > b.top && a.top < b.bottom
}

fn clamp_rect_to_viewport(r: D2D_RECT_F, vp: D2D_RECT_F) -> Option<D2D_RECT_F> {
    let left = r.left.max(vp.left);
    let top = r.top.max(vp.top);
    let right = r.right.min(vp.right);
    let bottom = r.bottom.min(vp.bottom);
    if right > left && bottom > top {
        Some(rect(left, top, right, bottom))
    } else {
        None
    }
}

unsafe fn mk_brush(rt: &ID2D1RenderTarget, rgba: [f32; 4]) -> Option<ID2D1SolidColorBrush> {
    d2d_kit::cached_brush(rt, rgba)
}

unsafe fn create_wrapped_format(
    typo: &TypographyContext,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
) -> Option<IDWriteTextFormat> {
    let fmt = typo.create_ui_format(weight, size).ok()?;
    let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
    Some(fmt)
}

#[allow(clippy::too_many_arguments)]
unsafe fn build_inline_layout(
    typo: &TypographyContext,
    fmt: &IDWriteTextFormat,
    runs: &[InlineRun],
    max_w: f32,
    base_font_size: f32,
    whole_strike: bool,
    b_accent: &ID2D1SolidColorBrush,
    b_code_fg: &ID2D1SolidColorBrush,
) -> Option<(IDWriteTextLayout, f32, Vec<(u32, u32)>, Vec<(u32, u32, String)>)> {
    let flat = flatten_inline_utf16(runs);
    let display = if flat.text.is_empty() { " " } else { flat.text.as_str() };
    let mut code_ranges = Vec::new();
    let mut link_ranges = Vec::new();

    let layout = with_wide_scratch(display, |wide| {
        typo.dwrite
            .CreateTextLayout(wide, fmt, max_w.max(24.0), 4096.0)
            .ok()
    })?;

    if whole_strike {
        let total_u16 = display.encode_utf16().count() as u32;
        if total_u16 > 0 {
            let _ = layout.SetStrikethrough(
                true,
                DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: total_u16,
                },
            );
        }
    }

    for span in &flat.spans {
        if span.len_u16 == 0 {
            continue;
        }
        let tr = DWRITE_TEXT_RANGE {
            startPosition: span.start_u16,
            length: span.len_u16,
        };
        if span.bold {
            let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, tr);
        }
        if span.italic {
            let _ = layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, tr);
        }
        if span.strike {
            let _ = layout.SetStrikethrough(true, tr);
        }
        if span.code {
            let _ = layout.SetFontFamilyName(w!("JetBrains Mono"), tr);
            let _ = layout.SetFontSize((base_font_size * 0.90).max(10.5), tr);
            let _ = layout.SetDrawingEffect(b_code_fg, tr);
            code_ranges.push((span.start_u16, span.len_u16));
        }
        if let Some(ref url) = span.link {
            let _ = layout.SetUnderline(true, tr);
            let _ = layout.SetDrawingEffect(b_accent, tr);
            link_ranges.push((span.start_u16, span.len_u16, url.clone()));
        }
    }

    let mut metrics = DWRITE_TEXT_METRICS::default();
    let h = if layout.GetMetrics(&mut metrics).is_ok() {
        metrics.height.max(base_font_size * 1.35)
    } else {
        base_font_size * 1.45
    };
    Some((layout, h, code_ranges, link_ranges))
}

unsafe fn range_rects(
    layout: &IDWriteTextLayout,
    start: u32,
    len: u32,
    origin_x: f32,
    origin_y: f32,
) -> Vec<D2D_RECT_F> {
    let mut buf = [DWRITE_HIT_TEST_METRICS::default(); 8];
    let mut actual = 0u32;
    let res = layout.HitTestTextRange(start, len, origin_x, origin_y, Some(&mut buf), &mut actual);
    if res.is_err() && actual == 0 {
        return Vec::new();
    }
    let count = (actual as usize).min(buf.len());
    let mut out = Vec::with_capacity(count);
    for m in &buf[..count] {
        if m.width > 0.5 && m.height > 0.5 {
            out.push(rect(m.left, m.top, m.left + m.width, m.top + m.height));
        }
    }
    out
}

/// Renders Markdown `body` inside `viewport` shifted by `scroll_y` DIPs, clipping cleanly and
/// returning total content height plus interactive checkbox/link hit regions in the same
/// coordinate space as `viewport`.
#[allow(clippy::too_many_arguments)]
pub unsafe fn render_markdown_box(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    body: &str,
    skip_leading_h1_matching: Option<&str>,
    viewport: D2D_RECT_F,
    scroll_y: f32,
    style: &MdRenderStyle,
) -> MdRenderOutcome {
    let mut outcome = MdRenderOutcome::default();
    let vp_w = viewport.right - viewport.left;
    let vp_h = viewport.bottom - viewport.top;
    if vp_w < 24.0 || vp_h < 16.0 {
        return outcome;
    }

    let blocks = parse_markdown(body, skip_leading_h1_matching);
    let base_fs = style.base_font_size.clamp(11.5, 22.0);
    let Some(fmt_body) = create_wrapped_format(typo, base_fs, DWRITE_FONT_WEIGHT_NORMAL) else {
        return outcome;
    };
    let fmt_h1 = create_wrapped_format(typo, (base_fs * 1.30).min(24.0), DWRITE_FONT_WEIGHT_SEMI_BOLD);
    let fmt_h2 = create_wrapped_format(typo, (base_fs * 1.16).min(21.0), DWRITE_FONT_WEIGHT_SEMI_BOLD);
    let fmt_h3 = create_wrapped_format(typo, (base_fs * 1.06).min(19.0), DWRITE_FONT_WEIGHT_SEMI_BOLD);
    let fmt_badge = typo
        .create_ui_format(DWRITE_FONT_WEIGHT_BOLD, (base_fs * 0.78).clamp(9.5, 13.0))
        .ok();
    let fmt_mono = typo.create_mono_format((base_fs * 0.88).clamp(10.5, 17.0)).ok();
    if let Some(ref fm) = fmt_mono {
        let _ = fm.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
    }

    let op = style.opacity.clamp(0.0, 1.0);
    let done_col = [
        style.text_col[0],
        style.text_col[1],
        style.text_col[2],
        style.text_col[3] * 0.48,
    ];
    let ring_col = [
        style.text_col[0],
        style.text_col[1],
        style.text_col[2],
        style.text_col[3] * 0.45,
    ];
    let code_fg = [
        style.accent_col[0] * 0.75 + style.text_col[0] * 0.25,
        style.accent_col[1] * 0.75 + style.text_col[1] * 0.25,
        style.accent_col[2] * 0.75 + style.text_col[2] * 0.25,
        style.text_col[3].max(0.85) * op,
    ];

    let (
        Some(b_txt),
        Some(b_muted),
        Some(b_done),
        Some(b_acc),
        Some(b_rule),
        Some(b_ring),
        Some(b_code_bg),
        Some(b_code_fg),
    ) = (
        mk_brush(rt, style.text_col),
        mk_brush(rt, style.muted_col),
        mk_brush(rt, done_col),
        mk_brush(rt, style.accent_col),
        mk_brush(rt, style.rule_col),
        mk_brush(rt, ring_col),
        mk_brush(rt, style.code_bg_col),
        mk_brush(rt, code_fg),
    )
    else {
        return outcome;
    };
    let b_white = mk_brush(rt, [1.0, 1.0, 1.0, 0.96 * op]);
    let b_prio = mk_brush(rt, [0.92, 0.28, 0.22, op]);
    let b_prio_bg = mk_brush(rt, [0.92, 0.28, 0.22, 0.14 * op]);

    // Reserve a thin 6px right gutter so scrolled text never touches the scrollbar thumb.
    let content_l = viewport.left;
    let content_r = (viewport.right - 6.0).max(content_l + 24.0);
    let content_w = content_r - content_l;

    rt.PushAxisAlignedClip(&viewport, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

    if blocks.is_empty() {
        let placeholder = "双击此处或点击右下角「编辑」开始书写…（支持 Markdown 与待办清单）";
        if let Ok(layout) = with_wide_scratch(placeholder, |w| {
            typo.dwrite.CreateTextLayout(w, &fmt_body, content_w, vp_h)
        }) {
            rt.DrawTextLayout(
                pt(content_l, viewport.top + 2.0),
                &layout,
                &b_muted,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
        rt.PopAxisAlignedClip();
        return outcome;
    }

    let mut cur_y = 0.0f32;
    let block_gap = (base_fs * 0.36).clamp(4.0, 8.0);
    let first_line_h = (base_fs * 1.42).clamp(18.0, 28.0);

    for (bi, block) in blocks.iter().enumerate() {
        match block {
            MdBlock::Spacer => {
                cur_y += (base_fs * 0.48).clamp(5.0, 10.0);
            }
            MdBlock::Rule => {
                let draw_y = viewport.top + cur_y - scroll_y + 6.0;
                if draw_y >= viewport.top - 4.0 && draw_y <= viewport.bottom + 4.0 {
                    rt.DrawLine(
                        pt(content_l, draw_y),
                        pt(content_r, draw_y),
                        &b_rule,
                        1.0,
                        None,
                    );
                }
                cur_y += 12.0;
            }
            MdBlock::Heading { level, runs, .. } => {
                if bi > 0 {
                    cur_y += 3.0;
                }
                let fmt = match level {
                    1 => fmt_h1.as_ref().unwrap_or(&fmt_body),
                    2 => fmt_h2.as_ref().unwrap_or(&fmt_body),
                    _ => fmt_h3.as_ref().unwrap_or(&fmt_body),
                };
                let h_fs = match level {
                    1 => base_fs * 1.30,
                    2 => base_fs * 1.16,
                    _ => base_fs * 1.06,
                };
                if let Some((layout, h, code_ranges, link_ranges)) = build_inline_layout(
                    typo, fmt, runs, content_w, h_fs, false, &b_acc, &b_code_fg,
                ) {
                    let draw_y = viewport.top + cur_y - scroll_y;
                    let blk_rect = rect(content_l, draw_y, content_r, draw_y + h);
                    if rect_intersects(blk_rect, viewport) {
                        for (s, l) in code_ranges {
                            for cr in range_rects(&layout, s, l, content_l, draw_y) {
                                let pill = rect(cr.left - 2.0, cr.top, cr.right + 2.0, cr.bottom);
                                rt.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: pill,
                                        radiusX: 4.0,
                                        radiusY: 4.0,
                                    },
                                    &b_code_bg,
                                );
                            }
                        }
                        rt.DrawTextLayout(
                            pt(content_l, draw_y),
                            &layout,
                            &b_txt,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                        for (s, l, url) in link_ranges {
                            for lr in range_rects(&layout, s, l, content_l, draw_y) {
                                if let Some(vis) = clamp_rect_to_viewport(lr, viewport) {
                                    outcome.hit_regions.push((vis, MdHitTarget::Link(url.clone())));
                                }
                            }
                        }
                    }
                    cur_y += h + block_gap;
                }
            }
            MdBlock::Todo {
                checked,
                high_priority,
                line_idx,
                runs,
            } => {
                let rad = 6.2f32;
                let text_indent = rad * 2.0 + 10.0 + if !*checked && *high_priority { 19.0 } else { 0.0 };
                let text_w = (content_w - text_indent).max(24.0);
                if let Some((layout, h, code_ranges, link_ranges)) = build_inline_layout(
                    typo,
                    &fmt_body,
                    runs,
                    text_w,
                    base_fs,
                    *checked,
                    &b_acc,
                    &b_code_fg,
                ) {
                    let row_h = h.max(first_line_h);
                    let draw_y = viewport.top + cur_y - scroll_y;
                    let blk_rect = rect(content_l, draw_y, content_r, draw_y + row_h);
                    if rect_intersects(blk_rect, viewport) {
                        let cx = content_l + rad + 2.0;
                        let cy = draw_y + first_line_h * 0.5;
                        if *checked {
                            rt.FillEllipse(
                                &D2D1_ELLIPSE {
                                    point: pt(cx, cy),
                                    radiusX: rad,
                                    radiusY: rad,
                                },
                                &b_acc,
                            );
                            if let Some(ref bw) = b_white {
                                rt.DrawLine(
                                    pt(cx - 3.0, cy + 0.2),
                                    pt(cx - 0.7, cy + 2.5),
                                    bw,
                                    1.6,
                                    None,
                                );
                                rt.DrawLine(
                                    pt(cx - 0.7, cy + 2.5),
                                    pt(cx + 3.2, cy - 2.3),
                                    bw,
                                    1.6,
                                    None,
                                );
                            }
                        } else {
                            let ring_b = if *high_priority {
                                b_prio.as_ref().unwrap_or(&b_ring)
                            } else {
                                &b_ring
                            };
                            rt.DrawEllipse(
                                &D2D1_ELLIPSE {
                                    point: pt(cx, cy),
                                    radiusX: rad,
                                    radiusY: rad,
                                },
                                ring_b,
                                if *high_priority { 1.7 } else { 1.4 },
                                None,
                            );
                            if *high_priority {
                                let bx = content_l + rad * 2.0 + 9.0;
                                let badge = rect(bx, cy - 7.5, bx + 15.0, cy + 7.5);
                                if let Some(ref bg) = b_prio_bg {
                                    rt.FillRoundedRectangle(
                                        &D2D1_ROUNDED_RECT {
                                            rect: badge,
                                            radiusX: 4.0,
                                            radiusY: 4.0,
                                        },
                                        bg,
                                    );
                                }
                                if let (Some(ref bp), Some(ref fb)) = (&b_prio, &fmt_badge) {
                                    d2d_kit::draw_text_clipped(rt, fb, "!", rect(bx + 5.0, cy - 7.5, bx + 15.0, cy + 7.5), bp);
                                }
                            }
                        }

                        // Record clickable checkbox region in viewport-clipped coordinates.
                        let hit_r = rect(
                            content_l - 2.0,
                            draw_y,
                            content_l + rad * 2.0 + 8.0,
                            draw_y + first_line_h.max(20.0),
                        );
                        if let Some(vis) = clamp_rect_to_viewport(hit_r, viewport) {
                            outcome.hit_regions.push((vis, MdHitTarget::Checkbox(*line_idx)));
                        }

                        let tx = content_l + text_indent;
                        let ty = draw_y + ((first_line_h - base_fs * 1.32).max(0.0) * 0.25);
                        for (s, l) in code_ranges {
                            for cr in range_rects(&layout, s, l, tx, ty) {
                                let pill = rect(cr.left - 2.0, cr.top, cr.right + 2.0, cr.bottom);
                                rt.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: pill,
                                        radiusX: 4.0,
                                        radiusY: 4.0,
                                    },
                                    &b_code_bg,
                                );
                            }
                        }
                        rt.DrawTextLayout(
                            pt(tx, ty),
                            &layout,
                            if *checked { &b_done } else { &b_txt },
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                        for (s, l, url) in link_ranges {
                            for lr in range_rects(&layout, s, l, tx, ty) {
                                if let Some(vis) = clamp_rect_to_viewport(lr, viewport) {
                                    outcome.hit_regions.push((vis, MdHitTarget::Link(url.clone())));
                                }
                            }
                        }
                    }
                    cur_y += row_h + block_gap;
                }
            }
            MdBlock::Bullet { runs, .. } => {
                let indent = 15.0f32;
                let text_w = (content_w - indent).max(24.0);
                if let Some((layout, h, code_ranges, link_ranges)) = build_inline_layout(
                    typo, &fmt_body, runs, text_w, base_fs, false, &b_acc, &b_code_fg,
                ) {
                    let draw_y = viewport.top + cur_y - scroll_y;
                    let blk_rect = rect(content_l, draw_y, content_r, draw_y + h);
                    if rect_intersects(blk_rect, viewport) {
                        rt.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: pt(content_l + 5.5, draw_y + first_line_h * 0.46),
                                radiusX: 2.3,
                                radiusY: 2.3,
                            },
                            &b_acc,
                        );
                        let tx = content_l + indent;
                        for (s, l) in code_ranges {
                            for cr in range_rects(&layout, s, l, tx, draw_y) {
                                let pill = rect(cr.left - 2.0, cr.top, cr.right + 2.0, cr.bottom);
                                rt.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: pill,
                                        radiusX: 4.0,
                                        radiusY: 4.0,
                                    },
                                    &b_code_bg,
                                );
                            }
                        }
                        rt.DrawTextLayout(
                            pt(tx, draw_y),
                            &layout,
                            &b_txt,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                        for (s, l, url) in link_ranges {
                            for lr in range_rects(&layout, s, l, tx, draw_y) {
                                if let Some(vis) = clamp_rect_to_viewport(lr, viewport) {
                                    outcome.hit_regions.push((vis, MdHitTarget::Link(url.clone())));
                                }
                            }
                        }
                    }
                    cur_y += h + block_gap;
                }
            }
            MdBlock::Ordered { number, runs, .. } => {
                let indent = 22.0f32;
                let text_w = (content_w - indent).max(24.0);
                if let Some((layout, h, code_ranges, link_ranges)) = build_inline_layout(
                    typo, &fmt_body, runs, text_w, base_fs, false, &b_acc, &b_code_fg,
                ) {
                    let draw_y = viewport.top + cur_y - scroll_y;
                    let blk_rect = rect(content_l, draw_y, content_r, draw_y + h);
                    if rect_intersects(blk_rect, viewport) {
                        let num_s = format!("{number}.");
                        d2d_kit::draw_text_clipped(
                            rt,
                            &fmt_body,
                            &num_s,
                            rect(content_l, draw_y, content_l + indent, draw_y + first_line_h),
                            &b_muted,
                        );
                        let tx = content_l + indent;
                        for (s, l) in code_ranges {
                            for cr in range_rects(&layout, s, l, tx, draw_y) {
                                let pill = rect(cr.left - 2.0, cr.top, cr.right + 2.0, cr.bottom);
                                rt.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: pill,
                                        radiusX: 4.0,
                                        radiusY: 4.0,
                                    },
                                    &b_code_bg,
                                );
                            }
                        }
                        rt.DrawTextLayout(
                            pt(tx, draw_y),
                            &layout,
                            &b_txt,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                        for (s, l, url) in link_ranges {
                            for lr in range_rects(&layout, s, l, tx, draw_y) {
                                if let Some(vis) = clamp_rect_to_viewport(lr, viewport) {
                                    outcome.hit_regions.push((vis, MdHitTarget::Link(url.clone())));
                                }
                            }
                        }
                    }
                    cur_y += h + block_gap;
                }
            }
            MdBlock::Quote { runs, .. } => {
                let indent = 11.0f32;
                let text_w = (content_w - indent).max(24.0);
                if let Some((layout, h, code_ranges, link_ranges)) = build_inline_layout(
                    typo, &fmt_body, runs, text_w, base_fs, false, &b_acc, &b_code_fg,
                ) {
                    let draw_y = viewport.top + cur_y - scroll_y;
                    let blk_rect = rect(content_l, draw_y, content_r, draw_y + h);
                    if rect_intersects(blk_rect, viewport) {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: rect(content_l + 1.0, draw_y + 2.0, content_l + 3.5, draw_y + h - 2.0),
                                radiusX: 1.5,
                                radiusY: 1.5,
                            },
                            &b_acc,
                        );
                        let tx = content_l + indent;
                        for (s, l) in code_ranges {
                            for cr in range_rects(&layout, s, l, tx, draw_y) {
                                let pill = rect(cr.left - 2.0, cr.top, cr.right + 2.0, cr.bottom);
                                rt.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: pill,
                                        radiusX: 4.0,
                                        radiusY: 4.0,
                                    },
                                    &b_code_bg,
                                );
                            }
                        }
                        rt.DrawTextLayout(
                            pt(tx, draw_y),
                            &layout,
                            &b_muted,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                        for (s, l, url) in link_ranges {
                            for lr in range_rects(&layout, s, l, tx, draw_y) {
                                if let Some(vis) = clamp_rect_to_viewport(lr, viewport) {
                                    outcome.hit_regions.push((vis, MdHitTarget::Link(url.clone())));
                                }
                            }
                        }
                    }
                    cur_y += h + block_gap;
                }
            }
            MdBlock::CodeBlock { code, .. } => {
                let pad_x = 8.0f32;
                let pad_y = 6.0f32;
                let inner_w = (content_w - pad_x * 2.0).max(24.0);
                let fmt = fmt_mono.as_ref().unwrap_or(&fmt_body);
                let display = if code.is_empty() { " " } else { code.as_str() };
                if let Ok(layout) = with_wide_scratch(display, |w| {
                    typo.dwrite.CreateTextLayout(w, fmt, inner_w, 4096.0)
                }) {
                    let mut metrics = DWRITE_TEXT_METRICS::default();
                    let th = if layout.GetMetrics(&mut metrics).is_ok() {
                        metrics.height.max(16.0)
                    } else {
                        18.0
                    };
                    let box_h = th + pad_y * 2.0;
                    let draw_y = viewport.top + cur_y - scroll_y;
                    let box_rect = rect(content_l, draw_y, content_r, draw_y + box_h);
                    if rect_intersects(box_rect, viewport) {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: box_rect,
                                radiusX: 6.0,
                                radiusY: 6.0,
                            },
                            &b_code_bg,
                        );
                        rt.DrawTextLayout(
                            pt(content_l + pad_x, draw_y + pad_y),
                            &layout,
                            &b_txt,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                    }
                    cur_y += box_h + block_gap + 2.0;
                }
            }
            MdBlock::Paragraph { runs, .. } => {
                if let Some((layout, h, code_ranges, link_ranges)) = build_inline_layout(
                    typo, &fmt_body, runs, content_w, base_fs, false, &b_acc, &b_code_fg,
                ) {
                    let draw_y = viewport.top + cur_y - scroll_y;
                    let blk_rect = rect(content_l, draw_y, content_r, draw_y + h);
                    if rect_intersects(blk_rect, viewport) {
                        for (s, l) in code_ranges {
                            for cr in range_rects(&layout, s, l, content_l, draw_y) {
                                let pill = rect(cr.left - 2.0, cr.top, cr.right + 2.0, cr.bottom);
                                rt.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: pill,
                                        radiusX: 4.0,
                                        radiusY: 4.0,
                                    },
                                    &b_code_bg,
                                );
                            }
                        }
                        rt.DrawTextLayout(
                            pt(content_l, draw_y),
                            &layout,
                            &b_txt,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                        for (s, l, url) in link_ranges {
                            for lr in range_rects(&layout, s, l, content_l, draw_y) {
                                if let Some(vis) = clamp_rect_to_viewport(lr, viewport) {
                                    outcome.hit_regions.push((vis, MdHitTarget::Link(url.clone())));
                                }
                            }
                        }
                    }
                    cur_y += h + block_gap;
                }
            }
        }
    }

    outcome.total_content_height = cur_y;

    // Draw subtle right-edge scrollbar thumb whenever content overflows the viewport.
    if cur_y > vp_h + 2.0 {
        let ratio = (vp_h / cur_y).clamp(0.12, 1.0);
        let thumb_h = (vp_h * ratio).max(22.0);
        let max_scroll = (cur_y - vp_h).max(1.0);
        let frac = (scroll_y / max_scroll).clamp(0.0, 1.0);
        let thumb_t = viewport.top + frac * (vp_h - thumb_h);
        let thumb_r = rect(viewport.right - 3.0, thumb_t, viewport.right, thumb_t + thumb_h);
        if let Some(b_thumb) = mk_brush(
            rt,
            [
                style.text_col[0],
                style.text_col[1],
                style.text_col[2],
                0.24 * op,
            ],
        ) {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: thumb_r,
                    radiusX: 1.5,
                    radiusY: 1.5,
                },
                &b_thumb,
            );
        }
    }

    rt.PopAxisAlignedClip();
    outcome
}
