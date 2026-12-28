//! Shared Direct2D card content renderer for desktop cards and the settings live preview.
//!
//! Draws background, border, title header and module body at `(ox, oy)` using `cfg.width` and
//! `cfg.height`. Desktop cards and the settings detail preview call the exact same function,
//! guaranteeing pixel-consistent WYSIWYG. Typography uses `ThemePalette` / `TypographyContext`.

use crate::platform_win::element_art::draw_element_art;
use crate::platform_win::{net_monitor, sys_monitor, weather_monitor};
use crate::platform_win::typography::TypographyContext;
use clipisland_core::widgets::{
    format_data_size, format_speed_rate, hex_to_rgba, network_content_top, network_section_weights,
    DesktopWidgetConfig, LatencyDisplay, LossDisplay, TrafficMode, WidgetKind, NET_SECTION_CHART,
    NET_SECTION_INFO, NET_SECTION_LATENCY, NET_SECTION_LOSS, NET_SECTION_SPEED,
    NET_SECTION_TRAFFIC, NETWORK_BOTTOM_MARGIN, NETWORK_SECTION_GAP,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Factory, ID2D1RenderTarget, ID2D1SolidColorBrush, D2D1_CAP_STYLE_ROUND,
    D2D1_DASH_STYLE_DOT, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};

#[derive(Debug, Clone, Default)]
pub struct CardLiveData {
    pub down_bps: f64,
    pub up_bps: f64,
    /// Download volume for the current traffic window.
    pub traffic_rx: u64,
    /// Upload volume for the current traffic window.
    pub traffic_tx: u64,
    pub has_sample: bool,
    pub sampled_at_ms: i64,
    /// Time-window filtered points `(rel_secs, down_bps, up_bps)`.
    pub window_points: Vec<(f64, f32, f32)>,
    /// Adapter identity + latency / packet-loss history for the selected scope.
    pub probe: net_monitor::ProbeLive,
    /// Live CPU / RAM / disk / uptime telemetry snapshot (for SystemMonitor cards).
    pub sys: sys_monitor::SystemSnapshot,
    /// Live weather snapshot (for Weather cards).
    pub weather: weather_monitor::WeatherSnapshot,
}

/// Builds live data for a card from the shared network/system/weather caches.
pub fn live_data_for(cfg: &DesktopWidgetConfig) -> CardLiveData {
    match cfg.kind {
        WidgetKind::Network => {
            let st = net_monitor::scope_stats(cfg.net_if_index);
            CardLiveData {
                down_bps: st.rx_bps,
                up_bps: st.tx_bps,
                traffic_rx: st.traffic_rx,
                traffic_tx: st.traffic_tx,
                has_sample: st.has_sample,
                sampled_at_ms: st.sampled_at_ms,
                window_points: net_monitor::sparkline_window(cfg.net_if_index, cfg.chart_window_secs),
                probe: net_monitor::probe_live(cfg.net_if_index, cfg.chart_window_secs),
                ..Default::default()
            }
        }
        WidgetKind::SystemMonitor => CardLiveData {
            sys: sys_monitor::snapshot(),
            ..Default::default()
        },
        WidgetKind::Weather => CardLiveData {
            weather: weather_monitor::snapshot(&cfg.weather_city, HWND::default()),
            ..Default::default()
        },
        WidgetKind::Text | WidgetKind::StickyNote => CardLiveData::default(),
    }
}

/// Builds the preview fallback (when selected adapter has not reported a sample yet, use scope 0).
pub fn live_data_for_preview(cfg: &DesktopWidgetConfig) -> CardLiveData {
    let mut live = live_data_for(cfg);
    if cfg.kind.is_network() && cfg.net_if_index != 0 && !live.has_sample {
        let auto_cfg = DesktopWidgetConfig { net_if_index: 0, ..cfg.clone() };
        let auto = live_data_for(&auto_cfg);
        if auto.has_sample {
            live.down_bps = auto.down_bps;
            live.up_bps = auto.up_bps;
            live.has_sample = true;
            live.sampled_at_ms = auto.sampled_at_ms;
            live.window_points = auto.window_points;
        }
    }
    live
}

pub fn split_number_unit(text: &str) -> (String, String) {
    match text.rfind(' ') {
        Some(idx) => (text[..idx].to_string(), text[idx + 1..].to_string()),
        None => (text.to_string(), String::new()),
    }
}

pub fn chart_window_label(secs: u32) -> String {
    match secs {
        0..=59 => format!("{secs}秒"),
        60..=3599 => {
            let m = secs / 60;
            format!("{m}分钟")
        }
        _ => {
            let h = secs / 3600;
            format!("{h}小时")
        }
    }
}

pub fn chart_left_axis_label(secs: u32) -> String {
    format!("-{}", chart_window_label(secs))
}

pub fn cycle_short_label(hours: i64) -> String {
    let h = hours.clamp(1, 168);
    if h == 24 { "24小时".to_string() } else if h == 168 { "7天".to_string() } else if h % 24 == 0 && h >= 48 { format!("{}天", h / 24) } else { format!("{h}小时") }
}

pub fn traffic_mode_badge(cfg: &DesktopWidgetConfig) -> String {
    match cfg.traffic_mode {
        TrafficMode::Cycle => format!("周期·{}", cycle_short_label(cfg.cycle_hours)),
        TrafficMode::Continuous => "一直累计".to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardLayoutPlan {
    pub content_left: f32,
    pub content_right: f32,
    pub speed_rect: Option<(f32, f32, f32, f32)>,
    pub chart_rect: Option<(f32, f32, f32, f32)>,
    pub traffic_rect: Option<(f32, f32, f32, f32)>,
    pub info_rect: Option<(f32, f32, f32, f32)>,
    pub latency_rect: Option<(f32, f32, f32, f32)>,
    pub loss_rect: Option<(f32, f32, f32, f32)>,
}

/// Pure layout computation shared by card rendering and layout tests.
/// Returns card-local coordinates (`0..card_w`, `0..card_h`). Sections are stacked in fixed
/// order using the weights from [`network_section_weights`]; the header band reserved by
/// [`network_content_top`] guarantees the title never overlaps the first section labels.
pub fn compute_layout(cfg: &DesktopWidgetConfig) -> CardLayoutPlan {
    let card_w = cfg.width as f32;
    let card_h = cfg.height as f32;
    let pad = (24.0f32.min(card_w * 0.12)).max(12.0);
    let l = pad;
    let r = card_w - pad;
    let content_top = network_content_top(cfg);
    let weights = network_section_weights(cfg);
    let n = weights.len();
    let avail = (card_h - NETWORK_BOTTOM_MARGIN - content_top).max(40.0);
    let ideal_sum: f32 = weights.iter().map(|(_, w)| *w).sum::<f32>()
        + (n.saturating_sub(1)) as f32 * NETWORK_SECTION_GAP;
    let scale = if ideal_sum > 0.0 { (avail / ideal_sum).min(1.35).max(0.30) } else { 1.0 };
    let gap = (NETWORK_SECTION_GAP * scale).max(3.0);

    let mut y = content_top;
    let mut speed_rect = None;
    let mut chart_rect = None;
    let mut traffic_rect = None;
    let mut info_rect = None;
    let mut latency_rect = None;
    let mut loss_rect = None;
    for (kind_id, w) in &weights {
        let sh = (w * scale).max(24.0);
        match *kind_id {
            NET_SECTION_SPEED => speed_rect = Some((l, y, r, y + sh)),
            NET_SECTION_CHART => chart_rect = Some((l, y, r, y + sh)),
            NET_SECTION_TRAFFIC => traffic_rect = Some((l, y, r, y + sh)),
            NET_SECTION_INFO => info_rect = Some((l, y, r, y + sh)),
            NET_SECTION_LATENCY => latency_rect = Some((l, y, r, y + sh)),
            NET_SECTION_LOSS => loss_rect = Some((l, y, r, y + sh)),
            _ => {}
        }
        y += sh + gap;
    }

    CardLayoutPlan {
        content_left: l,
        content_right: r,
        speed_rect,
        chart_rect,
        traffic_rect,
        info_rect,
        latency_rect,
        loss_rect,
    }
}

/// Monotone Cubic Hermite Spline (Fritsch-Carlson PCHIP): passes through every input anchor
/// point, stays strictly bounded between adjacent samples (zero overshoot / flat-clip ringing),
/// and never produces NaN.
pub fn catmull_rom_smooth(points: &[(f32, f32)], subdivisions: usize) -> Vec<(f32, f32)> {
    let n = points.len();
    if n < 2 {
        return points.to_vec();
    }
    let sub = subdivisions.max(1);
    let mut dx = vec![0.0f32; n - 1];
    let mut slope = vec![0.0f32; n - 1];
    for i in 0..(n - 1) {
        let h = (points[i + 1].0 - points[i].0).max(1e-4);
        dx[i] = h;
        slope[i] = (points[i + 1].1 - points[i].1) / h;
    }

    let mut tangents = vec![0.0f32; n];
    tangents[0] = slope[0];
    tangents[n - 1] = slope[n - 2];
    for i in 1..(n - 1) {
        if slope[i - 1] * slope[i] <= 0.0 {
            // Local extremum: zero slope guarantees zero overshoot!
            tangents[i] = 0.0;
        } else {
            let w1 = 2.0 * dx[i] + dx[i - 1];
            let w2 = dx[i] + 2.0 * dx[i - 1];
            tangents[i] = (w1 + w2) / (w1 / slope[i - 1] + w2 / slope[i]);
        }
    }
    // Fritsch-Carlson monotonicity clamp on tangent magnitudes
    for i in 0..(n - 1) {
        if slope[i].abs() < 1e-6 {
            tangents[i] = 0.0;
            tangents[i + 1] = 0.0;
        } else {
            let alpha = tangents[i] / slope[i];
            let beta = tangents[i + 1] / slope[i];
            let mag = alpha * alpha + beta * beta;
            if mag > 9.0 {
                let tau = 3.0 / mag.sqrt();
                tangents[i] = tau * alpha * slope[i];
                tangents[i + 1] = tau * beta * slope[i];
            }
        }
    }

    let mut out = Vec::with_capacity((n - 1) * sub + 1);
    out.push(points[0]);
    for i in 0..(n - 1) {
        let (x0, y0) = points[i];
        let (x1, y1) = points[i + 1];
        let h = x1 - x0;
        let m0 = tangents[i];
        let m1 = tangents[i + 1];
        for s in 1..=sub {
            let t = s as f32 / sub as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;
            let x = x0 + h * t;
            let y = h00 * y0 + h10 * h * m0 + h01 * y1 + h11 * h * m1;
            out.push((x, if y.is_finite() { y } else { y0 }));
        }
    }
    out
}

fn solid(c: [f32; 4]) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c[0], g: c[1], b: c[2], a: c[3] }
}

fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: l, top: t, right: r, bottom: b }
}

fn pt(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

fn rgb_from_rgba(c: [f32; 4], alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c[0], g: c[1], b: c[2], a: (alpha).clamp(0.0, 1.0) }
}

unsafe fn mk_brush(rt: &ID2D1RenderTarget, rgba: [f32; 4]) -> Option<ID2D1SolidColorBrush> {
    rt.CreateSolidColorBrush(&solid(rgba), None).ok()
}

unsafe fn fill_rr(rt: &ID2D1RenderTarget, r: D2D_RECT_F, rad: f32, brush: &ID2D1SolidColorBrush) {
    rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: rad, radiusY: rad }, brush);
}

unsafe fn draw_text(
    rt: &ID2D1RenderTarget,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
    align: i32, // 0 left, 1 right, 2 center
) {
    match align {
        1 => {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
        }
        2 => {
            let _ = fmt.SetTextAlignment(windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_CENTER);
        }
        _ => {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        }
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    rt.DrawText(&wide, fmt, &rect, brush, windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
}

unsafe fn draw_value_unit(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    num_text: &str,
    unit_text: &str,
    num_size: f32,
    unit_size: f32,
    x: f32,
    y: f32,
    bottom: f32,
    num_brush: &ID2D1SolidColorBrush,
    unit_brush: &ID2D1SolidColorBrush,
) {
    if let Ok(nf) = typo.create_mono_format(num_size) {
        let _ = nf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = nf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        draw_text(rt, &nf, num_text, rect(x, y, x + 200.0, bottom), num_brush, 0);
    }
    let unit_x = x + num_text.chars().count() as f32 * num_size * 0.62 + 6.0;
    if let Ok(uf) = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, unit_size) {
        let _ = uf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = uf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        draw_text(rt, &uf, unit_text, rect(unit_x, y + (num_size - unit_size) * 0.85, unit_x + 100.0, bottom), unit_brush, 0);
    }
}

fn upload_curve_color(opacity: f32) -> [f32; 4] {
    [0.36, 0.68, 1.0, opacity.clamp(0.0, 1.0)]
}

const CURVE_PEAK_ROW_H: f32 = 17.0;
const CURVE_AXIS_H: f32 = 14.0;

unsafe fn draw_curve_fill(
    rt: &ID2D1RenderTarget,
    factory: &ID2D1Factory,
    smooth: &[(f32, f32)],
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    color: [f32; 4],
    alpha_top: f32,
) {
    if smooth.len() < 2 {
        return;
    }
    let Ok(area_geom) = factory.CreatePathGeometry() else { return };
    let stops = [
        D2D1_GRADIENT_STOP { position: 0.0, color: rgb_from_rgba(color, alpha_top) },
        D2D1_GRADIENT_STOP { position: 1.0, color: rgb_from_rgba(color, 0.0) },
    ];
    let Ok(collection) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
    let Ok(sink) = area_geom.Open() else { return };
    let first = smooth[0];
    sink.BeginFigure(pt(first.0.clamp(left, right), bottom - 1.0), D2D1_FIGURE_BEGIN_FILLED);
    let poly: Vec<D2D_POINT_2F> = smooth.iter().map(|&(x, y)| pt(x.clamp(left, right), y.clamp(top, bottom))).collect();
    sink.AddLines(&poly);
    let last_x = smooth.last().map(|p| p.0).unwrap_or(first.0).clamp(left, right);
    sink.AddLines(&[pt(last_x, bottom - 1.0)]);
    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    if sink.Close().is_ok() {
        let gprops = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: pt(0.0, top), endPoint: pt(0.0, bottom) };
        if let Ok(gb) = rt.CreateLinearGradientBrush(&gprops, None, &collection) {
            let _ = rt.FillGeometry(&area_geom, &gb, None);
        }
    }
}

unsafe fn draw_curve_stroke(
    rt: &ID2D1RenderTarget,
    factory: &ID2D1Factory,
    smooth: &[(f32, f32)],
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    color: [f32; 4],
    width: f32,
) {
    if smooth.len() < 2 {
        return;
    }
    let Ok(line_geom) = factory.CreatePathGeometry() else { return };
    let Ok(sink) = line_geom.Open() else { return };
    let first = smooth[0];
    sink.BeginFigure(pt(first.0.clamp(left, right), first.1.clamp(top, bottom)), D2D1_FIGURE_BEGIN_HOLLOW);
    let poly: Vec<D2D_POINT_2F> = smooth[1..].iter().map(|&(x, y)| pt(x.clamp(left, right), y.clamp(top, bottom))).collect();
    sink.AddLines(&poly);
    sink.EndFigure(D2D1_FIGURE_END_OPEN);
    if sink.Close().is_ok() {
        let round_stroke = factory
            .CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    ..Default::default()
                },
                None,
            )
            .ok();
        if let Some(b_line) = mk_brush(rt, color) {
            let _ = rt.DrawGeometry(&line_geom, &b_line, width, round_stroke.as_ref());
        }
    }
}

fn nice_speed_ceiling(raw_peak: f64) -> f64 {
    let min_floor = 64.0 * 1024.0;
    let v = (raw_peak * 1.18).max(min_floor);
    let steps = [
        64.0 * 1024.0,
        128.0 * 1024.0,
        256.0 * 1024.0,
        512.0 * 1024.0,
        1024.0 * 1024.0,
        2.0 * 1024.0 * 1024.0,
        5.0 * 1024.0 * 1024.0,
        10.0 * 1024.0 * 1024.0,
        20.0 * 1024.0 * 1024.0,
        50.0 * 1024.0 * 1024.0,
        100.0 * 1024.0 * 1024.0,
        250.0 * 1024.0 * 1024.0,
    ];
    for s in steps {
        if v <= s {
            return s;
        }
    }
    v
}

/// Draws the speed history chart: coloured peak header (also a legend), download + upload
/// overshoot-free monotone smooth curves, perceptual vertical scaling, subtle dashed reference
/// lines, soft vertical gradient fill, refined endpoint dots, and clean time axis.
unsafe fn draw_curve_panel(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    live: &CardLiveData,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    accent: [f32; 4],
    text_col: [f32; 4],
    title_col: [f32; 4],
) {
    let _ = text_col;
    let opacity = cfg.opacity.clamp(0.0, 1.0);
    let up_col = upload_curve_color(opacity);
    let w = (r - l).max(10.0);
    let pts_raw = &live.window_points;
    let max_down = pts_raw.iter().map(|(_, d, _)| (*d as f64).max(0.0)).fold(0.0f64, f64::max);
    let max_up = pts_raw.iter().map(|(_, _, u)| (*u as f64).max(0.0)).fold(0.0f64, f64::max);

    // Peak header row with crisp color legend dots
    let header_fs = 10.0f32;
    if let Ok(hf) = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, header_fs) {
        let _ = hf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = hf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let mid = l + w * 0.5;
        let peak_down = if pts_raw.is_empty() { "—".to_string() } else { format_speed_rate(max_down, cfg.speed_unit) };
        let peak_up = if pts_raw.is_empty() { "—".to_string() } else { format_speed_rate(max_up, cfg.speed_unit) };
        if let Some(b_d) = mk_brush(rt, accent) {
            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(l + 3.0, t + 6.5), radiusX: 2.5, radiusY: 2.5 }, &b_d);
            draw_text(rt, &hf, &format!("↓ 峰值 {peak_down}"), rect(l + 9.0, t, mid - 4.0, t + header_fs * 1.6), &b_d, 0);
        }
        if let Some(b_u) = mk_brush(rt, up_col) {
            draw_text(rt, &hf, &format!("↑ 峰值 {peak_up}"), rect(mid + 4.0, t, r, t + header_fs * 1.6), &b_u, 1);
        }
    }

    let panel_t = t + CURVE_PEAK_ROW_H;
    let panel_b = (b - 2.0).max(panel_t + 26.0);
    let axis_h = CURVE_AXIS_H.min((panel_b - panel_t) * 0.30).max(11.0);
    let plot_t = panel_t + 7.0;
    let plot_b = (panel_b - axis_h - 1.0).max(plot_t + 8.0);
    let plot_l = l + 6.0;
    let plot_r = r - 6.0;
    let plot_w = (plot_r - plot_l).max(8.0);
    let plot_h = (plot_b - plot_t).max(8.0);

    if let Some(b_bg) = mk_brush(rt, [1.0, 1.0, 1.0, 0.042 * opacity]) {
        fill_rr(rt, rect(l, panel_t, r, panel_b), 7.0, &b_bg);
    }
    if let Some(b_bd) = mk_brush(rt, [1.0, 1.0, 1.0, 0.055 * opacity]) {
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: rect(l, panel_t, r, panel_b), radiusX: 7.0, radiusY: 7.0 },
            &b_bd,
            0.8,
            None,
        );
    }
    if let Ok(factory) = rt.GetFactory() {
        let dash = factory
            .CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    dashStyle: D2D1_DASH_STYLE_DOT,
                    ..Default::default()
                },
                None,
            )
            .ok();
        if let Some(b_grid) = mk_brush(rt, [1.0, 1.0, 1.0, 0.09 * opacity]) {
            for frac in [0.33f32, 0.67] {
                let gy = plot_t + plot_h * frac;
                rt.DrawLine(pt(plot_l, gy), pt(plot_r, gy), &b_grid, 0.9, dash.as_ref());
            }
        }
    }

    let max_v = nice_speed_ceiling(max_down.max(max_up));
    let win = cfg.chart_window_secs.max(1) as f64;
    // Perceptual gamma compression (0.76) keeps moderate speeds legible even after big spikes.
    let map_y = |bps: f32| -> f32 {
        let norm = ((bps.max(0.0) as f64) / max_v).clamp(0.0, 1.0) as f32;
        let curved = norm.powf(0.76);
        plot_b - curved * (plot_h - 2.0) - 1.0
    };

    let mut samples: Vec<(f32, f32, f32)> = Vec::new();
    for &(rel, d, u) in pts_raw {
        let x = plot_l + ((rel / win).clamp(0.0, 1.0) as f32) * plot_w;
        let yd = map_y(d);
        let yu = map_y(u);
        if let Some(last) = samples.last_mut() {
            if x - last.0 < 2.2 {
                last.1 = last.1.min(yd);
                last.2 = last.2.min(yu);
                continue;
            }
        }
        samples.push((x, yd, yu));
    }
    let down_pts: Vec<(f32, f32)> = samples.iter().map(|&(x, yd, _)| (x, yd)).collect();
    let up_pts: Vec<(f32, f32)> = samples.iter().map(|&(x, _, yu)| (x, yu)).collect();

    if let Ok(factory) = rt.GetFactory() {
        if up_pts.len() >= 2 {
            let smooth_u = catmull_rom_smooth(&up_pts, 6);
            draw_curve_fill(rt, &factory, &smooth_u, plot_l, plot_t, plot_r, plot_b, up_col, 0.14 * opacity);
            draw_curve_stroke(rt, &factory, &smooth_u, plot_l, plot_t, plot_r, plot_b, up_col, 1.75);
        }
        if down_pts.len() >= 2 {
            let smooth_d = catmull_rom_smooth(&down_pts, 6);
            draw_curve_fill(rt, &factory, &smooth_d, plot_l, plot_t, plot_r, plot_b, accent, 0.28 * opacity);
            draw_curve_stroke(rt, &factory, &smooth_d, plot_l, plot_t, plot_r, plot_b, accent, 2.1);
        }
    }
    // Refined crisp endpoint markers (no oversized blurry halo)
    if let Some(&(gx, gy)) = down_pts.last() {
        let (gx, gy) = (gx.clamp(plot_l + 2.0, plot_r - 2.0), gy.clamp(plot_t + 2.0, plot_b - 2.0));
        if let Some(b_ring) = mk_brush(rt, [accent[0], accent[1], accent[2], 0.24 * opacity]) {
            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(gx, gy), radiusX: 5.5, radiusY: 5.5 }, &b_ring);
        }
        if let Some(b_core) = mk_brush(rt, accent) {
            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(gx, gy), radiusX: 3.1, radiusY: 3.1 }, &b_core);
        }
        if let Some(b_hi) = mk_brush(rt, [1.0, 1.0, 1.0, 0.92]) {
            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(gx, gy), radiusX: 1.3, radiusY: 1.3 }, &b_hi);
        }
    }
    if let Some(&(ux, uy)) = up_pts.last() {
        let (ux, uy) = (ux.clamp(plot_l + 2.0, plot_r - 2.0), uy.clamp(plot_t + 2.0, plot_b - 2.0));
        if let Some(b_ring) = mk_brush(rt, [up_col[0], up_col[1], up_col[2], 0.20 * opacity]) {
            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(ux, uy), radiusX: 4.5, radiusY: 4.5 }, &b_ring);
        }
        if let Some(b_core) = mk_brush(rt, up_col) {
            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(ux, uy), radiusX: 2.5, radiusY: 2.5 }, &b_core);
        }
    }

    // Time axis labels at the bottom of the panel
    let font_size = 9.5f32;
    if let (Ok(tf), Some(b_tc)) = (
        typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, font_size),
        mk_brush(rt, [title_col[0], title_col[1], title_col[2], title_col[3] * 0.75]),
    ) {
        let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        draw_text(rt, &tf, &chart_left_axis_label(cfg.chart_window_secs), rect(plot_l + 2.0, plot_b + 2.0, l + w * 0.5, panel_b), &b_tc, 0);
        draw_text(rt, &tf, "现在", rect(r - 60.0, plot_b + 2.0, plot_r - 2.0, panel_b), &b_tc, 1);
    }
}

fn fmt_latency_text(live: &net_monitor::ProbeLive) -> String {
    if !live.has_sample {
        "—".to_string()
    } else if let Some(ms) = live.latency_ms {
        format!("{ms} ms")
    } else {
        "超时".to_string()
    }
}

fn fmt_loss_text(live: &net_monitor::ProbeLive) -> String {
    if !live.has_sample {
        return "—".to_string();
    }
    match live.loss_pct {
        None => "—".to_string(),
        Some(p) if p <= 0.0 => "0%".to_string(),
        Some(p) if p < 10.0 => format!("{p:.1}%"),
        Some(p) => format!("{p:.0}%"),
    }
}

unsafe fn draw_info_panel(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    live: &CardLiveData,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    text_col: [f32; 4],
    title_col: [f32; 4],
    opacity: f32,
) {
    let pl = &live.probe;
    let mut rows: Vec<(&str, String)> = Vec::new();
    if cfg.show_local_ip {
        rows.push(("本机 IP", if pl.ip.is_empty() { "—".into() } else { pl.ip.clone() }));
    }
    if cfg.show_mac_address {
        rows.push(("MAC", if pl.mac.is_empty() { "—".into() } else { pl.mac.clone() }));
    }
    if cfg.show_gateway {
        rows.push(("网关", if pl.gateway.is_empty() { "—".into() } else { pl.gateway.clone() }));
    }
    if rows.is_empty() {
        return;
    }
    if let Some(b_bg) = mk_brush(rt, [1.0, 1.0, 1.0, 0.035 * opacity]) {
        fill_rr(rt, rect(l, t, r, b), 6.0, &b_bg);
    }
    let row_h = ((b - t) / rows.len() as f32).max(10.0);
    let fs = (row_h * 0.52).clamp(9.5, 12.5);
    let label_w = 64.0f32.min((r - l) * 0.30);
    let Ok(f) = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, fs) else { return };
    let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
    let muted = [title_col[0], title_col[1], title_col[2], title_col[3] * 0.80];
    let (Some(b_lbl), Some(b_val), Some(b_dim)) = (
        mk_brush(rt, muted),
        mk_brush(rt, text_col),
        mk_brush(rt, [title_col[0], title_col[1], title_col[2], title_col[3] * 0.55]),
    ) else {
        return;
    };
    for (i, (label, value)) in rows.iter().enumerate() {
        let ry = t + i as f32 * row_h;
        if i > 0 {
            if let Some(b_h) = mk_brush(rt, [1.0, 1.0, 1.0, 0.06 * opacity]) {
                rt.DrawLine(pt(l + 10.0, ry), pt(r - 10.0, ry), &b_h, 1.0, None);
            }
        }
        let ty = ry + ((row_h - fs * 1.45) * 0.5).max(1.0);
        draw_text(rt, &f, label, rect(l + 10.0, ty, l + 10.0 + label_w, ry + row_h), &b_lbl, 0);
        let val_col = if value == "—" { &b_dim } else { &b_val };
        draw_text(rt, &f, value, rect(l + 10.0 + label_w, ty, r - 10.0, ry + row_h), val_col, 1);
    }
}

/// Pure threshold colour for a latency status block (green <=30ms, lime <=80ms, amber <=150ms).
#[allow(dead_code)]
fn latency_block_color(latency: Option<u32>, accent: [f32; 4], opacity: f32) -> [f32; 4] {
    match latency {
        None => [0.96, 0.38, 0.38, opacity],
        Some(ms) if ms <= 30 => [accent[0], accent[1], accent[2], opacity],
        Some(ms) if ms <= 80 => [0.82, 0.88, 0.36, opacity],
        Some(ms) if ms <= 150 => [1.0, 0.68, 0.30, opacity],
        _ => [1.0, 0.45, 0.40, opacity],
    }
}

unsafe fn draw_latency_panel(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    live: &CardLiveData,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    text_col: [f32; 4],
    title_col: [f32; 4],
) {
    let pl = &live.probe;
    let opacity = cfg.opacity.clamp(0.0, 1.0);
    let h = (b - t).max(10.0);
    let lat_text = fmt_latency_text(pl);
    let muted = [title_col[0], title_col[1], title_col[2], title_col[3] * 0.85];

    if cfg.latency_display == LatencyDisplay::Realtime {
        let label_fs = 11.0f32;
        let label_row = (label_fs * 1.5).min(h * 0.40);
        let value_top = t + label_row + 1.0;
        let avail_h = (b + 1.0 - value_top).max(12.0);
        let num_size = (cfg.body_size * 0.68 * (h / 44.0).clamp(0.6, 1.1))
            .min(avail_h / 1.12)
            .clamp(12.0, 24.0);
        let unit_size = (num_size * 0.5).clamp(9.0, 13.0);
        if let (Ok(lf), Some(b_lbl)) = (
            typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, label_fs),
            mk_brush(rt, muted),
        ) {
            let _ = lf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = lf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            draw_text(rt, &lf, "实时延迟", rect(l, t, r, t + label_row + 1.0), &b_lbl, 0);
        }
        let dim = [text_col[0], text_col[1], text_col[2], text_col[3] * 0.5];
        let (num, unit) = if pl.has_sample && pl.latency_ms.is_some() {
            split_number_unit(&lat_text)
        } else {
            (lat_text.clone(), String::new())
        };
        let col = if !pl.has_sample {
            dim
        } else if pl.latency_ms.is_none() {
            [0.96, 0.38, 0.38, opacity]
        } else {
            text_col
        };
        if let (Some(b_num), Some(b_unit)) = (mk_brush(rt, col), mk_brush(rt, title_col)) {
            draw_value_unit(rt, typo, &num, &unit, num_size, unit_size, l, value_top, b + 2.0, &b_num, &b_unit);
        }
        return;
    }

    // Curve history: header with current value and peak, then the latency curve.
    let header_fs = 10.0f32;
    let header_h = (header_fs * 1.5).min(h * 0.24).max(12.0);
    let body_t = t + header_h;
    let peak_txt = pl
        .history
        .iter()
        .filter_map(|(_, v)| *v)
        .max()
        .map(|ms| format!("峰值 {ms} ms"))
        .unwrap_or_default();
    if let Ok(hf) = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, header_fs) {
        let _ = hf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = hf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let mid = l + (r - l) * 0.5;
        if let Some(b_cur) = mk_brush(rt, title_col) {
            draw_text(rt, &hf, &format!("延迟 {lat_text}"), rect(l, t, mid - 4.0, t + header_fs * 1.6), &b_cur, 0);
        }
        if !peak_txt.is_empty() {
            if let Some(b_pk) = mk_brush(rt, muted) {
                draw_text(rt, &hf, &peak_txt, rect(mid + 4.0, t, r, t + header_fs * 1.6), &b_pk, 1);
            }
        }
    }
    draw_latency_curve(rt, typo, pl, cfg, l, body_t, r, b, opacity);
}

unsafe fn draw_latency_curve(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    pl: &net_monitor::ProbeLive,
    cfg: &DesktopWidgetConfig,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    opacity: f32,
) {
    let w = (r - l).max(8.0);
    let h = (b - t).max(8.0);
    if let Some(bg) = mk_brush(rt, [1.0, 1.0, 1.0, 0.04 * opacity]) {
        fill_rr(rt, rect(l, t, r, b), 6.0, &bg);
    }
    if let Some(grid) = mk_brush(rt, [1.0, 1.0, 1.0, 0.06 * opacity]) {
        rt.DrawLine(pt(l + 3.0, t + h * 0.5), pt(r - 3.0, t + h * 0.5), &grid, 1.0, None);
        rt.DrawLine(pt(l + 3.0, b - 1.5), pt(r - 3.0, b - 1.5), &grid, 1.0, None);
    }
    if pl.history.is_empty() {
        if let (Ok(nf), Some(nb)) = (
            typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 10.0),
            mk_brush(rt, [1.0, 1.0, 1.0, 0.38 * opacity]),
        ) {
            let _ = nf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            draw_text(rt, &nf, "等待探测数据…", rect(l + 4.0, t, r - 4.0, b), &nb, 2);
        }
        return;
    }
    let plot_l = l + 5.0;
    let plot_r = r - 5.0;
    let plot_t = t + 4.0;
    let plot_b = b - 4.0;
    let pw = (plot_r - plot_l).max(6.0);
    let ph = (plot_b - plot_t).max(6.0);
    let win_secs = cfg.chart_window_secs.max(1) as f64;

    let max_ms = pl.history.iter().filter_map(|(_, v)| *v).max().unwrap_or(0).max(10) as f32;
    let scale = (max_ms * 1.2).max(1.0);
    let mut segments: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut current: Vec<(f32, f32)> = Vec::new();
    let mut lost_x: Vec<f32> = Vec::new();
    for &(rel, v) in &pl.history {
        let x = plot_l + ((rel / win_secs).clamp(0.0, 1.0) as f32) * pw;
        match v {
            Some(ms) => {
                let y = plot_b - ((ms as f32 / scale).clamp(0.0, 1.0)) * ph;
                current.push((x, y));
            }
            None => {
                lost_x.push(x);
                if !current.is_empty() {
                    segments.push(std::mem::take(&mut current));
                }
            }
        }
    }
    if !current.is_empty() {
        segments.push(current);
    }
    let line_col = [0.98, 0.76, 0.34, opacity];
    if let Ok(factory) = rt.GetFactory() {
        for seg in &segments {
            if seg.len() >= 2 {
                let smooth = catmull_rom_smooth(seg, 4);
                draw_curve_fill(rt, &factory, &smooth, plot_l, plot_t, plot_r, plot_b, line_col, 0.20 * opacity);
                draw_curve_stroke(rt, &factory, &smooth, plot_l, plot_t, plot_r, plot_b, line_col, 1.9);
            } else if let Some(&(sx, sy)) = seg.first() {
                if let Some(b) = mk_brush(rt, line_col) {
                    rt.FillEllipse(
                        &D2D1_ELLIPSE { point: pt(sx.clamp(plot_l, plot_r), sy.clamp(plot_t, plot_b)), radiusX: 2.0, radiusY: 2.0 },
                        &b,
                    );
                }
            }
        }
    }
    // Lost probes are marked as red dots along the baseline (the line breaks at gaps).
    if let Some(b) = mk_brush(rt, [0.96, 0.38, 0.38, opacity]) {
        for x in lost_x.iter().take(240) {
            rt.FillEllipse(
                &D2D1_ELLIPSE { point: pt(x.clamp(plot_l, plot_r), plot_b - 2.0), radiusX: 2.2, radiusY: 2.2 },
                &b,
            );
        }
    }
    let _ = w;
}

unsafe fn draw_loss_panel(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    live: &CardLiveData,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    accent: [f32; 4],
    text_col: [f32; 4],
    title_col: [f32; 4],
) {
    let pl = &live.probe;
    let opacity = cfg.opacity.clamp(0.0, 1.0);
    let h = (b - t).max(10.0);
    let loss_text = fmt_loss_text(pl);
    let muted = [title_col[0], title_col[1], title_col[2], title_col[3] * 0.85];

    if cfg.loss_display == LossDisplay::Realtime {
        let label_fs = 11.0f32;
        let label_row = (label_fs * 1.5).min(h * 0.40);
        let value_top = t + label_row + 1.0;
        let avail_h = (b + 1.0 - value_top).max(12.0);
        let num_size = (cfg.body_size * 0.68 * (h / 44.0).clamp(0.6, 1.1))
            .min(avail_h / 1.12)
            .clamp(12.0, 24.0);
        let unit_size = (num_size * 0.5).clamp(9.0, 13.0);
        if let (Ok(lf), Some(b_lbl)) = (
            typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, label_fs),
            mk_brush(rt, muted),
        ) {
            let _ = lf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = lf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            draw_text(rt, &lf, "实时丢包率", rect(l, t, r, t + label_row + 1.0), &b_lbl, 0);
        }
        let dim = [text_col[0], text_col[1], text_col[2], text_col[3] * 0.5];
        let (num, unit) = if loss_text.ends_with('%') {
            (loss_text.trim_end_matches('%').to_string(), "%".to_string())
        } else {
            (loss_text.clone(), String::new())
        };
        let col = if !pl.has_sample {
            dim
        } else if pl.loss_pct.unwrap_or(0.0) > 0.0 {
            [1.0, 0.60, 0.42, opacity]
        } else {
            text_col
        };
        if let (Some(b_num), Some(b_unit)) = (mk_brush(rt, col), mk_brush(rt, title_col)) {
            draw_value_unit(rt, typo, &num, &unit, num_size, unit_size, l, value_top, b + 2.0, &b_num, &b_unit);
        }
        return;
    }

    // Status-block history: header with current loss rate, then the last 30 probes.
    let header_fs = 10.0f32;
    let header_h = (header_fs * 1.5).min(h * 0.24).max(12.0);
    let body_t = t + header_h;
    if let Ok(hf) = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, header_fs) {
        let _ = hf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = hf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let mid = l + (r - l) * 0.5;
        if let Some(b_cur) = mk_brush(rt, title_col) {
            draw_text(rt, &hf, &format!("丢包率 {loss_text}"), rect(l, t, mid - 4.0, t + header_fs * 1.6), &b_cur, 0);
        }
        if let Some(b_pk) = mk_brush(rt, muted) {
            draw_text(rt, &hf, "近 30 次探测", rect(mid + 4.0, t, r, t + header_fs * 1.6), &b_pk, 1);
        }
    }
    draw_loss_blocks(rt, pl, l, body_t, r, b, accent, opacity);
}

unsafe fn draw_loss_blocks(
    rt: &ID2D1RenderTarget,
    pl: &net_monitor::ProbeLive,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    accent: [f32; 4],
    opacity: f32,
) {
    if let Some(bg) = mk_brush(rt, [1.0, 1.0, 1.0, 0.04 * opacity]) {
        fill_rr(rt, rect(l, t, r, b), 6.0, &bg);
    }
    let slots = 30usize;
    let gap = 2.0f32;
    let inner_l = l + 6.0;
    let inner_r = r - 6.0;
    let inner_w = (inner_r - inner_l).max(8.0);
    let slot_w = ((inner_w - gap * (slots as f32 - 1.0)) / slots as f32).max(2.0);
    let top = t + 6.0;
    let bot = b - 6.0;
    if bot <= top + 2.0 {
        return;
    }
    let blocks = &pl.blocks;
    let start_slot = slots.saturating_sub(blocks.len());
    for i in 0..slots {
        let x = inner_l + i as f32 * (slot_w + gap);
        let sample = if i >= start_slot { blocks.get(i - start_slot) } else { None };
        let color = match sample {
            Some(Some(_)) if pl.has_sample => [accent[0], accent[1], accent[2], opacity],
            Some(None) if pl.has_sample => [0.96, 0.38, 0.38, opacity],
            _ => [1.0, 1.0, 1.0, 0.06 * opacity],
        };
        if let Some(b) = mk_brush(rt, color) {
            fill_rr(rt, rect(x, top, x + slot_w, bot), 2.0, &b);
        }
    }
}

/// Standard card draw entry (no selection ring).
pub unsafe fn draw_card_content(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    live: &CardLiveData,
    ox: f32,
    oy: f32,
) {
    draw_card_ex(rt, typo, cfg, live, ox, oy, None);
}

/// Extended card draw supporting optional selected-sticker highlight (for settings preview).
pub unsafe fn draw_card_ex(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    live: &CardLiveData,
    ox: f32,
    oy: f32,
    selected_element: Option<usize>,
) {
    let opacity = cfg.opacity.clamp(0.0, 1.0);
    let card_w = cfg.width as f32;
    let card_h = cfg.height as f32;
    let radius = (cfg.corner_radius as f32).min(card_w * 0.5).min(card_h * 0.5).max(0.0);

    let title_col = hex_to_rgba(&cfg.title_color, [0.76, 0.78, 0.82], opacity);
    let text_col = hex_to_rgba(&cfg.text_color, [0.96, 0.96, 0.97], opacity);
    let accent = hex_to_rgba(&cfg.accent_color, [0.37, 0.89, 0.63], opacity);
    let bg_col = hex_to_rgba(&cfg.bg_color, [0.17, 0.18, 0.19], opacity);

    typo.apply_render_target_tuning(rt, true);

    let Some(b_bg) = mk_brush(rt, bg_col) else { return };
    let panel = D2D1_ROUNDED_RECT { rect: rect(ox, oy, ox + card_w, oy + card_h), radiusX: radius, radiusY: radius };
    rt.FillRoundedRectangle(&panel, &b_bg);
    if let Some(b_bd) = mk_brush(rt, [1.0, 1.0, 1.0, 0.08 * opacity]) {
        rt.DrawRoundedRectangle(&panel, &b_bd, 1.0, None);
    }

    let plan = compute_layout(cfg);
    let cl = ox + plan.content_left;
    let cr = ox + plan.content_right;
    // Header band: accent bar + title + right-side status badge, clearly separated from body.
    if !cfg.title.trim().is_empty() {
        let title_top = oy + 26.0;
        let title_line_h = cfg.title_size * 1.8;
        if let Some(b_ac) = mk_brush(rt, accent) {
            fill_rr(rt, rect(cl, oy + 19.0, cl + 18.0, oy + 22.0), 1.5, &b_ac);
        }
        if let Ok(tf) = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, cfg.title_size) {
            let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            if let Some(b_t) = mk_brush(rt, title_col) {
                draw_text(rt, &tf, &cfg.effective_title(), rect(cl, title_top, cr - 96.0, title_top + title_line_h), &b_t, 0);
            }
        }
        if cfg.kind.is_network() {
            let badge = if cfg.show_traffic {
                traffic_mode_badge(cfg)
            } else {
                let sec = cfg.refresh_interval_ms as f32 / 1000.0;
                format!("{sec:.1}s")
            };
            if let (Ok(bf), Some(b_btxt)) = (
                typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 11.0),
                mk_brush(rt, [title_col[0], title_col[1], title_col[2], title_col[3] * 0.85]),
            ) {
                let _ = bf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = bf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                draw_text(rt, &bf, &badge, rect(cr - 98.0, title_top, cr, title_top + title_line_h), &b_btxt, 1);
            }
        }
        // Subtle separator hairline between the title header and the first content section.
        let sep_y = oy + network_content_top(cfg) - 6.5;
        if let Some(b_sep) = mk_brush(rt, [1.0, 1.0, 1.0, 0.075 * opacity]) {
            rt.DrawLine(pt(cl, sep_y), pt(cr, sep_y), &b_sep, 1.0, None);
        }
    }

    match cfg.kind {
        WidgetKind::Text => {
            let body_top = if cfg.title.trim().is_empty() { oy + 20.0 } else { oy + 26.0 + cfg.title_size * 1.8 + 8.0 };
            let bottom = oy + card_h - 18.0;
            if bottom > body_top + 6.0 && !cfg.body.is_empty() {
                if let (Ok(bf), Some(b_txt)) = (
                    typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, cfg.body_size),
                    mk_brush(rt, text_col),
                ) {
                    let _ = bf.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                    let _ = bf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                    draw_text(rt, &bf, &cfg.body, rect(cl, body_top, cr, bottom), &b_txt, 0);
                }
            }
            // Decorative vector sticker elements on top of the card
            for (i, el) in cfg.elements.iter().enumerate() {
                let cx = ox + el.x_ratio * card_w;
                let cy = oy + el.y_ratio * card_h;
                draw_element_art(rt, el.art, cx, cy, el.size);
                if selected_element == Some(i) {
                    if let Some(b_ring) = mk_brush(rt, [accent[0], accent[1], accent[2], 0.85]) {
                        let rr = el.size * 0.54;
                        rt.DrawEllipse(&D2D1_ELLIPSE { point: pt(cx, cy), radiusX: rr, radiusY: rr }, &b_ring, 1.6, None);
                    }
                }
            }
        }
        WidgetKind::Network => {
            let label_size = 11.0f32;

            if let Some((sl, st_local, sr, sb_local)) = plan.speed_rect {
                let sl_x = ox + sl;
                let sr_x = ox + sr;
                let st = oy + st_local;
                let sb = oy + sb_local;
                let both = cfg.show_down_speed && cfg.show_up_speed;
                let sec_h = (sb - st).max(26.0);
                let tile_gap = if both { 8.0 } else { 0.0 };
                let col_w = ((sr_x - sl_x - tile_gap) / if both { 2.0 } else { 1.0 }).max(48.0);
                let pad_x = 9.0;
                let pad_t = (sec_h * 0.10).clamp(3.0, 6.0);
                let label_row = (label_size * 1.35).min(sec_h * 0.36);
                let value_top = st + pad_t + label_row;
                let avail_h = (sb - pad_t - value_top).max(12.0);
                let num_size = (cfg.body_size * 0.78 * (sec_h / 50.0).clamp(0.55, 1.12))
                    .min(avail_h / 1.12)
                    .clamp(12.0, 28.0);
                let unit_size = (num_size * 0.48).clamp(9.0, 13.0);

                // Subtle frosted sub-tile containers for clean visual separation
                if let Some(b_tile) = mk_brush(rt, [1.0, 1.0, 1.0, 0.045 * opacity]) {
                    if cfg.show_down_speed {
                        fill_rr(rt, rect(sl_x, st, sl_x + col_w, sb), 7.0, &b_tile);
                    }
                    if cfg.show_up_speed {
                        let ux = sl_x + if both { col_w + tile_gap } else { 0.0 };
                        fill_rr(rt, rect(ux, st, ux + col_w, sb), 7.0, &b_tile);
                    }
                }
                if let Ok(lf) = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, label_size) {
                    let _ = lf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                    let _ = lf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                    if cfg.show_down_speed {
                        if let Some(b_m) = mk_brush(rt, accent) {
                            rt.FillEllipse(
                                &D2D1_ELLIPSE {
                                    point: pt(sl_x + pad_x + 3.0, st + pad_t + label_row * 0.5),
                                    radiusX: 2.8,
                                    radiusY: 2.8,
                                },
                                &b_m,
                            );
                            draw_text(
                                rt,
                                &lf,
                                "↓ 下载",
                                rect(sl_x + pad_x + 9.0, st + pad_t, sl_x + col_w - 6.0, st + pad_t + label_row + 2.0),
                                &b_m,
                                0,
                            );
                        }
                    }
                    if cfg.show_up_speed {
                        let x = sl_x + if both { col_w + tile_gap } else { 0.0 };
                        let up_c = upload_curve_color(opacity);
                        if let Some(b_m) = mk_brush(rt, up_c) {
                            rt.FillEllipse(
                                &D2D1_ELLIPSE {
                                    point: pt(x + pad_x + 3.0, st + pad_t + label_row * 0.5),
                                    radiusX: 2.8,
                                    radiusY: 2.8,
                                },
                                &b_m,
                            );
                            draw_text(
                                rt,
                                &lf,
                                "↑ 上传",
                                rect(x + pad_x + 9.0, st + pad_t, x + col_w - 6.0, st + pad_t + label_row + 2.0),
                                &b_m,
                                0,
                            );
                        }
                    }
                }
                if let (Some(b_num), Some(b_unit)) = (mk_brush(rt, text_col), mk_brush(rt, title_col)) {
                    if cfg.show_down_speed {
                        let (dn, du) = split_number_unit(&format_speed_rate(live.down_bps, cfg.speed_unit));
                        draw_value_unit(rt, typo, &dn, &du, num_size, unit_size, sl_x + pad_x, value_top, sb, &b_num, &b_unit);
                    }
                    if cfg.show_up_speed {
                        let (un, uu) = split_number_unit(&format_speed_rate(live.up_bps, cfg.speed_unit));
                        let x = sl_x + if both { col_w + tile_gap } else { 0.0 };
                        draw_value_unit(rt, typo, &un, &uu, num_size, unit_size, x + pad_x, value_top, sb, &b_num, &b_unit);
                    }
                }
            }

            if let Some((tl, tt, tr, tb)) = plan.chart_rect {
                draw_curve_panel(rt, typo, cfg, live, ox + tl, oy + tt, ox + tr, oy + tb, accent, text_col, title_col);
            }

            if let Some((fl, ft_local, fr, fb_local)) = plan.traffic_rect {
                let fx = ox + fl;
                let fxr = ox + fr;
                let ft = oy + ft_local;
                let fb = oy + fb_local;
                let sec_h = (fb - ft).max(34.0);
                // Hairline divider above traffic section when another section precedes it.
                if plan.speed_rect.is_some() || plan.chart_rect.is_some() {
                    if let Some(b_hair) = mk_brush(rt, [1.0, 1.0, 1.0, 0.08 * opacity]) {
                        let hy = ft - 4.0 * (sec_h / 68.0).clamp(0.4, 1.0);
                        rt.DrawLine(pt(fx, hy), pt(fxr, hy), &b_hair, 1.0, None);
                    }
                }
                let col_w = (fxr - fx) * 0.5;
                let num_size = (cfg.body_size * 0.64 * (sec_h / 68.0).clamp(0.6, 1.05)).clamp(13.0, 22.0);
                let unit_size = (num_size * 0.5).clamp(9.5, 13.0);
                let lbl_size = 10.5f32;
                if let Ok(lf) = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, lbl_size) {
                    let _ = lf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                    let _ = lf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                    if let Some(b_d) = mk_brush(rt, accent) {
                        draw_text(rt, &lf, "↓ 下载量", rect(fx, ft, fx + col_w, ft + lbl_size * 1.45), &b_d, 0);
                    }
                    if let Some(b_u) = mk_brush(rt, upload_curve_color(opacity)) {
                        draw_text(rt, &lf, "↑ 上传量", rect(fx + col_w, ft, fxr, ft + lbl_size * 1.45), &b_u, 0);
                    }
                }
                let vy = ft + lbl_size * 1.45;
                let val_bottom = vy + num_size * 1.38;
                if let (Some(b_n), Some(b_u)) = (mk_brush(rt, text_col), mk_brush(rt, title_col)) {
                    let (rn, ru) = split_number_unit(&format_data_size(live.traffic_rx));
                    let (tn, tu) = split_number_unit(&format_data_size(live.traffic_tx));
                    draw_value_unit(rt, typo, &rn, &ru, num_size, unit_size, fx, vy, val_bottom, &b_n, &b_u);
                    draw_value_unit(rt, typo, &tn, &tu, num_size, unit_size, fx + col_w, vy, val_bottom, &b_n, &b_u);
                }

                let total = live.traffic_rx.saturating_add(live.traffic_tx);
                let total_str = format!("合计 {}", format_data_size(total));
                let total_fs = 10.5f32;
                let total_top = (fb - total_fs * 1.55).max(val_bottom + 1.0);
                if let (Ok(pf), Some(b_tot)) = (
                    typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, total_fs),
                    mk_brush(rt, accent),
                ) {
                    let _ = pf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                    let _ = pf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                    draw_text(rt, &pf, &total_str, rect(fx, total_top, fxr, total_top + total_fs * 1.7), &b_tot, 0);
                }
            }

            if let Some((il, it, ir, ib)) = plan.info_rect {
                draw_info_panel(rt, typo, cfg, live, ox + il, oy + it, ox + ir, oy + ib, text_col, title_col, opacity);
            }

            if let Some((ll, lt, lr, lb)) = plan.latency_rect {
                draw_latency_panel(rt, typo, cfg, live, ox + ll, oy + lt, ox + lr, oy + lb, text_col, title_col);
            }
            if let Some((xl, xt, xr, xb)) = plan.loss_rect {
                draw_loss_panel(rt, typo, cfg, live, ox + xl, oy + xt, ox + xr, oy + xb, accent, text_col, title_col);
            }
        }
        WidgetKind::Weather => {
            draw_weather_card(rt, typo, cfg, &live.weather, cl, oy + network_content_top(cfg), cr, oy + card_h - 14.0, accent, text_col, title_col, opacity);
        }
        WidgetKind::StickyNote => {
            draw_sticky_note_card(rt, typo, cfg, cl, oy + network_content_top(cfg), cr, oy + card_h - 14.0, accent, text_col, title_col, opacity);
        }
        WidgetKind::SystemMonitor => {
            draw_system_monitor_card(rt, typo, cfg, &live.sys, cl, oy + network_content_top(cfg), cr, oy + card_h - 14.0, accent, text_col, title_col, opacity);
        }
    }
}

/// Computes which checklist line index (0-based) sits under card-local `(lx, ly)` on a Sticky Note.
pub fn sticky_note_checkbox_hit(cfg: &DesktopWidgetConfig, lx: f32, ly: f32) -> Option<usize> {
    if !cfg.kind.is_sticky_note() {
        return None;
    }
    let plan = compute_layout(cfg);
    let cl = plan.content_left;
    let body_top = network_content_top(cfg);
    let line_h = (cfg.body_size * 1.55).clamp(18.0, 32.0);
    if ly < body_top || lx < cl || lx > cl + 26.0 {
        return None;
    }
    let idx = ((ly - body_top) / line_h).floor() as usize;
    let line = cfg.body.lines().nth(idx)?;
    let t = line.trim_start();
    if t.starts_with("- [ ] ") || t.starts_with("- [x] ") || t.starts_with("- [X] ") {
        Some(idx)
    } else {
        None
    }
}

unsafe fn draw_sticky_note_card(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    accent: [f32; 4],
    text_col: [f32; 4],
    title_col: [f32; 4],
    opacity: f32,
) {
    let line_h = (cfg.body_size * 1.55).clamp(18.0, 32.0);
    let fs = cfg.body_size.clamp(12.0, 22.0);
    let Ok(font) = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, fs) else {
        return;
    };
    let _ = font.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    let _ = font.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

    let done_col = [text_col[0], text_col[1], text_col[2], text_col[3] * 0.45];
    let rule_col = [title_col[0], title_col[1], title_col[2], 0.14 * opacity];
    let (Some(b_txt), Some(b_done), Some(b_acc), Some(b_rule)) = (
        mk_brush(rt, text_col),
        mk_brush(rt, done_col),
        mk_brush(rt, accent),
        mk_brush(rt, rule_col),
    ) else {
        return;
    };
    let b_white = mk_brush(rt, [1.0, 1.0, 1.0, 0.96 * opacity]);

    let mut y = t;
    for line in cfg.body.lines() {
        if y + line_h > b + 2.0 {
            break;
        }
        // Subtle notebook ruled line
        rt.DrawLine(pt(l, y + line_h - 0.5), pt(r, y + line_h - 0.5), &b_rule, 0.7, None);
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("- [ ] ") {
            let box_s = 13.0f32;
            let bx = l + 2.0;
            let by = y + (line_h - box_s) * 0.5;
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: rect(bx, by, bx + box_s, by + box_s),
                    radiusX: 3.5,
                    radiusY: 3.5,
                },
                &b_acc,
                1.4,
                None,
            );
            draw_text(rt, &font, rest, rect(bx + box_s + 8.0, y, r, y + line_h), &b_txt, 0);
        } else if let Some(rest) = trimmed
            .strip_prefix("- [x] ")
            .or_else(|| trimmed.strip_prefix("- [X] "))
        {
            let box_s = 13.0f32;
            let bx = l + 2.0;
            let by = y + (line_h - box_s) * 0.5;
            fill_rr(rt, rect(bx, by, bx + box_s, by + box_s), 3.5, &b_acc);
            if let Some(ref bw) = b_white {
                rt.DrawLine(pt(bx + 3.0, by + 6.8), pt(bx + 5.6, by + 9.4), bw, 1.6, None);
                rt.DrawLine(pt(bx + 5.6, by + 9.4), pt(bx + 10.2, by + 3.8), bw, 1.6, None);
            }
            draw_text(rt, &font, rest, rect(bx + box_s + 8.0, y, r, y + line_h), &b_done, 0);
        } else {
            draw_text(rt, &font, line, rect(l, y, r, y + line_h), &b_txt, 0);
        }
        y += line_h;
    }
}

unsafe fn draw_weather_art(
    rt: &ID2D1RenderTarget,
    cond: weather_monitor::WeatherCondition,
    cx: f32,
    cy: f32,
    size: f32,
    opacity: f32,
) {
    use weather_monitor::WeatherCondition::*;
    let r = size * 0.42;
    let sun_col = [1.0, 0.76, 0.28, opacity];
    let cloud_col = [0.91, 0.95, 1.0, 0.94 * opacity];
    let rain_col = [0.36, 0.74, 1.0, opacity];

    let draw_sun = |sx: f32, sy: f32, sr: f32| {
        if let Some(b_glow) = mk_brush(rt, [1.0, 0.78, 0.30, 0.22 * opacity]) {
            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(sx, sy), radiusX: sr * 1.45, radiusY: sr * 1.45 }, &b_glow);
        }
        if let Some(b_sun) = mk_brush(rt, sun_col) {
            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(sx, sy), radiusX: sr, radiusY: sr }, &b_sun);
            for k in 0..8 {
                let ang = k as f32 * std::f32::consts::FRAC_PI_4;
                let (s, c) = ang.sin_cos();
                rt.DrawLine(
                    pt(sx + c * sr * 1.25, sy + s * sr * 1.25),
                    pt(sx + c * sr * 1.60, sy + s * sr * 1.60),
                    &b_sun,
                    1.6,
                    None,
                );
            }
        }
    };
    let draw_cloud = |kx: f32, ky: f32, scale: f32| {
        if let Some(bc) = mk_brush(rt, cloud_col) {
            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(kx - 7.0 * scale, ky + 3.0 * scale), radiusX: 8.5 * scale, radiusY: 7.5 * scale }, &bc);
            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(kx + 1.0 * scale, ky - 2.0 * scale), radiusX: 10.5 * scale, radiusY: 9.5 * scale }, &bc);
            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(kx + 10.0 * scale, ky + 3.5 * scale), radiusX: 7.5 * scale, radiusY: 6.5 * scale }, &bc);
            fill_rr(rt, rect(kx - 14.0 * scale, ky + 1.0 * scale, kx + 16.5 * scale, ky + 10.0 * scale), 4.5 * scale, &bc);
        }
    };

    match cond {
        Sunny => draw_sun(cx, cy, r * 0.62),
        PartlyCloudy => {
            draw_sun(cx + r * 0.30, cy - r * 0.30, r * 0.44);
            draw_cloud(cx - r * 0.12, cy + r * 0.14, size / 44.0);
        }
        Cloudy => draw_cloud(cx, cy + 1.0, size / 40.0),
        Fog => {
            draw_cloud(cx, cy - 3.0, size / 44.0);
            if let Some(bf) = mk_brush(rt, [0.85, 0.90, 0.98, 0.65 * opacity]) {
                for dy in [9.0f32, 13.5] {
                    rt.DrawLine(pt(cx - 13.0, cy + dy), pt(cx + 13.0, cy + dy), &bf, 1.8, None);
                }
            }
        }
        Drizzle | Rain => {
            draw_cloud(cx, cy - 4.0, size / 44.0);
            if let Some(br) = mk_brush(rt, rain_col) {
                for dx in [-8.0f32, 0.0, 8.0] {
                    rt.DrawLine(pt(cx + dx, cy + 8.0), pt(cx + dx - 2.5, cy + 15.0), &br, 1.9, None);
                }
            }
        }
        Storm => {
            draw_cloud(cx, cy - 5.0, size / 44.0);
            if let Some(bs) = mk_brush(rt, sun_col) {
                rt.DrawLine(pt(cx + 1.0, cy + 6.0), pt(cx - 3.0, cy + 12.0), &bs, 2.2, None);
                rt.DrawLine(pt(cx - 3.0, cy + 12.0), pt(cx + 2.0, cy + 12.0), &bs, 2.2, None);
                rt.DrawLine(pt(cx + 2.0, cy + 12.0), pt(cx - 2.0, cy + 18.0), &bs, 2.2, None);
            }
        }
        Snow => {
            draw_cloud(cx, cy - 4.0, size / 44.0);
            if let Some(bs) = mk_brush(rt, [0.88, 0.96, 1.0, opacity]) {
                for dx in [-8.0f32, 0.0, 8.0] {
                    rt.FillEllipse(&D2D1_ELLIPSE { point: pt(cx + dx, cy + 12.0), radiusX: 2.1, radiusY: 2.1 }, &bs);
                }
            }
        }
    }
}

unsafe fn draw_weather_card(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    snap: &weather_monitor::WeatherSnapshot,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    accent: [f32; 4],
    text_col: [f32; 4],
    title_col: [f32; 4],
    opacity: f32,
) {
    let w = (r - l).max(80.0);
    let h = (b - t).max(60.0);
    let muted = [title_col[0], title_col[1], title_col[2], title_col[3] * 0.85];

    if !snap.ready {
        let msg = if let Some(ref err) = snap.error {
            err.as_str()
        } else {
            "正在获取实时天气…"
        };
        if let (Ok(f), Some(br)) = (typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 12.0), mk_brush(rt, muted)) {
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            draw_text(rt, &f, msg, rect(l, t, r, b), &br, 2);
        }
        return;
    }

    // Hero row: Weather vector art + giant temperature + city/condition/range
    let hero_h = (h * 0.46).clamp(54.0, 74.0);
    draw_weather_art(rt, snap.condition, l + 24.0, t + hero_h * 0.46, 42.0, opacity);

    let temp_str = snap.format_temp(cfg.weather_fahrenheit);
    let temp_fs = (cfg.body_size * 0.92).clamp(28.0, 42.0);
    if let (Ok(tf), Some(bt)) = (typo.create_mono_format(temp_fs), mk_brush(rt, text_col)) {
        let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        draw_text(rt, &tf, &temp_str, rect(l + 54.0, t, l + 148.0, t + hero_h), &bt, 0);
    }

    let info_l = (l + 146.0).min(r - 70.0);
    if let (Ok(cf), Ok(sf), Some(bc), Some(bm)) = (
        typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0),
        typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 11.0),
        mk_brush(rt, text_col),
        mk_brush(rt, muted),
    ) {
        let _ = cf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = sf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let city_lbl = if snap.city.is_empty() { "本地" } else { snap.city.as_str() };
        draw_text(rt, &cf, city_lbl, rect(info_l, t + 4.0, r, t + 24.0), &bc, 1);
        draw_text(rt, &sf, &snap.condition_label, rect(info_l, t + 24.0, r, t + 41.0), &bm, 1);
        draw_text(
            rt,
            &sf,
            &snap.format_range(cfg.weather_fahrenheit),
            rect(info_l, t + 41.0, r, t + 58.0),
            &bm,
            1,
        );
    }

    let mut y = t + hero_h + 6.0;
    // Metrics pill strip: feels-like, humidity, wind
    if cfg.show_weather_details && y + 26.0 <= b {
        let pill_h = 26.0;
        let gap = 6.0;
        let pw = (w - gap * 2.0) / 3.0;
        let feels = if cfg.weather_fahrenheit {
            format!("体感 {:.0}°", (snap.feels_like_c * 9.0 / 5.0 + 32.0).round())
        } else {
            format!("体感 {:.0}°", snap.feels_like_c.round())
        };
        let hum = format!("湿度 {}%", snap.humidity_pct);
        let wind = format!("风 {:.0}km/h", snap.wind_kmh.round());
        let pills = [feels, hum, wind];
        if let (Ok(pf), Some(bg), Some(bt)) = (
            typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 10.5),
            mk_brush(rt, [1.0, 1.0, 1.0, 0.055 * opacity]),
            mk_brush(rt, text_col),
        ) {
            let _ = pf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = pf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            for (i, txt) in pills.iter().enumerate() {
                let px = l + i as f32 * (pw + gap);
                fill_rr(rt, rect(px, y, px + pw, y + pill_h), 6.0, &bg);
                draw_text(rt, &pf, txt, rect(px + 2.0, y, px + pw - 2.0, y + pill_h), &bt, 2);
            }
        }
        y += pill_h + 8.0;
    }

    // 3-day mini forecast strip
    if cfg.show_weather_forecast && !snap.daily.is_empty() && y + 32.0 <= b {
        let fh = (b - y).clamp(32.0, 56.0);
        if let Some(bg) = mk_brush(rt, [1.0, 1.0, 1.0, 0.045 * opacity]) {
            fill_rr(rt, rect(l, y, r, y + fh), 7.0, &bg);
        }
        let cols = snap.daily.len().min(3);
        let cw = w / cols as f32;
        if let (Ok(df), Ok(rf), Some(bm), Some(bt), Some(ba)) = (
            typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 10.5),
            typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 10.5),
            mk_brush(rt, muted),
            mk_brush(rt, text_col),
            mk_brush(rt, accent),
        ) {
            let _ = df.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = rf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            for (i, day) in snap.daily.iter().take(3).enumerate() {
                let cx = l + i as f32 * cw;
                let range = if cfg.weather_fahrenheit {
                    format!(
                        "{:.0}°/{:.0}°",
                        (day.min_c * 9.0 / 5.0 + 32.0).round(),
                        (day.max_c * 9.0 / 5.0 + 32.0).round()
                    )
                } else {
                    format!("{:.0}°/{:.0}°", day.min_c.round(), day.max_c.round())
                };
                let day_head = format!("{} · {}", day.day_label, day.condition.label_zh());
                draw_text(rt, &df, &day_head, rect(cx, y + 4.0, cx + cw, y + 19.0), if i == 0 { &ba } else { &bm }, 2);
                draw_text(rt, &rf, &range, rect(cx, y + fh - 19.0, cx + cw, y + fh - 3.0), &bt, 2);
            }
        }
    }
}

fn load_tier_color(pct: f32, base: [f32; 4], opacity: f32) -> [f32; 4] {
    if pct >= 85.0 {
        [0.97, 0.42, 0.42, opacity]
    } else if pct >= 65.0 {
        [0.98, 0.72, 0.28, opacity]
    } else {
        base
    }
}

unsafe fn draw_system_monitor_card(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    sys: &sys_monitor::SystemSnapshot,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    accent: [f32; 4],
    text_col: [f32; 4],
    title_col: [f32; 4],
    opacity: f32,
) {
    let w = (r - l).max(80.0);
    let mem_col = [0.64, 0.56, 1.0, opacity];
    let muted = [title_col[0], title_col[1], title_col[2], title_col[3] * 0.85];
    let mut y = t;

    // 1. Top CPU & Memory frosted hero tiles
    if cfg.show_cpu || cfg.show_mem {
        let both = cfg.show_cpu && cfg.show_mem;
        let gap = if both { 8.0 } else { 0.0 };
        let cw = (w - gap) / if both { 2.0 } else { 1.0 };
        let tile_h = 54.0f32.min((b - y) * 0.42).max(40.0);

        let draw_metric_tile = |tx: f32, label: &str, pct: f32, sub: &str, base_col: [f32; 4]| {
            let col = load_tier_color(pct, base_col, opacity);
            if let Some(bg) = mk_brush(rt, [1.0, 1.0, 1.0, 0.05 * opacity]) {
                fill_rr(rt, rect(tx, y, tx + cw, y + tile_h), 7.0, &bg);
            }
            if let (Ok(lf), Ok(vf), Ok(sf), Some(bl), Some(bv), Some(bm)) = (
                typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 10.5),
                typo.create_mono_format(18.0),
                typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 9.5),
                mk_brush(rt, col),
                mk_brush(rt, text_col),
                mk_brush(rt, muted),
            ) {
                let _ = lf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = vf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = sf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                draw_text(rt, &lf, label, rect(tx + 9.0, y + 5.0, tx + cw - 9.0, y + 19.0), &bl, 0);
                let val_txt = if sys.has_sample { format!("{:.0}%", pct.round()) } else { "—".to_string() };
                draw_text(rt, &vf, &val_txt, rect(tx + 9.0, y + 18.0, tx + cw - 9.0, y + 40.0), &bv, 0);
                if !sub.is_empty() {
                    draw_text(rt, &sf, sub, rect(tx + 9.0, y + 5.0, tx + cw - 9.0, y + 19.0), &bm, 1);
                }
            }
            // Linear progress bar at tile bottom
            let bar_l = tx + 9.0;
            let bar_r = tx + cw - 9.0;
            let bar_y = y + tile_h - 8.0;
            if let Some(bt) = mk_brush(rt, [1.0, 1.0, 1.0, 0.08 * opacity]) {
                fill_rr(rt, rect(bar_l, bar_y, bar_r, bar_y + 3.5), 1.75, &bt);
            }
            let fill_w = ((bar_r - bar_l) * (pct / 100.0).clamp(0.0, 1.0)).max(2.0);
            if let Some(bf) = mk_brush(rt, col) {
                fill_rr(rt, rect(bar_l, bar_y, bar_l + fill_w, bar_y + 3.5), 1.75, &bf);
            }
        };

        if cfg.show_cpu {
            draw_metric_tile(l, "CPU", sys.cpu_percent, "实时负载", accent);
        }
        if cfg.show_mem {
            let mx = l + if both { cw + gap } else { 0.0 };
            let sub = if sys.mem_total_bytes > 0 {
                format!(
                    "{}/{}",
                    sys_monitor::format_gb(sys.mem_used_bytes).trim_end_matches(" GB"),
                    sys_monitor::format_gb(sys.mem_total_bytes)
                )
            } else {
                String::new()
            };
            draw_metric_tile(mx, "内存", sys.mem_percent, &sub, mem_col);
        }
        y += tile_h + 8.0;
    }

    // Reserve footer space for Disk + Uptime
    let footer_h = if cfg.show_disk || cfg.show_uptime { 30.0 } else { 0.0 };

    // 2. Dual smooth monotone curve (CPU + RAM %)
    if cfg.show_sys_chart && (b - footer_h - y) >= 34.0 {
        let ch_b = (b - footer_h - if footer_h > 0.0 { 6.0 } else { 0.0 }).max(y + 30.0);
        if let Some(bg) = mk_brush(rt, [1.0, 1.0, 1.0, 0.045 * opacity]) {
            fill_rr(rt, rect(l, y, r, ch_b), 7.0, &bg);
        }
        let pl = l + 6.0;
        let pr = r - 6.0;
        let pt_y = y + 6.0;
        let pb_y = ch_b - 6.0;
        let pw = (pr - pl).max(8.0);
        let ph = (pb_y - pt_y).max(8.0);
        if let Some(bg) = mk_brush(rt, [1.0, 1.0, 1.0, 0.07 * opacity]) {
            rt.DrawLine(pt(pl, pt_y + ph * 0.5), pt(pr, pt_y + ph * 0.5), &bg, 1.0, None);
        }
        let win = cfg.chart_window_secs.clamp(30, 300);
        let pts = sys.window_points(win);
        if pts.len() >= 2 {
            let win_f = win as f64;
            let cpu_pts: Vec<(f32, f32)> = pts
                .iter()
                .map(|&(rel, cpu, _)| {
                    let x = pl + ((rel / win_f).clamp(0.0, 1.0) as f32) * pw;
                    let py = pb_y - (cpu / 100.0).clamp(0.0, 1.0) * ph;
                    (x, py)
                })
                .collect();
            let mem_pts: Vec<(f32, f32)> = pts
                .iter()
                .map(|&(rel, _, mem)| {
                    let x = pl + ((rel / win_f).clamp(0.0, 1.0) as f32) * pw;
                    let py = pb_y - (mem / 100.0).clamp(0.0, 1.0) * ph;
                    (x, py)
                })
                .collect();
            if let Ok(factory) = rt.GetFactory() {
                let sm_cpu = catmull_rom_smooth(&cpu_pts, 4);
                let sm_mem = catmull_rom_smooth(&mem_pts, 4);
                draw_curve_fill(rt, &factory, &sm_cpu, pl, pt_y, pr, pb_y, accent, 0.24 * opacity);
                draw_curve_stroke(rt, &factory, &sm_mem, pl, pt_y, pr, pb_y, mem_col, 1.6);
                draw_curve_stroke(rt, &factory, &sm_cpu, pl, pt_y, pr, pb_y, accent, 2.0);
            }
        }
        y = ch_b + 6.0;
    }

    // 3. Bottom Disk C: + Uptime bar
    if (cfg.show_disk || cfg.show_uptime) && y + 18.0 <= b + 2.0 {
        let fh = (b - y).clamp(20.0, 30.0);
        if let Some(bg) = mk_brush(rt, [1.0, 1.0, 1.0, 0.04 * opacity]) {
            fill_rr(rt, rect(l, y, r, y + fh), 6.0, &bg);
        }
        if let (Ok(sf), Some(bt), Some(bm)) = (
            typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 10.5),
            mk_brush(rt, text_col),
            mk_brush(rt, muted),
        ) {
            let _ = sf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = sf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            if cfg.show_disk {
                let d_txt = if sys.disk_total_bytes > 0 {
                    format!("C盘 {:.0}%", sys.disk_percent.round())
                } else {
                    "C盘 —".to_string()
                };
                draw_text(rt, &sf, &d_txt, rect(l + 8.0, y, l + w * 0.52, y + fh), &bt, 0);
            }
            if cfg.show_uptime {
                let u_txt = if sys.has_sample {
                    format!("运行 {}", sys_monitor::format_uptime(sys.uptime_secs))
                } else {
                    "运行 —".to_string()
                };
                draw_text(rt, &sf, &u_txt, rect(l + w * 0.45, y, r - 8.0, y + fh), &bm, 1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catmull_rom_passes_through_anchors_and_is_finite() {
        let pts = [(0.0f32, 10.0f32), (50.0, 40.0), (100.0, 20.0), (150.0, 60.0)];
        let sm = catmull_rom_smooth(&pts, 8);
        assert_eq!(sm.first().copied(), Some(pts[0]));
        assert_eq!(sm.last().copied(), Some(*pts.last().unwrap()));
        for &p in &pts {
            assert!(sm.iter().any(|q| (q.0 - p.0).abs() < 1e-3 && (q.1 - p.1).abs() < 1e-3), "anchor {p:?} must be on curve");
        }
        assert!(sm.iter().all(|(x, y)| x.is_finite() && y.is_finite()));
        assert!(catmull_rom_smooth(&[pts[0]], 8).len() == 1);
        assert!(catmull_rom_smooth(&[], 8).is_empty());
    }

    #[test]
    fn layout_sections_fit_inside_card_across_combinations() {
        let base = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        let modes = [
            (LatencyDisplay::Realtime, LossDisplay::Realtime),
            (LatencyDisplay::Curve, LossDisplay::Blocks),
            (LatencyDisplay::Curve, LossDisplay::Realtime),
            (LatencyDisplay::Realtime, LossDisplay::Blocks),
        ];
        for mask in 0u8..16 {
            for (lat_mode, loss_mode) in modes {
                let mut cfg = base.clone();
                cfg.show_down_speed = (mask & 1) != 0;
                cfg.show_up_speed = (mask & 2) != 0;
                cfg.show_chart = (mask & 4) != 0;
                cfg.show_traffic = (mask & 8) != 0;
                cfg.show_local_ip = true;
                cfg.show_mac_address = true;
                cfg.show_gateway = mask & 1 != 0;
                cfg.show_latency = true;
                cfg.show_packet_loss = mask & 2 != 0;
                cfg.latency_display = lat_mode;
                cfg.loss_display = loss_mode;
                if !cfg.any_display_enabled() {
                    cfg.show_local_ip = true;
                }
                let (w, h) = clipisland_core::widgets::recommended_network_size(&cfg);
                cfg.width = w;
                cfg.height = h;
                cfg.normalize();
                let p = compute_layout(&cfg);
                let rects: Vec<(f32, f32, f32, f32)> = [p.speed_rect, p.chart_rect, p.traffic_rect, p.info_rect, p.latency_rect, p.loss_rect]
                    .into_iter()
                    .flatten()
                    .collect();
                for r in &rects {
                    assert!(r.0 >= 0.0 && r.2 <= w as f32 + 0.5, "width bounds for mask {mask}/{lat_mode:?}/{loss_mode:?}: {r:?}");
                    assert!(r.1 >= network_content_top(&cfg) - 0.1, "section must start below header for mask {mask}: {r:?}");
                    assert!(r.3 <= h as f32 + 0.5, "height bounds for mask {mask}/{lat_mode:?}/{loss_mode:?}: {r:?}");
                }
                for pair in rects.windows(2) {
                    assert!(
                        pair[1].1 >= pair[0].3 - 0.1,
                        "sections overlap for mask {mask}/{lat_mode:?}/{loss_mode:?}: {:?} vs {:?}",
                        pair[0],
                        pair[1]
                    );
                }
            }
        }
        // Old full card at the previous fixed size still lays out without overflowing.
        let mut legacy = base.clone();
        legacy.show_traffic = true;
        legacy.width = 344;
        legacy.height = 274;
        let lp = compute_layout(&legacy);
        for r in [lp.speed_rect, lp.chart_rect, lp.traffic_rect].into_iter().flatten() {
            assert!(r.3 <= 274.5, "legacy card sections stay inside: {r:?}");
        }
    }

    #[test]
    fn latency_block_colors_reflect_thresholds() {
        let accent = [0.37, 0.89, 0.63, 0.92];
        assert_eq!(latency_block_color(Some(20), accent, 0.92), accent);
        let lost = latency_block_color(None, accent, 0.92);
        assert!(lost[0] > 0.9 && lost[1] < 0.5, "lost block is red");
        let mid = latency_block_color(Some(60), accent, 0.92);
        let high = latency_block_color(Some(120), accent, 0.92);
        assert_ne!(mid, accent);
        assert_ne!(high, mid);
    }

    #[test]
    fn axis_and_badge_labels_are_human_readable() {
        assert_eq!(chart_left_axis_label(30), "-30秒");
        assert_eq!(chart_left_axis_label(60), "-1分钟");
        assert_eq!(chart_left_axis_label(300), "-5分钟");
        assert_eq!(chart_left_axis_label(3600), "-1小时");
        let mut c = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        c.cycle_hours = 24;
        assert_eq!(traffic_mode_badge(&c), "周期·24小时");
        c.traffic_mode = TrafficMode::Continuous;
        assert_eq!(traffic_mode_badge(&c), "一直累计");
    }

    #[test]
    fn split_number_unit_works() {
        assert_eq!(split_number_unit("12.50 MB/s"), ("12.50".into(), "MB/s".into()));
        assert_eq!(split_number_unit("0 B/s"), ("0".into(), "B/s".into()));
    }
}
