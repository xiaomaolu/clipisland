//! Multi-colour vector sticker art for text cards (pure Direct2D shapes, no font glyphs).
//!
//! Every sticker is drawn centred at `(cx, cy)` fitting inside a `size x size` box so it stays
//! crisp on any DPI and never renders as a monochrome system emoji outline.

use crate::platform_win::d2d_kit;
use clipisland_core::widgets::ElementArt;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Factory, ID2D1RenderTarget, ID2D1SolidColorBrush, D2D1_ELLIPSE,
    D2D1_ROUNDED_RECT,
};

type Pt = (f32, f32);

fn solid(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn to_p(p: Pt) -> D2D_POINT_2F {
    D2D_POINT_2F { x: p.0, y: p.1 }
}

fn hex(r: u8, g: u8, b: u8) -> D2D1_COLOR_F {
    solid(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0)
}

unsafe fn mk_brush(rt: &ID2D1RenderTarget, c: D2D1_COLOR_F) -> Option<ID2D1SolidColorBrush> {
    d2d_kit::cached_brush(rt, [c.r, c.g, c.b, c.a])
}

unsafe fn fill_circle(rt: &ID2D1RenderTarget, cx: f32, cy: f32, r: f32, c: D2D1_COLOR_F) {
    if let Some(b) = mk_brush(rt, c) {
        rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx, y: cy }, radiusX: r, radiusY: r }, &b);
    }
}

unsafe fn fill_ellipse(rt: &ID2D1RenderTarget, cx: f32, cy: f32, rx: f32, ry: f32, c: D2D1_COLOR_F) {
    if let Some(b) = mk_brush(rt, c) {
        rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx, y: cy }, radiusX: rx, radiusY: ry }, &b);
    }
}

unsafe fn fill_round(rt: &ID2D1RenderTarget, l: f32, t: f32, w: f32, h: f32, rad: f32, c: D2D1_COLOR_F) {
    if let Some(b) = mk_brush(rt, c) {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: l, top: t, right: l + w, bottom: t + h }, radiusX: rad, radiusY: rad },
            &b,
        );
    }
}

unsafe fn line(rt: &ID2D1RenderTarget, a: Pt, b: Pt, width: f32, c: D2D1_COLOR_F) {
    if let Some(br) = mk_brush(rt, c) {
        rt.DrawLine(to_p(a), to_p(b), &br, width, None);
    }
}

unsafe fn polyline(rt: &ID2D1RenderTarget, pts: &[Pt], width: f32, c: D2D1_COLOR_F) {
    for pair in pts.windows(2) {
        line(rt, pair[0], pair[1], width, c);
    }
}

unsafe fn polygon(rt: &ID2D1RenderTarget, factory: &ID2D1Factory, pts: &[Pt], fill: D2D1_COLOR_F, stroke: Option<D2D1_COLOR_F>, sw: f32) {
    if pts.len() < 3 {
        return;
    }
    let Ok(geom) = factory.CreatePathGeometry() else { return };
    let Ok(sink) = geom.Open() else { return };
    sink.BeginFigure(to_p(pts[0]), D2D1_FIGURE_BEGIN_FILLED);
    let rest: Vec<D2D_POINT_2F> = pts[1..].iter().map(|&p| to_p(p)).collect();
    sink.AddLines(&rest);
    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    if sink.Close().is_err() {
        return;
    }
    if let Some(b) = mk_brush(rt, fill) {
        let _ = rt.FillGeometry(&geom, &b, None);
    }
    if let Some(sc) = stroke {
        if let Some(b) = mk_brush(rt, sc) {
            let _ = rt.DrawGeometry(&geom, &b, sw, None);
        }
    }
}

unsafe fn bezier_shape(
    rt: &ID2D1RenderTarget,
    factory: &ID2D1Factory,
    start: Pt,
    segments: &[(Pt, Pt, Pt)],
    fill: D2D1_COLOR_F,
) {
    if segments.is_empty() {
        return;
    }
    let Ok(geom) = factory.CreatePathGeometry() else { return };
    let Ok(sink) = geom.Open() else { return };
    sink.BeginFigure(to_p(start), D2D1_FIGURE_BEGIN_FILLED);
    let bez: Vec<D2D1_BEZIER_SEGMENT> = segments
        .iter()
        .map(|&(p1, p2, p3)| D2D1_BEZIER_SEGMENT { point1: to_p(p1), point2: to_p(p2), point3: to_p(p3) })
        .collect();
    sink.AddBeziers(&bez);
    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    if sink.Close().is_err() {
        return;
    }
    if let Some(b) = mk_brush(rt, fill) {
        let _ = rt.FillGeometry(&geom, &b, None);
    }
}

unsafe fn heart(rt: &ID2D1RenderTarget, factory: &ID2D1Factory, cx: f32, cy: f32, s: f32, c: D2D1_COLOR_F) {
    let p = |dx: f32, dy: f32| (cx + dx * s, cy + dy * s);
    bezier_shape(
        rt,
        factory,
        p(0.0, 0.34),
        &[
            (p(-0.56, 0.02), p(-0.62, -0.34), p(-0.26, -0.36)),
            (p(-0.10, -0.37), p(0.0, -0.26), p(0.0, -0.22)),
            (p(0.0, -0.26), p(0.10, -0.37), p(0.26, -0.36)),
            (p(0.62, -0.34), p(0.56, 0.02), p(0.0, 0.34)),
        ],
        c,
    );
}

pub unsafe fn draw_element_art(rt: &ID2D1RenderTarget, art: ElementArt, cx: f32, cy: f32, size: f32) {
    let s = size.max(8.0);
    let Ok(factory) = rt.GetFactory() else { return };
    match art {
        ElementArt::Heart => {
            heart(rt, &factory, cx, cy, s, hex(0xF9, 0x4D, 0x6D));
            fill_ellipse(rt, cx - 0.24 * s, cy - 0.20 * s, 0.11 * s, 0.06 * s, solid(1.0, 1.0, 1.0, 0.42));
        }
        ElementArt::Star => {
            let mut pts = Vec::with_capacity(10);
            for i in 0..10 {
                let ang = (-90.0 + i as f32 * 36.0).to_radians();
                let r = if i % 2 == 0 { 0.46 * s } else { 0.21 * s };
                pts.push((cx + ang.cos() * r, cy + ang.sin() * r));
            }
            polygon(rt, &factory, &pts, hex(0xFF, 0xC8, 0x3D), Some(hex(0xEE, 0x9B, 0x1E)), s * 0.045);
            fill_circle(rt, cx - 0.06 * s, cy - 0.05 * s, s * 0.06, solid(1.0, 1.0, 1.0, 0.45));
        }
        ElementArt::Flame => {
            let p = |dx: f32, dy: f32| (cx + dx * s, cy + dy * s);
            bezier_shape(
                rt,
                &factory,
                p(0.0, 0.42),
                &[
                    (p(-0.42, 0.42), p(-0.48, 0.08), p(-0.24, -0.14)),
                    (p(-0.12, -0.26), p(-0.06, -0.36), p(0.06, -0.46)),
                    (p(0.10, -0.28), p(0.32, -0.22), p(0.34, -0.06)),
                    (p(0.52, 0.14), p(0.42, 0.44), p(0.0, 0.42)),
                ],
                hex(0xFF, 0x7A, 0x29),
            );
            bezier_shape(
                rt,
                &factory,
                p(0.0, 0.40),
                &[
                    (p(-0.24, 0.40), p(-0.26, 0.18), p(-0.08, 0.02)),
                    (p(-0.02, -0.04), p(0.02, -0.10), p(0.06, -0.16)),
                    (p(0.18, -0.06), p(0.28, 0.10), p(0.22, 0.24)),
                    (p(0.18, 0.40), p(0.0, 0.40), p(0.0, 0.40)),
                ],
                hex(0xFF, 0xD2, 0x3F),
            );
            fill_circle(rt, cx, cy + 0.24 * s, s * 0.09, hex(0xFF, 0xF6, 0xC8));
        }
        ElementArt::Lightning => {
            let p = |dx: f32, dy: f32| (cx + dx * s, cy + dy * s);
            polygon(
                rt,
                &factory,
                &[p(0.10, -0.46), p(-0.34, 0.06), p(-0.06, 0.06), p(-0.14, 0.46), p(0.34, -0.10), p(0.06, -0.10), p(0.24, -0.46)],
                hex(0xFF, 0xD9, 0x3D),
                Some(hex(0xE5, 0x9B, 0x00)),
                s * 0.05,
            );
        }
        ElementArt::Rainbow => {
            // Arch inside a clip so only the top half of the concentric rings shows.
            let clip = D2D_RECT_F { left: cx - s * 0.5, top: cy - s * 0.52, right: cx + s * 0.5, bottom: cy + s * 0.04 };
            rt.PushAxisAlignedClip(&clip, windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
            let cols = [hex(0xFF, 0x5A, 0x6E), hex(0xFF, 0x9F, 0x2E), hex(0xFF, 0xD6, 0x2E), hex(0x4C, 0xD9, 0x64), hex(0x42, 0xB8, 0xFF)];
            for (i, c) in cols.iter().enumerate() {
                let r = s * (0.44 - i as f32 * 0.08);
                if let Some(b) = mk_brush(rt, *c) {
                    rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx, y: cy + s * 0.06 }, radiusX: r, radiusY: r }, &b, s * 0.085, None);
                }
            }
            rt.PopAxisAlignedClip();
            // Soft clouds at both ends
            for side in [-1.0f32, 1.0] {
                let bx = cx + side * s * 0.36;
                let by = cy + s * 0.06;
                let white = hex(0xF4, 0xF8, 0xFF);
                fill_circle(rt, bx, by, s * 0.12, white);
                fill_circle(rt, bx - s * 0.07, by + s * 0.03, s * 0.09, white);
                fill_circle(rt, bx + s * 0.08, by + s * 0.04, s * 0.08, white);
            }
        }
        ElementArt::Flower => {
            let petal = hex(0xFF, 0x74, 0xA8);
            let petal_alt = hex(0xFF, 0x8F, 0xBC);
            for i in 0..5 {
                let a = (-90.0 + i as f32 * 72.0).to_radians();
                let px = cx + a.cos() * s * 0.24;
                let py = cy + a.sin() * s * 0.24;
                fill_circle(rt, px, py, s * 0.19, if i % 2 == 0 { petal } else { petal_alt });
            }
            fill_circle(rt, cx, cy, s * 0.17, hex(0xFF, 0xD8, 0x4D));
            fill_circle(rt, cx - s * 0.04, cy - s * 0.04, s * 0.05, solid(1.0, 1.0, 1.0, 0.4));
        }
        ElementArt::Sun => {
            for i in 0..8 {
                let a = (i as f32 * 45.0).to_radians();
                let p0 = (cx + a.cos() * s * 0.31, cy + a.sin() * s * 0.31);
                let p1 = (cx + a.cos() * s * 0.47, cy + a.sin() * s * 0.47);
                line(rt, p0, p1, s * 0.075, hex(0xFF, 0xA9, 0x28));
            }
            fill_circle(rt, cx, cy, s * 0.27, hex(0xFF, 0xD4, 0x3B));
            fill_circle(rt, cx, cy, s * 0.19, hex(0xFF, 0xE5, 0x69));
        }
        _ => draw_extra_art(rt, &factory, art, cx, cy, s),
    }
}

unsafe fn draw_extra_art(rt: &ID2D1RenderTarget, factory: &ID2D1Factory, art: ElementArt, cx: f32, cy: f32, s: f32) {
    match art {
        ElementArt::Coffee => {
            let white = hex(0xF2, 0xF5, 0xFA);
            let brown = hex(0x7C, 0x4D, 0x2E);
            // Handle ring
            if let Some(b) = mk_brush(rt, white) {
                rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx + s * 0.25, y: cy + s * 0.06 }, radiusX: s * 0.13, radiusY: s * 0.13 }, &b, s * 0.075, None);
            }
            // Cup body
            fill_round(rt, cx - s * 0.28, cy - s * 0.14, s * 0.52, s * 0.42, s * 0.10, white);
            // Coffee surface
            fill_ellipse(rt, cx - s * 0.02, cy - s * 0.12, s * 0.24, s * 0.07, brown);
            // Saucer
            fill_round(rt, cx - s * 0.36, cy + s * 0.28, s * 0.70, s * 0.07, s * 0.035, hex(0xD8, 0xE1, 0xEE));
            // Steam waves
            for ox in [-0.13f32, 0.06f32] {
                let x = cx + s * ox;
                polyline(
                    rt,
                    &[(x, cy - s * 0.22), (x - s * 0.04, cy - s * 0.29), (x + s * 0.04, cy - s * 0.37), (x, cy - s * 0.45)],
                    s * 0.045,
                    solid(1.0, 1.0, 1.0, 0.72),
                );
            }
        }
        ElementArt::Smile => {
            let face = hex(0xFF, 0xD4, 0x3B);
            fill_circle(rt, cx, cy, s * 0.44, face);
            if let Some(b) = mk_brush(rt, hex(0xF2, 0xB9, 0x0D)) {
                rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx, y: cy }, radiusX: s * 0.44, radiusY: s * 0.44 }, &b, s * 0.03, None);
            }
            // Cheeks
            fill_circle(rt, cx - s * 0.24, cy + s * 0.08, s * 0.07, solid(1.0, 0.45, 0.45, 0.45));
            fill_circle(rt, cx + s * 0.24, cy + s * 0.08, s * 0.07, solid(1.0, 0.45, 0.45, 0.45));
            // Eyes
            fill_circle(rt, cx - s * 0.15, cy - s * 0.10, s * 0.06, hex(0x4A, 0x35, 0x1E));
            fill_circle(rt, cx + s * 0.15, cy - s * 0.10, s * 0.06, hex(0x4A, 0x35, 0x1E));
            // Smile arc
            let mut pts = Vec::new();
            for i in 0..=12 {
                let a = (25.0 + i as f32 * (130.0 / 12.0)).to_radians();
                pts.push((cx + a.cos() * s * 0.24, cy - s * 0.02 + a.sin() * s * 0.24));
            }
            polyline(rt, &pts, s * 0.06, hex(0x4A, 0x35, 0x1E));
        }
        ElementArt::Rocket => {
            let p = |dx: f32, dy: f32| (cx + dx * s, cy + dy * s);
            // Flame tail
            fill_circle(rt, cx, cy + s * 0.38, s * 0.11, hex(0xFF, 0x7A, 0x29));
            fill_circle(rt, cx, cy + s * 0.36, s * 0.06, hex(0xFF, 0xD2, 0x3F));
            // Fins
            polygon(rt, factory, &[p(-0.14, 0.08), p(-0.34, 0.28), p(-0.12, 0.26)], hex(0xFF, 0x5A, 0x66), None, 0.0);
            polygon(rt, factory, &[p(0.14, 0.08), p(0.34, 0.28), p(0.12, 0.26)], hex(0xFF, 0x5A, 0x66), None, 0.0);
            // Body
            bezier_shape(
                rt,
                factory,
                p(0.0, -0.42),
                &[
                    (p(0.24, -0.24), p(0.24, 0.10), p(0.16, 0.26)),
                    (p(0.05, 0.28), p(-0.05, 0.28), p(-0.16, 0.26)),
                    (p(-0.24, 0.10), p(-0.24, -0.24), p(0.0, -0.42)),
                ],
                hex(0xE8, 0xEE, 0xF7),
            );
            // Nose cap
            bezier_shape(
                rt,
                factory,
                p(0.0, -0.44),
                &[
                    (p(0.14, -0.32), p(0.20, -0.22), p(0.19, -0.18)),
                    (p(0.06, -0.20), p(-0.06, -0.20), p(-0.19, -0.18)),
                    (p(-0.20, -0.22), p(-0.14, -0.32), p(0.0, -0.44)),
                ],
                hex(0xFF, 0x5A, 0x66),
            );
            // Window
            fill_circle(rt, cx, cy - s * 0.02, s * 0.13, hex(0x4C, 0xC9, 0xF0));
            fill_circle(rt, cx - s * 0.03, cy - s * 0.05, s * 0.04, solid(1.0, 1.0, 1.0, 0.7));
        }
        ElementArt::Music => {
            // Twin colourful notes with slanted beam
            let purple = hex(0x8B, 0x5C, 0xF6);
            let pink = hex(0xEC, 0x48, 0x99);
            fill_round(rt, cx - s * 0.24, cy - s * 0.28, s * 0.08, s * 0.50, s * 0.02, purple);
            fill_round(rt, cx + s * 0.20, cy - s * 0.38, s * 0.08, s * 0.50, s * 0.02, pink);
            let p = |dx: f32, dy: f32| (cx + dx * s, cy + dy * s);
            polygon(rt, factory, &[p(-0.24, -0.30), p(0.28, -0.40), p(0.28, -0.25), p(-0.24, -0.15)], hex(0xB4, 0x6E, 0xF5), None, 0.0);
            fill_ellipse(rt, cx - s * 0.28, cy + s * 0.20, s * 0.15, s * 0.11, purple);
            fill_ellipse(rt, cx + s * 0.16, cy + s * 0.10, s * 0.15, s * 0.11, pink);
        }
        ElementArt::Clover => {
            let g1 = hex(0x2E, 0xC4, 0x7E);
            let g2 = hex(0x4E, 0xD9, 0x91);
            let positions = [(0.0, -0.19), (0.19, 0.0), (0.0, 0.19), (-0.19, 0.0)];
            for (i, (dx, dy)) in positions.iter().enumerate() {
                let px = cx + dx * s;
                let py = cy + dy * s;
                fill_circle(rt, px, py, s * 0.19, if i % 2 == 0 { g1 } else { g2 });
                fill_circle(rt, px - s * 0.03, py - s * 0.03, s * 0.09, solid(1.0, 1.0, 1.0, 0.18));
            }
            // Stem
            polyline(rt, &[(cx, cy + s * 0.05), (cx + s * 0.08, cy + s * 0.28), (cx + s * 0.22, cy + s * 0.42)], s * 0.06, g1);
        }
        _ => {}
    }
}