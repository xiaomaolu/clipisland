use clipisland_core::model::{ClipboardItem, ItemType};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Factory, ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_CAP_STYLE_ROUND,
    D2D1_ELLIPSE, D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
};

/// Creates a shared Direct2D stroke style with smooth rounded caps & joins so every
/// 16px vector icon looks crisp and minimalist (no jagged miter corners).
pub fn create_round_stroke_style(factory: &ID2D1Factory) -> Option<ID2D1StrokeStyle> {
    let props = D2D1_STROKE_STYLE_PROPERTIES {
        startCap: D2D1_CAP_STYLE_ROUND,
        endCap: D2D1_CAP_STYLE_ROUND,
        dashCap: D2D1_CAP_STYLE_ROUND,
        lineJoin: D2D1_LINE_JOIN_ROUND,
        miterLimit: 1.0,
        ..Default::default()
    };
    unsafe { factory.CreateStrokeStyle(&props, None).ok() }
}

/// Draws a 16x16 ClipIsland signature brand mark inside the collapsed Dynamic Island pill:
/// crisp floating clipboard card + luminous accent top-clasp pill + minimal content strokes.
pub unsafe fn draw_brand_mark(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    card_brush: &ID2D1SolidColorBrush,
    clasp_brush: &ID2D1SolidColorBrush,
    line_brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    // Floating card body
    let body = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x + 2.0,
            top: y + 4.0,
            right: x + 14.0,
            bottom: y + 15.2,
        },
        radiusX: 2.6,
        radiusY: 2.6,
    };
    rt.DrawRoundedRectangle(&body, card_brush, 1.45, stroke);

    // Subtle content lines inside the card
    rt.DrawLine(
        D2D_POINT_2F { x: x + 5.0, y: y + 8.6 },
        D2D_POINT_2F { x: x + 11.0, y: y + 8.6 },
        line_brush,
        1.35,
        stroke,
    );
    rt.DrawLine(
        D2D_POINT_2F { x: x + 5.0, y: y + 11.6 },
        D2D_POINT_2F { x: x + 8.8, y: y + 11.6 },
        line_brush,
        1.35,
        stroke,
    );

    // Signature electric-blue Dynamic Island clasp capsule on top
    let clasp = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x + 4.4,
            top: y + 1.4,
            right: x + 11.6,
            bottom: y + 5.0,
        },
        radiusX: 1.8,
        radiusY: 1.8,
    };
    rt.FillRoundedRectangle(&clasp, clasp_brush);
}

/// Draws a 16x16 clipboard icon.
#[allow(dead_code)]
pub unsafe fn draw_clipboard(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    let body = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x + 2.0,
            top: y + 3.2,
            right: x + 13.5,
            bottom: y + 15.2,
        },
        radiusX: 2.2,
        radiusY: 2.2,
    };
    let clip = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x + 5.0,
            top: y + 1.4,
            right: x + 10.5,
            bottom: y + 4.4,
        },
        radiusX: 1.2,
        radiusY: 1.2,
    };
    rt.DrawRoundedRectangle(&body, brush, 1.45, stroke);
    rt.DrawRoundedRectangle(&clip, brush, 1.45, stroke);
}

/// Draws a 16x16 magnifying glass search icon.
pub unsafe fn draw_search(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    rt.DrawEllipse(
        &D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: x + 7.2, y: y + 7.2 },
            radiusX: 4.8,
            radiusY: 4.8,
        },
        brush,
        1.5,
        stroke,
    );
    rt.DrawLine(
        D2D_POINT_2F { x: x + 10.8, y: y + 10.8 },
        D2D_POINT_2F { x: x + 14.2, y: y + 14.2 },
        brush,
        1.6,
        stroke,
    );
}

/// Draws a 16x16 Pause or Play icon.
pub unsafe fn draw_pause_or_play(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    paused: bool,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    if paused {
        // Play triangle
        rt.DrawLine(D2D_POINT_2F { x: x + 5.0, y: y + 3.0 }, D2D_POINT_2F { x: x + 13.0, y: y + 8.0 }, brush, 1.55, stroke);
        rt.DrawLine(D2D_POINT_2F { x: x + 13.0, y: y + 8.0 }, D2D_POINT_2F { x: x + 5.0, y: y + 13.0 }, brush, 1.55, stroke);
        rt.DrawLine(D2D_POINT_2F { x: x + 5.0, y: y + 13.0 }, D2D_POINT_2F { x: x + 5.0, y: y + 3.0 }, brush, 1.55, stroke);
    } else {
        let left_bar = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F { left: x + 4.2, top: y + 3.0, right: x + 6.8, bottom: y + 13.0 },
            radiusX: 1.0,
            radiusY: 1.0,
        };
        let right_bar = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F { left: x + 9.2, top: y + 3.0, right: x + 11.8, bottom: y + 13.0 },
            radiusX: 1.0,
            radiusY: 1.0,
        };
        rt.DrawRoundedRectangle(&left_bar, brush, 1.4, stroke);
        rt.DrawRoundedRectangle(&right_bar, brush, 1.4, stroke);
    }
}

/// Draws a 16x16 multi-select checklist icon.
pub unsafe fn draw_batch(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    let box_rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: x + 2.5, top: y + 2.5, right: x + 13.5, bottom: y + 13.5 },
        radiusX: 2.5,
        radiusY: 2.5,
    };
    rt.DrawRoundedRectangle(&box_rr, brush, 1.45, stroke);
    rt.DrawLine(D2D_POINT_2F { x: x + 5.2, y: y + 8.2 }, D2D_POINT_2F { x: x + 7.2, y: y + 10.2 }, brush, 1.5, stroke);
    rt.DrawLine(D2D_POINT_2F { x: x + 7.2, y: y + 10.2 }, D2D_POINT_2F { x: x + 11.0, y: y + 6.0 }, brush, 1.5, stroke);
}

/// Draws a 16x16 minimalist Settings sliders icon (crisper than jagged gear teeth at 16px).
pub unsafe fn draw_settings(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    // Top slider
    rt.DrawLine(D2D_POINT_2F { x: x + 2.2, y: y + 5.0 }, D2D_POINT_2F { x: x + 5.0, y: y + 5.0 }, brush, 1.45, stroke);
    rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: x + 7.2, y: y + 5.0 }, radiusX: 2.0, radiusY: 2.0 }, brush, 1.45, stroke);
    rt.DrawLine(D2D_POINT_2F { x: x + 9.4, y: y + 5.0 }, D2D_POINT_2F { x: x + 13.8, y: y + 5.0 }, brush, 1.45, stroke);
    // Bottom slider
    rt.DrawLine(D2D_POINT_2F { x: x + 2.2, y: y + 11.0 }, D2D_POINT_2F { x: x + 8.0, y: y + 11.0 }, brush, 1.45, stroke);
    rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: x + 10.2, y: y + 11.0 }, radiusX: 2.0, radiusY: 2.0 }, brush, 1.45, stroke);
    rt.DrawLine(D2D_POINT_2F { x: x + 12.4, y: y + 11.0 }, D2D_POINT_2F { x: x + 13.8, y: y + 11.0 }, brush, 1.45, stroke);
}

/// Draws a 16x16 chevron-up collapse icon.
pub unsafe fn draw_chevron_up(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    rt.DrawLine(D2D_POINT_2F { x: x + 4.0, y: y + 10.0 }, D2D_POINT_2F { x: x + 8.0, y: y + 6.0 }, brush, 1.55, stroke);
    rt.DrawLine(D2D_POINT_2F { x: x + 8.0, y: y + 6.0 }, D2D_POINT_2F { x: x + 12.0, y: y + 10.0 }, brush, 1.55, stroke);
}

/// Draws a 16x16 close (X) icon.
pub unsafe fn draw_close(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    rt.DrawLine(D2D_POINT_2F { x: x + 4.2, y: y + 4.2 }, D2D_POINT_2F { x: x + 11.8, y: y + 11.8 }, brush, 1.55, stroke);
    rt.DrawLine(D2D_POINT_2F { x: x + 11.8, y: y + 4.2 }, D2D_POINT_2F { x: x + 4.2, y: y + 11.8 }, brush, 1.55, stroke);
}

/// Draws a 16x16 eye preview icon.
pub unsafe fn draw_eye(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    rt.DrawEllipse(
        &D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: x + 8.0, y: y + 8.0 },
            radiusX: 6.0,
            radiusY: 3.6,
        },
        brush,
        1.45,
        stroke,
    );
    rt.FillEllipse(
        &D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: x + 8.0, y: y + 8.0 },
            radiusX: 1.9,
            radiusY: 1.9,
        },
        brush,
    );
}

/// Draws a 16x16 pin icon (filled head when active).
pub unsafe fn draw_pin(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    active: bool,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    let head = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: x + 4.8, top: y + 2.4, right: x + 11.2, bottom: y + 8.8 },
        radiusX: 2.0,
        radiusY: 2.0,
    };
    if active {
        rt.FillRoundedRectangle(&head, brush);
    } else {
        rt.DrawRoundedRectangle(&head, brush, 1.45, stroke);
    }
    rt.DrawLine(D2D_POINT_2F { x: x + 3.6, y: y + 9.2 }, D2D_POINT_2F { x: x + 12.4, y: y + 9.2 }, brush, 1.45, stroke);
    rt.DrawLine(D2D_POINT_2F { x: x + 8.0, y: y + 9.2 }, D2D_POINT_2F { x: x + 8.0, y: y + 14.0 }, brush, 1.5, stroke);
}

/// Draws a 16x16 minimalist star/diamond favorite icon.
pub unsafe fn draw_star(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    filled: bool,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    let pts = [
        D2D_POINT_2F { x: x + 8.0, y: y + 2.2 },
        D2D_POINT_2F { x: x + 9.8, y: y + 6.0 },
        D2D_POINT_2F { x: x + 13.8, y: y + 6.5 },
        D2D_POINT_2F { x: x + 10.9, y: y + 9.3 },
        D2D_POINT_2F { x: x + 11.6, y: y + 13.4 },
        D2D_POINT_2F { x: x + 8.0, y: y + 11.4 },
        D2D_POINT_2F { x: x + 4.4, y: y + 13.4 },
        D2D_POINT_2F { x: x + 5.1, y: y + 9.3 },
        D2D_POINT_2F { x: x + 2.2, y: y + 6.5 },
        D2D_POINT_2F { x: x + 6.2, y: y + 6.0 },
    ];
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        rt.DrawLine(a, b, brush, 1.35, stroke);
    }
    if filled {
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: x + 8.0, y: y + 8.3 },
                radiusX: 2.6,
                radiusY: 2.6,
            },
            brush,
        );
    }
}

/// Draws a 16x16 trash delete icon.
pub unsafe fn draw_trash(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    rt.DrawLine(D2D_POINT_2F { x: x + 3.0, y: y + 4.4 }, D2D_POINT_2F { x: x + 13.0, y: y + 4.4 }, brush, 1.45, stroke);
    rt.DrawLine(D2D_POINT_2F { x: x + 6.2, y: y + 2.4 }, D2D_POINT_2F { x: x + 9.8, y: y + 2.4 }, brush, 1.45, stroke);
    let bin = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: x + 4.2, top: y + 4.4, right: x + 11.8, bottom: y + 13.6 },
        radiusX: 1.5,
        radiusY: 1.5,
    };
    rt.DrawRoundedRectangle(&bin, brush, 1.45, stroke);
    rt.DrawLine(D2D_POINT_2F { x: x + 6.8, y: y + 7.2 }, D2D_POINT_2F { x: x + 6.8, y: y + 11.0 }, brush, 1.3, stroke);
    rt.DrawLine(D2D_POINT_2F { x: x + 9.2, y: y + 7.2 }, D2D_POINT_2F { x: x + 9.2, y: y + 11.0 }, brush, 1.3, stroke);
}

/// Draws a 16x16 zoom-out, zoom-in, or rotate icon for the image preview toolbar.
pub unsafe fn draw_zoom(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    zoom_in: bool,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    rt.DrawLine(D2D_POINT_2F { x: x + 4.2, y: y + 8.0 }, D2D_POINT_2F { x: x + 11.8, y: y + 8.0 }, brush, 1.55, stroke);
    if zoom_in {
        rt.DrawLine(D2D_POINT_2F { x: x + 8.0, y: y + 4.2 }, D2D_POINT_2F { x: x + 8.0, y: y + 11.8 }, brush, 1.55, stroke);
    }
}

pub unsafe fn draw_rotate(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    rt.DrawEllipse(
        &D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: x + 8.0, y: y + 8.2 },
            radiusX: 4.6,
            radiusY: 4.6,
        },
        brush,
        1.45,
        stroke,
    );
    rt.DrawLine(D2D_POINT_2F { x: x + 10.8, y: y + 2.6 }, D2D_POINT_2F { x: x + 12.6, y: y + 5.6 }, brush, 1.5, stroke);
    rt.DrawLine(D2D_POINT_2F { x: x + 12.6, y: y + 5.6 }, D2D_POINT_2F { x: x + 9.4, y: y + 5.8 }, brush, 1.5, stroke);
}

/// Draws clean bare 16x16 item type icons (ZERO background box, round caps/joins).
pub unsafe fn draw_item_bare_icon(
    rt: &ID2D1RenderTarget,
    item: &ClipboardItem,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    if item.sensitive {
        let lock_body = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: x + 2.5,
                top: y + 7.2,
                right: x + 13.5,
                bottom: y + 14.4,
            },
            radiusX: 2.2,
            radiusY: 2.2,
        };
        rt.DrawRoundedRectangle(&lock_body, brush, 1.5, stroke);
        rt.DrawLine(D2D_POINT_2F { x: x + 5.2, y: y + 7.2 }, D2D_POINT_2F { x: x + 5.2, y: y + 4.4 }, brush, 1.5, stroke);
        rt.DrawLine(D2D_POINT_2F { x: x + 10.8, y: y + 7.2 }, D2D_POINT_2F { x: x + 10.8, y: y + 4.4 }, brush, 1.5, stroke);
        rt.DrawLine(D2D_POINT_2F { x: x + 5.2, y: y + 4.4 }, D2D_POINT_2F { x: x + 10.8, y: y + 4.4 }, brush, 1.5, stroke);
        return;
    }

    match item.item_type {
        ItemType::Image => {
            let frame = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x + 1.8,
                    top: y + 2.6,
                    right: x + 14.2,
                    bottom: y + 13.4,
                },
                radiusX: 2.4,
                radiusY: 2.4,
            };
            rt.DrawRoundedRectangle(&frame, brush, 1.45, stroke);
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: x + 5.4, y: y + 6.0 },
                    radiusX: 1.15,
                    radiusY: 1.15,
                },
                brush,
            );
            rt.DrawLine(D2D_POINT_2F { x: x + 3.2, y: y + 12.2 }, D2D_POINT_2F { x: x + 9.2, y: y + 7.6 }, brush, 1.4, stroke);
            rt.DrawLine(D2D_POINT_2F { x: x + 9.2, y: y + 7.6 }, D2D_POINT_2F { x: x + 13.2, y: y + 11.4 }, brush, 1.4, stroke);
        }
        ItemType::Link => {
            let r1 = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: x + 1.4, top: y + 5.4, right: x + 9.4, bottom: y + 10.8 },
                radiusX: 2.7,
                radiusY: 2.7,
            };
            let r2 = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: x + 6.6, top: y + 5.4, right: x + 14.6, bottom: y + 10.8 },
                radiusX: 2.7,
                radiusY: 2.7,
            };
            rt.DrawRoundedRectangle(&r1, brush, 1.45, stroke);
            rt.DrawRoundedRectangle(&r2, brush, 1.45, stroke);
        }
        ItemType::File => {
            let doc = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: x + 2.8, top: y + 1.8, right: x + 13.2, bottom: y + 14.2 },
                radiusX: 2.2,
                radiusY: 2.2,
            };
            rt.DrawRoundedRectangle(&doc, brush, 1.45, stroke);
            rt.DrawLine(D2D_POINT_2F { x: x + 8.8, y: y + 2.0 }, D2D_POINT_2F { x: x + 13.0, y: y + 6.2 }, brush, 1.4, stroke);
        }
        ItemType::Rich => {
            // Crisp `< >` code brackets
            rt.DrawLine(D2D_POINT_2F { x: x + 6.0, y: y + 4.4 }, D2D_POINT_2F { x: x + 2.4, y: y + 8.0 }, brush, 1.5, stroke);
            rt.DrawLine(D2D_POINT_2F { x: x + 2.4, y: y + 8.0 }, D2D_POINT_2F { x: x + 6.0, y: y + 11.6 }, brush, 1.5, stroke);
            rt.DrawLine(D2D_POINT_2F { x: x + 10.0, y: y + 4.4 }, D2D_POINT_2F { x: x + 13.6, y: y + 8.0 }, brush, 1.5, stroke);
            rt.DrawLine(D2D_POINT_2F { x: x + 13.6, y: y + 8.0 }, D2D_POINT_2F { x: x + 10.0, y: y + 11.6 }, brush, 1.5, stroke);
        }
        ItemType::Text => {
            rt.DrawLine(D2D_POINT_2F { x: x + 2.4, y: y + 4.2 }, D2D_POINT_2F { x: x + 13.6, y: y + 4.2 }, brush, 1.5, stroke);
            rt.DrawLine(D2D_POINT_2F { x: x + 2.4, y: y + 8.0 }, D2D_POINT_2F { x: x + 13.6, y: y + 8.0 }, brush, 1.5, stroke);
            rt.DrawLine(D2D_POINT_2F { x: x + 2.4, y: y + 11.8 }, D2D_POINT_2F { x: x + 9.6, y: y + 11.8 }, brush, 1.5, stroke);
        }
    }
}
