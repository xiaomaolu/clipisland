use crate::kubai_icons::{parse_svg_path, KubaiIcon, LayerRole, PathCmd};
use clipisland_core::model::{ClipboardItem, ItemType};
use std::cell::RefCell;
use std::collections::HashMap;
use windows::core::Interface;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN,
    D2D_POINT_2F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Factory, ID2D1PathGeometry, ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND,
    D2D1_LINE_JOIN_ROUND, D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE,
    D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};

/// Canonical stroke width in Kubai Icons' 24×24 coordinate space (~1.37 DIP at 16×16).
const KUBAI_STROKE_WIDTH: f32 = 2.05;

struct CompiledLayer {
    role: LayerRole,
    key: &'static str,
    geom: ID2D1PathGeometry,
}

struct CachedIcon {
    _factory: ID2D1Factory,
    layers: Vec<CompiledLayer>,
}

thread_local! {
    static ICON_CACHE: RefCell<HashMap<(usize, KubaiIcon), CachedIcon>> = RefCell::new(HashMap::new());
}

/// Releases cached Direct2D icon geometries associated with a specific `ID2D1Factory`
/// (call on secondary window teardown such as `WM_DESTROY` of Settings).
pub fn release_factory_cache(factory: &ID2D1Factory) {
    let key_ptr = factory.as_raw() as usize;
    ICON_CACHE.with(|cache| {
        cache.borrow_mut().retain(|(fptr, _), _| *fptr != key_ptr);
    });
}

/// Creates a shared Direct2D stroke style with smooth rounded caps & joins matching
/// Kubai Icons' Line style (`stroke-linecap="round"`, `stroke-linejoin="round"`).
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

unsafe fn compile_svg_path(factory: &ID2D1Factory, d: &str) -> Option<ID2D1PathGeometry> {
    let cmds = parse_svg_path(d).ok()?;
    let geom = factory.CreatePathGeometry().ok()?;
    let sink = geom.Open().ok()?;
    let mut figure_open = false;

    for cmd in cmds {
        match cmd {
            PathCmd::MoveTo(x, y) => {
                if figure_open {
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                }
                sink.BeginFigure(D2D_POINT_2F { x, y }, D2D1_FIGURE_BEGIN_FILLED);
                figure_open = true;
            }
            PathCmd::LineTo(x, y) => {
                if figure_open {
                    sink.AddLine(D2D_POINT_2F { x, y });
                }
            }
            PathCmd::CubicTo {
                c1x,
                c1y,
                c2x,
                c2y,
                x,
                y,
            } => {
                if figure_open {
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: D2D_POINT_2F { x: c1x, y: c1y },
                        point2: D2D_POINT_2F { x: c2x, y: c2y },
                        point3: D2D_POINT_2F { x, y },
                    });
                }
            }
            PathCmd::ArcTo {
                rx,
                ry,
                x_rot,
                large_arc,
                sweep,
                x,
                y,
            } => {
                if figure_open {
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: D2D_POINT_2F { x, y },
                        size: D2D_SIZE_F {
                            width: rx,
                            height: ry,
                        },
                        rotationAngle: x_rot,
                        sweepDirection: if sweep {
                            D2D1_SWEEP_DIRECTION_CLOCKWISE
                        } else {
                            D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
                        },
                        arcSize: if large_arc {
                            D2D1_ARC_SIZE_LARGE
                        } else {
                            D2D1_ARC_SIZE_SMALL
                        },
                    });
                }
            }
            PathCmd::Close => {
                if figure_open {
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    figure_open = false;
                }
            }
        }
    }

    if figure_open {
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
    }
    sink.Close().ok()?;
    Some(geom)
}

#[inline]
fn mul_matrix3x2(a: Matrix3x2, b: Matrix3x2) -> Matrix3x2 {
    Matrix3x2 {
        M11: a.M11 * b.M11 + a.M12 * b.M21,
        M12: a.M11 * b.M12 + a.M12 * b.M22,
        M21: a.M21 * b.M11 + a.M22 * b.M21,
        M22: a.M21 * b.M12 + a.M22 * b.M22,
        M31: a.M31 * b.M11 + a.M32 * b.M21 + b.M31,
        M32: a.M31 * b.M12 + a.M32 * b.M22 + b.M32,
    }
}

unsafe fn with_cached_layers<F>(rt: &ID2D1RenderTarget, icon: KubaiIcon, f: F)
where
    F: FnOnce(&[CompiledLayer]),
{
    let Some(factory) = rt.GetFactory().ok() else {
        return;
    };
    let fptr = factory.as_raw() as usize;
    ICON_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        let entry = map.entry((fptr, icon)).or_insert_with(|| {
            let mut layers = Vec::with_capacity(icon.layers().len());
            for layer in icon.layers() {
                if let Some(geom) = compile_svg_path(&factory, layer.path) {
                    layers.push(CompiledLayer {
                        role: layer.role,
                        key: layer.key,
                        geom,
                    });
                }
            }
            CachedIcon {
                _factory: factory.clone(),
                layers,
            }
        });
        f(&entry.layers);
    });
}

/// Renders an authentic Kubai Icons (`icons.kubai.design`) 24×24 Line icon at `(x, y)` scaled
/// to `size × size` DIPs via cached native Direct2D `ID2D1PathGeometry`.
pub unsafe fn draw_kubai_icon(
    rt: &ID2D1RenderTarget,
    icon: KubaiIcon,
    x: f32,
    y: f32,
    size: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
    fill_shells: bool,
) {
    let scale = size / 24.0;
    let mut prev = Matrix3x2::default();
    rt.GetTransform(&mut prev);
    let local = Matrix3x2 {
        M11: scale,
        M12: 0.0,
        M21: 0.0,
        M22: scale,
        M31: x,
        M32: y,
    };
    let combined = mul_matrix3x2(local, prev);
    rt.SetTransform(&combined);

    with_cached_layers(rt, icon, |layers| {
        for layer in layers {
            match layer.role {
                LayerRole::Solid => {
                    rt.FillGeometry(&layer.geom, brush, None);
                }
                LayerRole::Line => {
                    rt.DrawGeometry(&layer.geom, brush, KUBAI_STROKE_WIDTH, stroke);
                }
                LayerRole::Shell => {
                    if fill_shells {
                        rt.FillGeometry(&layer.geom, brush, None);
                    }
                    rt.DrawGeometry(&layer.geom, brush, KUBAI_STROKE_WIDTH, stroke);
                }
            }
        }
    });

    rt.SetTransform(&prev);
}

/// Draws a 16x16 ClipIsland signature brand mark based on Kubai Icons `clipboard`:
/// continuous superellipse board + luminous accent clasp + crisp content strokes.
pub unsafe fn draw_brand_mark(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    card_brush: &ID2D1SolidColorBrush,
    clasp_brush: &ID2D1SolidColorBrush,
    line_brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    draw_brand_mark_sized(rt, x, y, 16.0, card_brush, clasp_brush, line_brush, stroke);
}

/// Draws the ClipIsland signature Kubai `clipboard` brand mark at an arbitrary square `size`.
pub unsafe fn draw_brand_mark_sized(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    size: f32,
    card_brush: &ID2D1SolidColorBrush,
    clasp_brush: &ID2D1SolidColorBrush,
    line_brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    let scale = size / 24.0;
    let mut prev = Matrix3x2::default();
    rt.GetTransform(&mut prev);
    let local = Matrix3x2 {
        M11: scale,
        M12: 0.0,
        M21: 0.0,
        M22: scale,
        M31: x,
        M32: y,
    };
    let combined = mul_matrix3x2(local, prev);
    rt.SetTransform(&combined);

    with_cached_layers(rt, KubaiIcon::Clipboard, |layers| {
        for layer in layers {
            match layer.key {
                "clip" => {
                    rt.FillGeometry(&layer.geom, clasp_brush, None);
                    rt.DrawGeometry(&layer.geom, clasp_brush, KUBAI_STROKE_WIDTH * 0.85, stroke);
                }
                "l1" | "l2" => {
                    rt.DrawGeometry(&layer.geom, line_brush, KUBAI_STROKE_WIDTH, stroke);
                }
                _ => {
                    rt.DrawGeometry(&layer.geom, card_brush, KUBAI_STROKE_WIDTH, stroke);
                }
            }
        }
    });

    rt.SetTransform(&prev);
}

/// Draws a 16x16 Kubai `search` magnifying glass icon.
pub unsafe fn draw_search(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    draw_kubai_icon(rt, KubaiIcon::Search, x, y, 16.0, brush, stroke, false);
}

/// Draws a 16x16 Kubai `pause` or `play` icon.
pub unsafe fn draw_pause_or_play(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    paused: bool,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    let icon = if paused {
        KubaiIcon::Play
    } else {
        KubaiIcon::Pause
    };
    draw_kubai_icon(rt, icon, x, y, 16.0, brush, stroke, false);
}

/// Draws a 16x16 Kubai `list-checks` multi-select batch icon.
pub unsafe fn draw_batch(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    draw_kubai_icon(rt, KubaiIcon::ListChecks, x, y, 16.0, brush, stroke, false);
}

/// Draws a 16x16 Kubai `settings` icon.
pub unsafe fn draw_settings(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    draw_kubai_icon(rt, KubaiIcon::Settings, x, y, 16.0, brush, stroke, false);
}

/// Draws a 16x16 Kubai `chevron-up` collapse icon.
pub unsafe fn draw_chevron_up(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    draw_kubai_icon(rt, KubaiIcon::ChevronUp, x, y, 16.0, brush, stroke, false);
}

/// Draws a 16x16 Kubai `x` close/clear icon.
pub unsafe fn draw_close(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    draw_kubai_icon(rt, KubaiIcon::Close, x, y, 16.0, brush, stroke, false);
}

/// Draws a 16x16 Kubai `eye` preview icon.
pub unsafe fn draw_eye(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    draw_kubai_icon(rt, KubaiIcon::Eye, x, y, 16.0, brush, stroke, false);
}

/// Draws a 16x16 Kubai `pin` icon (solid head when active).
pub unsafe fn draw_pin(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    active: bool,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    draw_kubai_icon(rt, KubaiIcon::Pin, x, y, 16.0, brush, stroke, active);
}

/// Draws a 16x16 Kubai `star` favorite icon (solid when favorited).
pub unsafe fn draw_star(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    filled: bool,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    draw_kubai_icon(rt, KubaiIcon::Star, x, y, 16.0, brush, stroke, filled);
}

/// Draws a 16x16 Kubai `trash` delete icon.
pub unsafe fn draw_trash(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    draw_kubai_icon(rt, KubaiIcon::Trash, x, y, 16.0, brush, stroke, false);
}

/// Draws a 16x16 Kubai `zoom-out` or `zoom-in` icon for the image preview toolbar.
pub unsafe fn draw_zoom(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    zoom_in: bool,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    let icon = if zoom_in {
        KubaiIcon::ZoomIn
    } else {
        KubaiIcon::ZoomOut
    };
    draw_kubai_icon(rt, icon, x, y, 16.0, brush, stroke, false);
}

/// Draws a 16x16 Kubai `rotate-cw` icon for the image preview toolbar.
pub unsafe fn draw_rotate(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    draw_kubai_icon(rt, KubaiIcon::RotateCw, x, y, 16.0, brush, stroke, false);
}

/// Draws a 16x16 Kubai `bell` notification icon (filled when active).
pub unsafe fn draw_bell(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    active: bool,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    draw_kubai_icon(rt, KubaiIcon::Bell, x, y, 16.0, brush, stroke, active);
}

pub unsafe fn draw_inbox(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    active: bool,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    draw_kubai_icon(rt, KubaiIcon::Inbox, x, y, 16.0, brush, stroke, active);
}

pub unsafe fn draw_folder(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    draw_kubai_icon(rt, KubaiIcon::Folder, x, y, 16.0, brush, stroke, false);
}

/// Draws clean bare 16x16 Kubai Icons item type marks (ZERO background box, round caps/joins).
pub unsafe fn draw_item_bare_icon(
    rt: &ID2D1RenderTarget,
    item: &ClipboardItem,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    let icon = if item.sensitive {
        KubaiIcon::Lock
    } else {
        match item.item_type {
            ItemType::Image => KubaiIcon::Image,
            ItemType::Link => KubaiIcon::Link,
            ItemType::File => KubaiIcon::FileText,
            ItemType::Rich => KubaiIcon::Code,
            ItemType::Text => {
                let trimmed = item.preview.trim_start();
                if (trimmed.starts_with('{') || trimmed.starts_with('['))
                    && clipisland_core::smart::is_valid_json(trimmed)
                {
                    KubaiIcon::Braces
                } else {
                    KubaiIcon::AlignLeft
                }
            }
        }
    };
    draw_kubai_icon(rt, icon, x, y, 16.0, brush, stroke, false);
}
