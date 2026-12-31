//! Shared Direct2D card content renderer for desktop cards and the settings live preview.
//!
//! Draws background, border, title header and module body at `(ox, oy)` using `cfg.width` and
//! `cfg.height`. Desktop cards and the settings detail preview call the exact same function,
//! guaranteeing pixel-consistent WYSIWYG. Typography uses `ThemePalette` / `TypographyContext`.

use crate::kubai_icons::KubaiIcon;
use crate::platform_win::d2d_kit;
use crate::platform_win::element_art::draw_element_art;
use crate::platform_win::icons;
use crate::platform_win::markdown_render::{render_markdown_box, MdRenderOutcome, MdRenderStyle};
use crate::platform_win::typography::TypographyContext;
use crate::platform_win::{island_window, net_monitor, sys_monitor, weather_monitor};
use clipisland_core::calendar::{
    build_month_grid, format_day_key, today_local_ymd, weekday_cn, CalendarDaySummary,
};
use clipisland_core::widgets::{
    format_data_size, format_speed_rate, hex_to_rgba, network_content_top, network_section_weights,
    DesktopWidgetConfig, LatencyDisplay, LossDisplay, TrafficMode, WidgetKind, WidgetLayer,
    NET_SECTION_CHART, NET_SECTION_INFO, NET_SECTION_LATENCY, NET_SECTION_LOSS, NET_SECTION_SPEED,
    NET_SECTION_TRAFFIC, NETWORK_BOTTOM_MARGIN, NETWORK_SECTION_GAP,
};
use std::collections::HashMap;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Factory, ID2D1RenderTarget, ID2D1SolidColorBrush, D2D1_CAP_STYLE_ROUND,
    D2D1_DASH_STYLE_DOT, D2D1_ELLIPSE, D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP,
};

#[derive(Debug, Clone)]
pub struct CalendarCardLive {
    pub view_year: i32,
    pub view_month: u32,
    pub sel_year: i32,
    pub sel_month: u32,
    pub sel_day: u32,
    pub month_summaries: HashMap<String, CalendarDaySummary>,
    pub sel_total_count: usize,
    pub sel_tags: Vec<String>,
    pub sel_narrative: String,
}

impl Default for CalendarCardLive {
    fn default() -> Self {
        let (y, m, d) = today_local_ymd();
        Self {
            view_year: y,
            view_month: m,
            sel_year: y,
            sel_month: m,
            sel_day: d,
            month_summaries: HashMap::new(),
            sel_total_count: 0,
            sel_tags: Vec::new(),
            sel_narrative: "当天暂无剪贴板记录".into(),
        }
    }
}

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
    /// Live local clipboard timeline calendar snapshot (for Calendar cards).
    pub calendar: CalendarCardLive,
}

/// Builds live data for a card from the shared network/system/weather/calendar caches.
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
        WidgetKind::Calendar => {
            let (y, m, d) = today_local_ymd();
            CardLiveData {
                calendar: island_window::calendar_card_live_snapshot(y, m, (y, m, d)),
                ..Default::default()
            }
        }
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

fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: l, top: t, right: r, bottom: b }
}

fn pt(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

fn is_light_bg(bg: [f32; 4]) -> bool {
    0.299 * bg[0] + 0.587 * bg[1] + 0.114 * bg[2] > 0.68
}

fn card_border_col(bg: [f32; 4], opacity: f32) -> [f32; 4] {
    if is_light_bg(bg) {
        [0.06, 0.09, 0.16, 0.11 * opacity]
    } else {
        [1.0, 1.0, 1.0, 0.10 * opacity]
    }
}

fn card_hairline_col(bg: [f32; 4], opacity: f32) -> [f32; 4] {
    if is_light_bg(bg) {
        [0.06, 0.09, 0.16, 0.08 * opacity]
    } else {
        [1.0, 1.0, 1.0, 0.08 * opacity]
    }
}

fn card_track_col(bg: [f32; 4], opacity: f32) -> [f32; 4] {
    if is_light_bg(bg) {
        [0.06, 0.09, 0.16, 0.09 * opacity]
    } else {
        [1.0, 1.0, 1.0, 0.10 * opacity]
    }
}

unsafe fn mk_brush(rt: &ID2D1RenderTarget, rgba: [f32; 4]) -> Option<ID2D1SolidColorBrush> {
    d2d_kit::cached_brush(rt, rgba)
}

fn ui_fmt(
    typo: &TypographyContext,
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
) -> Result<IDWriteTextFormat, ()> {
    d2d_kit::cached_text_format(
        typo,
        d2d_kit::ui_font_kind(weight),
        size,
        d2d_kit::CachedAlign::Leading,
        false,
    )
    .ok_or(())
}

fn ui_fmt_wrap(
    typo: &TypographyContext,
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
) -> Result<IDWriteTextFormat, ()> {
    d2d_kit::cached_text_format(
        typo,
        d2d_kit::ui_font_kind(weight),
        size,
        d2d_kit::CachedAlign::Leading,
        true,
    )
    .ok_or(())
}

fn mono_fmt(typo: &TypographyContext, size: f32) -> Result<IDWriteTextFormat, ()> {
    d2d_kit::cached_text_format(
        typo,
        d2d_kit::CachedFontKind::Mono,
        size,
        d2d_kit::CachedAlign::Leading,
        false,
    )
    .ok_or(())
}

unsafe fn fill_rr(rt: &ID2D1RenderTarget, r: D2D_RECT_F, rad: f32, brush: &ID2D1SolidColorBrush) {
    rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: rad, radiusY: rad }, brush);
}

unsafe fn draw_solid_ticks(
    rt: &ID2D1RenderTarget,
    l: f32,
    y: f32,
    r: f32,
    h: f32,
    pct: f32,
    active_col: [f32; 4],
    track_col: [f32; 4],
    count: usize,
) {
    let n = count.max(1);
    let gap = 2.5f32;
    let total_w = (r - l).max(8.0);
    let tick_w = ((total_w - gap * (n as f32 - 1.0)) / n as f32).max(1.5);
    let lit = ((pct.clamp(0.0, 100.0) / 100.0) * n as f32).round() as usize;
    let (Some(b_on), Some(b_off)) = (mk_brush(rt, active_col), mk_brush(rt, track_col)) else {
        return;
    };
    for i in 0..n {
        let x = l + i as f32 * (tick_w + gap);
        fill_rr(rt, rect(x, y, x + tick_w, y + h), 1.0, if i < lit { &b_on } else { &b_off });
    }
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
    d2d_kit::draw_text_clipped(rt, fmt, text, rect, brush);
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
    if let Ok(nf) = mono_fmt(typo, num_size) {
        let _ = nf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = nf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        draw_text(rt, &nf, num_text, rect(x, y, x + 200.0, bottom), num_brush, 0);
    }
    let unit_x = x + num_text.chars().count() as f32 * num_size * 0.62 + 6.0;
    if let Ok(uf) = ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, unit_size) {
        let _ = uf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = uf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        draw_text(rt, &uf, unit_text, rect(unit_x, y + (num_size - unit_size) * 0.85, unit_x + 100.0, bottom), unit_brush, 0);
    }
}

fn upload_curve_color(bg: [f32; 4], opacity: f32) -> [f32; 4] {
    if is_light_bg(bg) {
        [0.85, 0.47, 0.02, opacity.clamp(0.0, 1.0)]
    } else {
        [0.90, 0.64, 0.36, opacity.clamp(0.0, 1.0)]
    }
}

fn secondary_metric_color(bg: [f32; 4], opacity: f32) -> [f32; 4] {
    if is_light_bg(bg) {
        [0.06, 0.62, 0.45, opacity.clamp(0.0, 1.0)]
    } else {
        [0.22, 0.76, 0.51, opacity.clamp(0.0, 1.0)]
    }
}

const CURVE_PEAK_ROW_H: f32 = 17.0;
const CURVE_AXIS_H: f32 = 14.0;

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

/// Draws the speed history chart: clean peak header, overshoot-free monotone smooth curves,
/// perceptual vertical scaling, subtle dotted reference lines, and clean time axis.
unsafe fn draw_curve_panel(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    live: &CardLiveData,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    bg_col: [f32; 4],
    accent: [f32; 4],
    text_col: [f32; 4],
    title_col: [f32; 4],
) {
    let _ = text_col;
    let opacity = cfg.opacity.clamp(0.0, 1.0);
    let up_col = upload_curve_color(bg_col, opacity);
    let hairline = card_hairline_col(bg_col, opacity);
    let w = (r - l).max(10.0);
    let pts_raw = &live.window_points;
    let max_down = pts_raw.iter().map(|(_, d, _)| (*d as f64).max(0.0)).fold(0.0f64, f64::max);
    let max_up = pts_raw.iter().map(|(_, _, u)| (*u as f64).max(0.0)).fold(0.0f64, f64::max);

    // Clean peak header row (no decorative dots)
    let header_fs = 10.0f32;
    if let Ok(hf) = ui_fmt(typo, DWRITE_FONT_WEIGHT_SEMI_BOLD, header_fs) {
        let _ = hf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = hf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let mid = l + w * 0.5;
        let peak_down = if pts_raw.is_empty() { "—".to_string() } else { format_speed_rate(max_down, cfg.speed_unit) };
        let peak_up = if pts_raw.is_empty() { "—".to_string() } else { format_speed_rate(max_up, cfg.speed_unit) };
        if let Some(b_d) = mk_brush(rt, accent) {
            draw_text(rt, &hf, &format!("↓ 峰值 {peak_down}"), rect(l, t, mid - 4.0, t + header_fs * 1.6), &b_d, 0);
        }
        if let Some(b_u) = mk_brush(rt, up_col) {
            draw_text(rt, &hf, &format!("↑ 峰值 {peak_up}"), rect(mid + 4.0, t, r, t + header_fs * 1.6), &b_u, 1);
        }
    }

    let panel_t = t + CURVE_PEAK_ROW_H;
    let panel_b = (b - 2.0).max(panel_t + 26.0);
    let axis_h = CURVE_AXIS_H.min((panel_b - panel_t) * 0.30).max(11.0);
    let plot_t = panel_t + 4.0;
    let plot_b = (panel_b - axis_h - 1.0).max(plot_t + 8.0);
    let plot_l = l;
    let plot_r = r;
    let plot_w = (plot_r - plot_l).max(8.0);
    let plot_h = (plot_b - plot_t).max(8.0);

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
        if let Some(b_grid) = mk_brush(rt, hairline) {
            for frac in [0.33f32, 0.67] {
                let gy = plot_t + plot_h * frac;
                rt.DrawLine(pt(plot_l, gy), pt(plot_r, gy), &b_grid, 1.0, dash.as_ref());
            }
            rt.DrawLine(pt(plot_l, plot_b), pt(plot_r, plot_b), &b_grid, 1.0, None);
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
            draw_curve_stroke(rt, &factory, &smooth_u, plot_l, plot_t, plot_r, plot_b, up_col, 1.5);
        }
        if down_pts.len() >= 2 {
            let smooth_d = catmull_rom_smooth(&down_pts, 6);
            draw_curve_stroke(rt, &factory, &smooth_d, plot_l, plot_t, plot_r, plot_b, accent, 1.9);
        }
    }

    // Time axis labels at the bottom of the panel
    let font_size = 9.5f32;
    if let (Ok(tf), Some(b_tc)) = (
        ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, font_size),
        mk_brush(rt, [title_col[0], title_col[1], title_col[2], title_col[3] * 0.80]),
    ) {
        let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        draw_text(rt, &tf, &chart_left_axis_label(cfg.chart_window_secs), rect(plot_l, plot_b + 2.0, l + w * 0.5, panel_b), &b_tc, 0);
        draw_text(rt, &tf, "现在", rect(r - 60.0, plot_b + 2.0, plot_r, panel_b), &b_tc, 1);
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
    bg_col: [f32; 4],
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
    let hairline = card_hairline_col(bg_col, opacity);
    if let Some(b_h) = mk_brush(rt, hairline) {
        rt.DrawLine(pt(l, t), pt(r, t), &b_h, 1.0, None);
    }
    let row_h = ((b - t) / rows.len() as f32).max(10.0);
    let fs = (row_h * 0.52).clamp(9.5, 12.5);
    let label_w = 64.0f32.min((r - l) * 0.30);
    let Ok(f) = ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, fs) else { return };
    let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
    let muted = [title_col[0], title_col[1], title_col[2], title_col[3] * 0.85];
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
            if let Some(b_h) = mk_brush(rt, hairline) {
                rt.DrawLine(pt(l, ry), pt(r, ry), &b_h, 1.0, None);
            }
        }
        let ty = ry + ((row_h - fs * 1.45) * 0.5).max(1.0);
        draw_text(rt, &f, label, rect(l, ty, l + label_w, ry + row_h), &b_lbl, 0);
        let val_col = if value == "—" { &b_dim } else { &b_val };
        draw_text(rt, &f, value, rect(l + label_w, ty, r, ry + row_h), val_col, 1);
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
    bg_col: [f32; 4],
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
            ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, label_fs),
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

    // Curve history: header with current value and peak, then the flat latency curve.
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
    if let Ok(hf) = ui_fmt(typo, DWRITE_FONT_WEIGHT_SEMI_BOLD, header_fs) {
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
    draw_latency_curve(rt, typo, pl, cfg, l, body_t, r, b, bg_col, title_col, opacity);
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
    bg_col: [f32; 4],
    title_col: [f32; 4],
    opacity: f32,
) {
    let w = (r - l).max(8.0);
    let h = (b - t).max(8.0);
    let hairline = card_hairline_col(bg_col, opacity);
    if let Some(grid) = mk_brush(rt, hairline) {
        rt.DrawLine(pt(l, t + h * 0.5), pt(r, t + h * 0.5), &grid, 1.0, None);
        rt.DrawLine(pt(l, b - 1.5), pt(r, b - 1.5), &grid, 1.0, None);
    }
    if pl.history.is_empty() {
        if let (Ok(nf), Some(nb)) = (
            ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, 10.0),
            mk_brush(rt, [title_col[0], title_col[1], title_col[2], title_col[3] * 0.65]),
        ) {
            let _ = nf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            draw_text(rt, &nf, "等待探测数据…", rect(l + 4.0, t, r - 4.0, b), &nb, 2);
        }
        return;
    }
    let plot_l = l + 2.0;
    let plot_r = r - 2.0;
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
    let line_col = upload_curve_color(bg_col, opacity);
    if let Ok(factory) = rt.GetFactory() {
        for seg in &segments {
            if seg.len() >= 2 {
                let smooth = catmull_rom_smooth(seg, 4);
                draw_curve_stroke(rt, &factory, &smooth, plot_l, plot_t, plot_r, plot_b, line_col, 1.8);
            } else if let Some(&(sx, sy)) = seg.first() {
                if let Some(b) = mk_brush(rt, line_col) {
                    rt.FillEllipse(
                        &D2D1_ELLIPSE { point: pt(sx.clamp(plot_l, plot_r), sy.clamp(plot_t, plot_b)), radiusX: 1.8, radiusY: 1.8 },
                        &b,
                    );
                }
            }
        }
    }
    // Lost probes are marked as crisp red dashes along the baseline (the line breaks at gaps).
    if let Some(b) = mk_brush(rt, [0.90, 0.30, 0.30, opacity]) {
        for x in lost_x.iter().take(240) {
            let cx = x.clamp(plot_l, plot_r);
            fill_rr(rt, rect(cx - 1.5, plot_b - 3.0, cx + 1.5, plot_b), 1.0, &b);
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
    bg_col: [f32; 4],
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
            ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, label_fs),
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
            [0.90, 0.36, 0.30, opacity]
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
    if let Ok(hf) = ui_fmt(typo, DWRITE_FONT_WEIGHT_SEMI_BOLD, header_fs) {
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
    draw_loss_blocks(rt, pl, l, body_t, r, b, bg_col, accent, opacity);
}

unsafe fn draw_loss_blocks(
    rt: &ID2D1RenderTarget,
    pl: &net_monitor::ProbeLive,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    bg_col: [f32; 4],
    accent: [f32; 4],
    opacity: f32,
) {
    let slots = 30usize;
    let gap = 2.0f32;
    let inner_w = (r - l).max(8.0);
    let slot_w = ((inner_w - gap * (slots as f32 - 1.0)) / slots as f32).max(2.0);
    let top = t + 4.0;
    let bot = b - 4.0;
    if bot <= top + 2.0 {
        return;
    }
    let track = card_track_col(bg_col, opacity);
    let blocks = &pl.blocks;
    let start_slot = slots.saturating_sub(blocks.len());
    for i in 0..slots {
        let x = l + i as f32 * (slot_w + gap);
        let sample = if i >= start_slot { blocks.get(i - start_slot) } else { None };
        let color = match sample {
            Some(Some(_)) if pl.has_sample => [accent[0], accent[1], accent[2], opacity],
            Some(None) if pl.has_sample => [0.90, 0.30, 0.30, opacity],
            _ => track,
        };
        if let Some(b) = mk_brush(rt, color) {
            fill_rr(rt, rect(x, top, x + slot_w, bot), 1.5, &b);
        }
    }
}

/// Rich-text formatting operations shared between the desktop sticky card top bar and Settings editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StickyFormatOp {
    Bold,
    Italic,
    Strike,
    Heading,
    Bullet,
    Todo,
    Code,
    Link,
}

/// Curated 5-color quick-switch sticky note themes `(label, bg_hex, text_hex, accent_hex)`.
pub const STICKY_QUICK_THEMES: &[(&str, &str, &str, &str)] = &[
    ("深邃黑曜", "#181A1F", "#F3F4F6", "#5B9BF8"),
    ("暖阳便签", "#FEF3C7", "#292524", "#D97706"),
    ("清新薄荷", "#DCFCE7", "#14532D", "#16A34A"),
    ("晴空浅蓝", "#DBEAFE", "#1E3A8A", "#2563EB"),
    ("柔雾樱粉", "#FCE7F3", "#831843", "#DB2777"),
];

/// Draws a crisp Direct2D vector/typographic rich-text formatting icon centered inside `box_r`.
pub unsafe fn draw_rich_format_glyph(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    box_r: D2D_RECT_F,
    op: StickyFormatOp,
    fg: &ID2D1SolidColorBrush,
    accent: &ID2D1SolidColorBrush,
) {
    let cx = (box_r.left + box_r.right) * 0.5;
    let cy = (box_r.top + box_r.bottom) * 0.5;
    match op {
        StickyFormatOp::Bold => {
            if let Some(fmt) = d2d_kit::cached_text_format(
                typo,
                d2d_kit::CachedFontKind::UiBold,
                12.0,
                d2d_kit::CachedAlign::CenterMiddle,
                false,
            ) {
                d2d_kit::draw_text_clipped(rt, &fmt, "B", box_r, fg);
            }
        }
        StickyFormatOp::Italic => {
            // Crisp slanted serif italic "I"
            rt.DrawLine(pt(cx - 2.0, cy - 4.5), pt(cx + 3.0, cy - 4.5), fg, 1.3, None);
            rt.DrawLine(pt(cx + 0.8, cy - 4.5), pt(cx - 0.8, cy + 4.5), fg, 1.4, None);
            rt.DrawLine(pt(cx - 3.0, cy + 4.5), pt(cx + 2.0, cy + 4.5), fg, 1.3, None);
        }
        StickyFormatOp::Strike => {
            if let Some(fmt) = d2d_kit::cached_text_format(
                typo,
                d2d_kit::CachedFontKind::UiSemiBold,
                11.5,
                d2d_kit::CachedAlign::CenterMiddle,
                false,
            ) {
                d2d_kit::draw_text_clipped(rt, &fmt, "S", box_r, fg);
            }
            rt.DrawLine(pt(cx - 5.0, cy + 0.2), pt(cx + 5.0, cy + 0.2), fg, 1.25, None);
        }
        StickyFormatOp::Heading => {
            if let Some(fmt) = d2d_kit::cached_text_format(
                typo,
                d2d_kit::CachedFontKind::UiBold,
                11.5,
                d2d_kit::CachedAlign::CenterMiddle,
                false,
            ) {
                d2d_kit::draw_text_clipped(rt, &fmt, "H", box_r, fg);
            }
        }
        StickyFormatOp::Bullet => {
            for dy in [-3.0f32, 3.0] {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: pt(cx - 4.5, cy + dy),
                        radiusX: 1.3,
                        radiusY: 1.3,
                    },
                    fg,
                );
                rt.DrawLine(pt(cx - 1.5, cy + dy), pt(cx + 5.5, cy + dy), fg, 1.35, None);
            }
        }
        StickyFormatOp::Todo => {
            let rr = D2D1_ROUNDED_RECT {
                rect: rect(cx - 5.0, cy - 5.0, cx + 5.0, cy + 5.0),
                radiusX: 2.2,
                radiusY: 2.2,
            };
            rt.DrawRoundedRectangle(&rr, accent, 1.35, None);
            rt.DrawLine(pt(cx - 2.6, cy + 0.1), pt(cx - 0.5, cy + 2.3), accent, 1.4, None);
            rt.DrawLine(pt(cx - 0.5, cy + 2.3), pt(cx + 2.9, cy - 2.2), accent, 1.4, None);
        }
        StickyFormatOp::Code => {
            // Crisp `< >` code brackets
            rt.DrawLine(pt(cx - 2.2, cy - 3.6), pt(cx - 5.6, cy), fg, 1.35, None);
            rt.DrawLine(pt(cx - 5.6, cy), pt(cx - 2.2, cy + 3.6), fg, 1.35, None);
            rt.DrawLine(pt(cx + 2.2, cy - 3.6), pt(cx + 5.6, cy), fg, 1.35, None);
            rt.DrawLine(pt(cx + 5.6, cy), pt(cx + 2.2, cy + 3.6), fg, 1.35, None);
            rt.DrawLine(pt(cx + 1.1, cy - 4.0), pt(cx - 1.1, cy + 4.0), fg, 1.15, None);
        }
        StickyFormatOp::Link => {
            let l_pill = D2D1_ROUNDED_RECT {
                rect: rect(cx - 6.0, cy - 2.6, cx + 0.6, cy + 2.6),
                radiusX: 2.4,
                radiusY: 2.4,
            };
            let r_pill = D2D1_ROUNDED_RECT {
                rect: rect(cx - 0.6, cy - 2.6, cx + 6.0, cy + 2.6),
                radiusX: 2.4,
                radiusY: 2.4,
            };
            rt.DrawRoundedRectangle(&l_pill, fg, 1.25, None);
            rt.DrawRoundedRectangle(&r_pill, fg, 1.25, None);
        }
    }
}

/// Live desktop card rendering options (Markdown scroll, in-place edit state, and hover controls).
#[derive(Clone, Copy, Debug, Default)]
pub struct StickyRenderOpts {
    pub scroll_y: f32,
    pub editing_in_place: bool,
    pub card_hovered: bool,
    pub close_hovered: bool,
    pub pin_hovered: bool,
    pub fmt_hovered: Option<StickyFormatOp>,
}

fn sticky_display_header_title(cfg: &DesktopWidgetConfig) -> String {
    if let Some(h1) = clipisland_core::markdown::extract_h1_title(&cfg.body) {
        let t = cfg.title.trim();
        if t.is_empty() || t == "便签" || t.eq_ignore_ascii_case(&h1) {
            return h1;
        }
    }
    cfg.effective_title()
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
    let _ = draw_card_core(
        rt,
        typo,
        cfg,
        live,
        ox,
        oy,
        selected_element,
        StickyRenderOpts::default(),
    );
}

/// Desktop card draw returning Sticky Note Markdown layout metrics and hit regions in card-local DIPs.
pub unsafe fn draw_card_sticky(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    live: &CardLiveData,
    ox: f32,
    oy: f32,
    sticky: StickyRenderOpts,
) -> MdRenderOutcome {
    draw_card_core(rt, typo, cfg, live, ox, oy, None, sticky)
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_card_core(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    live: &CardLiveData,
    ox: f32,
    oy: f32,
    selected_element: Option<usize>,
    sticky: StickyRenderOpts,
) -> MdRenderOutcome {
    let mut md_outcome = MdRenderOutcome::default();
    let opacity = cfg.opacity.clamp(0.0, 1.0);
    let card_w = cfg.width as f32;
    let card_h = cfg.height as f32;
    let radius = (cfg.corner_radius as f32).min(card_w * 0.5).min(card_h * 0.5).max(0.0);

    let title_col = hex_to_rgba(&cfg.title_color, [0.55, 0.57, 0.62], opacity);
    let text_col = hex_to_rgba(&cfg.text_color, [0.96, 0.96, 0.97], opacity);
    let accent = hex_to_rgba(&cfg.accent_color, [0.36, 0.61, 0.97], opacity);
    let bg_col = hex_to_rgba(&cfg.bg_color, [0.08, 0.08, 0.09], opacity);
    let border_col = if sticky.editing_in_place && cfg.kind.is_sticky_note() {
        [accent[0], accent[1], accent[2], (0.72 * opacity).clamp(0.25, 0.95)]
    } else {
        card_border_col(bg_col, opacity)
    };
    let hairline_col = card_hairline_col(bg_col, opacity);

    typo.apply_render_target_tuning(rt, !is_light_bg(bg_col));

    let Some(b_bg) = mk_brush(rt, bg_col) else {
        return md_outcome;
    };
    let panel = D2D1_ROUNDED_RECT { rect: rect(ox, oy, ox + card_w, oy + card_h), radiusX: radius, radiusY: radius };
    rt.FillRoundedRectangle(&panel, &b_bg);
    if let Some(b_bd) = mk_brush(rt, border_col) {
        let stroke_w = if sticky.editing_in_place && cfg.kind.is_sticky_note() { 1.5 } else { 1.0 };
        rt.DrawRoundedRectangle(&panel, &b_bd, stroke_w, None);
    }

    let plan = compute_layout(cfg);
    let cl = ox + plan.content_left;
    let cr = ox + plan.content_right;
    let has_header = !cfg.title.trim().is_empty() && !cfg.kind.is_calendar();
    let sticky_hdr = if cfg.kind.is_sticky_note() {
        Some(sticky_display_header_title(cfg))
    } else {
        None
    };
    let sticky_todo_counts = if cfg.kind.is_sticky_note() {
        let (mut done, mut total) = (0usize, 0usize);
        for line in cfg.body.lines() {
            let tr = line.trim_start();
            if tr.starts_with("- [x] ") || tr.starts_with("- [X] ") {
                done += 1;
                total += 1;
            } else if tr.starts_with("- [ ] ") {
                total += 1;
            }
        }
        (done, total)
    } else {
        (0, 0)
    };

    // Clean pure-typography header band — switches to top rich-text formatting icon bar while
    // editing a Sticky Note in-place.
    if has_header {
        if cfg.kind.is_sticky_note() && sticky.editing_in_place {
            let fmt_btns = sticky_format_bar_rects(cfg);
            let b_fg = mk_brush(rt, [text_col[0], text_col[1], text_col[2], text_col[3] * 0.85]);
            let b_acc = mk_brush(rt, [accent[0], accent[1], accent[2], accent[3] * 0.95]);
            let b_bg_soft = mk_brush(rt, [text_col[0], text_col[1], text_col[2], 0.06 * opacity]);
            let b_bg_hov = mk_brush(rt, [accent[0], accent[1], accent[2], 0.20 * opacity]);
            if let (Some(ref fg), Some(ref acc)) = (b_fg, b_acc) {
                for (r, op) in fmt_btns {
                    let dr = rect(ox + r.0, oy + r.1, ox + r.2, oy + r.3);
                    let rr = D2D1_ROUNDED_RECT {
                        rect: dr,
                        radiusX: 5.0,
                        radiusY: 5.0,
                    };
                    if sticky.fmt_hovered == Some(op) {
                        if let Some(ref bh) = b_bg_hov {
                            rt.FillRoundedRectangle(&rr, bh);
                        }
                    } else if let Some(ref bs) = b_bg_soft {
                        rt.FillRoundedRectangle(&rr, bs);
                    }
                    draw_rich_format_glyph(rt, typo, dr, op, fg, acc);
                }
            }
        } else {
            let title_top = oy + 19.0;
            let title_line_h = cfg.title_size * 1.8;
            if let Ok(tf) = ui_fmt(typo, DWRITE_FONT_WEIGHT_SEMI_BOLD, cfg.title_size) {
                let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                if let Some(b_t) = mk_brush(rt, title_col) {
                    let header_title = if cfg.kind.is_weather() && live.weather.ready && !live.weather.city.is_empty() {
                        format!("{} · {}", live.weather.city, live.weather.condition_label)
                    } else if let Some(ref sh) = sticky_hdr {
                        sh.clone()
                    } else {
                        cfg.effective_title()
                    };
                    draw_text(rt, &tf, &header_title, rect(cl, title_top, cr - 96.0, title_top + title_line_h), &b_t, 0);
                }
            }
            let header_right: Option<String> = match cfg.kind {
                WidgetKind::Network => Some(if cfg.show_traffic {
                    traffic_mode_badge(cfg)
                } else {
                    let sec = cfg.refresh_interval_ms as f32 / 1000.0;
                    format!("{sec:.1}s")
                }),
                WidgetKind::SystemMonitor if cfg.show_uptime => {
                    if live.sys.has_sample {
                        Some(format!("运行 {}", sys_monitor::format_uptime(live.sys.uptime_secs)))
                    } else {
                        None
                    }
                }
                WidgetKind::StickyNote => {
                    let (done, total) = sticky_todo_counts;
                    if total > 0 { Some(format!("{done}/{total}")) } else { None }
                }
                WidgetKind::Weather => Some(if cfg.weather_fahrenheit { "°F".to_string() } else { "°C".to_string() }),
                _ => None,
            };
            if let Some(badge) = header_right {
                if let (Ok(bf), Some(b_btxt)) = (
                    ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, 11.0),
                    mk_brush(rt, [title_col[0], title_col[1], title_col[2], title_col[3] * 0.90]),
                ) {
                    let _ = bf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                    let _ = bf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                    let shift = if sticky.card_hovered {
                        if card_pin_btn_rect_local(cfg).is_some() {
                            52.0
                        } else if card_close_btn_rect_local(cfg).is_some() {
                            26.0
                        } else {
                            0.0
                        }
                    } else {
                        0.0
                    };
                    let badge_right = cr - shift;
                    draw_text(rt, &bf, &badge, rect(badge_right - 104.0, title_top + 1.0, badge_right, title_top + title_line_h), &b_btxt, 1);
                }
            }
        }
        // Subtle 1px structural hairline between header and body (+ 2px todo progress fill).
        let sep_y = oy + network_content_top(cfg) - 7.5;
        if let Some(b_sep) = mk_brush(rt, hairline_col) {
            rt.DrawLine(pt(cl, sep_y), pt(cr, sep_y), &b_sep, 1.0, None);
        }
        let (done, total) = sticky_todo_counts;
        if total > 0 && !sticky.editing_in_place {
            let frac = (done as f32 / total as f32).clamp(0.0, 1.0);
            if frac > 0.001 {
                let prog_col = if done == total {
                    [0.16, 0.72, 0.42, 0.85 * opacity]
                } else {
                    [accent[0], accent[1], accent[2], 0.85 * opacity]
                };
                if let Some(b_prog) = mk_brush(rt, prog_col) {
                    let prog_w = ((cr - cl) * frac).max(4.0);
                    let prr = D2D1_ROUNDED_RECT {
                        rect: rect(cl, sep_y - 1.0, cl + prog_w, sep_y + 1.0),
                        radiusX: 1.0,
                        radiusY: 1.0,
                    };
                    rt.FillRoundedRectangle(&prr, &b_prog);
                }
            }
        }
    }

    match cfg.kind {
        WidgetKind::Text => {
            let body_top = if !has_header { oy + 20.0 } else { oy + network_content_top(cfg) };
            let bottom = oy + card_h - 18.0;
            if bottom > body_top + 6.0 && !cfg.body.is_empty() {
                if let (Ok(bf), Some(b_txt)) = (
                    ui_fmt_wrap(typo, DWRITE_FONT_WEIGHT_SEMI_BOLD, cfg.body_size),
                    mk_brush(rt, text_col),
                ) {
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
            let up_col = upload_curve_color(bg_col, opacity);

            if let Some((sl, st_local, sr, sb_local)) = plan.speed_rect {
                let sl_x = ox + sl;
                let sr_x = ox + sr;
                let st = oy + st_local;
                let sb = oy + sb_local;
                let both = cfg.show_down_speed && cfg.show_up_speed;
                let sec_h = (sb - st).max(26.0);
                let mid_x = sl_x + (sr_x - sl_x) * 0.5;
                let pad_t = (sec_h * 0.06).clamp(1.0, 4.0);
                let label_row = (label_size * 1.35).min(sec_h * 0.36);
                let value_top = st + pad_t + label_row;
                let avail_h = (sb - pad_t - value_top).max(12.0);
                let num_size = (cfg.body_size * 0.80 * (sec_h / 50.0).clamp(0.55, 1.12))
                    .min(avail_h / 1.10)
                    .clamp(12.0, 28.0);
                let unit_size = (num_size * 0.46).clamp(9.0, 12.5);

                // Open-air dual column split by a crisp 1px vertical hairline (no nested boxes, no dots).
                if both {
                    if let Some(b_div) = mk_brush(rt, hairline_col) {
                        rt.DrawLine(pt(mid_x, st + 2.0), pt(mid_x, sb - 2.0), &b_div, 1.0, None);
                    }
                }
                if let Ok(lf) = ui_fmt(typo, DWRITE_FONT_WEIGHT_SEMI_BOLD, label_size) {
                    let _ = lf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                    let _ = lf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                    if cfg.show_down_speed {
                        let dr = if both { mid_x - 8.0 } else { sr_x };
                        if let Some(b_m) = mk_brush(rt, accent) {
                            draw_text(rt, &lf, "↓ 下载", rect(sl_x, st + pad_t, dr, st + pad_t + label_row + 2.0), &b_m, 0);
                        }
                    }
                    if cfg.show_up_speed {
                        let ux = if both { mid_x + 12.0 } else { sl_x };
                        if let Some(b_m) = mk_brush(rt, up_col) {
                            draw_text(rt, &lf, "↑ 上传", rect(ux, st + pad_t, sr_x, st + pad_t + label_row + 2.0), &b_m, 0);
                        }
                    }
                }
                if let (Some(b_num), Some(b_unit)) = (mk_brush(rt, text_col), mk_brush(rt, title_col)) {
                    if cfg.show_down_speed {
                        let (dn, du) = split_number_unit(&format_speed_rate(live.down_bps, cfg.speed_unit));
                        draw_value_unit(rt, typo, &dn, &du, num_size, unit_size, sl_x, value_top, sb, &b_num, &b_unit);
                    }
                    if cfg.show_up_speed {
                        let (un, uu) = split_number_unit(&format_speed_rate(live.up_bps, cfg.speed_unit));
                        let ux = if both { mid_x + 12.0 } else { sl_x };
                        draw_value_unit(rt, typo, &un, &uu, num_size, unit_size, ux, value_top, sb, &b_num, &b_unit);
                    }
                }
            }

            if let Some((tl, tt, tr, tb)) = plan.chart_rect {
                draw_curve_panel(rt, typo, cfg, live, ox + tl, oy + tt, ox + tr, oy + tb, bg_col, accent, text_col, title_col);
            }

            if let Some((fl, ft_local, fr, fb_local)) = plan.traffic_rect {
                let fx = ox + fl;
                let fxr = ox + fr;
                let ft = oy + ft_local;
                let fb = oy + fb_local;
                let sec_h = (fb - ft).max(34.0);
                // Hairline divider above traffic section when another section precedes it.
                if plan.speed_rect.is_some() || plan.chart_rect.is_some() {
                    if let Some(b_hair) = mk_brush(rt, hairline_col) {
                        let hy = ft - 4.0 * (sec_h / 68.0).clamp(0.4, 1.0);
                        rt.DrawLine(pt(fx, hy), pt(fxr, hy), &b_hair, 1.0, None);
                    }
                }
                let col_w = (fxr - fx) * 0.5;
                let num_size = (cfg.body_size * 0.64 * (sec_h / 68.0).clamp(0.6, 1.05)).clamp(13.0, 22.0);
                let unit_size = (num_size * 0.5).clamp(9.5, 13.0);
                let lbl_size = 10.5f32;
                if let Ok(lf) = ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, lbl_size) {
                    let _ = lf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                    let _ = lf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                    if let Some(b_d) = mk_brush(rt, accent) {
                        draw_text(rt, &lf, "↓ 下载量", rect(fx, ft, fx + col_w, ft + lbl_size * 1.45), &b_d, 0);
                    }
                    if let Some(b_u) = mk_brush(rt, up_col) {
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
                    ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, total_fs),
                    mk_brush(rt, accent),
                ) {
                    let _ = pf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                    let _ = pf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                    draw_text(rt, &pf, &total_str, rect(fx, total_top, fxr, total_top + total_fs * 1.7), &b_tot, 0);
                }
            }

            if let Some((il, it, ir, ib)) = plan.info_rect {
                draw_info_panel(rt, typo, cfg, live, ox + il, oy + it, ox + ir, oy + ib, bg_col, text_col, title_col, opacity);
            }

            if let Some((ll, lt, lr, lb)) = plan.latency_rect {
                draw_latency_panel(rt, typo, cfg, live, ox + ll, oy + lt, ox + lr, oy + lb, bg_col, text_col, title_col);
            }
            if let Some((xl, xt, xr, xb)) = plan.loss_rect {
                draw_loss_panel(rt, typo, cfg, live, ox + xl, oy + xt, ox + xr, oy + xb, bg_col, accent, text_col, title_col);
            }
        }
        WidgetKind::Weather => {
            draw_weather_card(rt, typo, cfg, &live.weather, cl, oy + network_content_top(cfg), cr, oy + card_h - 14.0, bg_col, accent, text_col, title_col, opacity);
        }
        WidgetKind::StickyNote => {
            let body_top = oy + network_content_top(cfg);
            let body_bottom = oy + sticky_body_bottom(cfg);
            if !sticky.editing_in_place {
                let mut out = draw_sticky_note_card(
                    rt,
                    typo,
                    cfg,
                    sticky_hdr.as_deref(),
                    cl,
                    body_top,
                    cr,
                    body_bottom,
                    sticky.scroll_y,
                    bg_col,
                    accent,
                    text_col,
                    title_col,
                    opacity,
                );
                // Convert hit regions from surface DIPs back to card-local DIPs.
                for (r, _) in &mut out.hit_regions {
                    r.left -= ox;
                    r.top -= oy;
                    r.right -= ox;
                    r.bottom -= oy;
                }
                md_outcome = out;
            }
            draw_sticky_action_buttons(
                rt,
                typo,
                cfg,
                ox,
                oy,
                accent,
                text_col,
                opacity,
                sticky.editing_in_place,
            );
        }
        WidgetKind::SystemMonitor => {
            draw_system_monitor_card(rt, typo, cfg, &live.sys, cl, oy + network_content_top(cfg), cr, oy + card_h - 14.0, bg_col, accent, text_col, title_col, opacity, !has_header);
        }
        WidgetKind::Calendar => {
            draw_calendar_card(
                rt,
                typo,
                cfg,
                &live.calendar,
                ox,
                oy,
                bg_col,
                accent,
                text_col,
                title_col,
                hairline_col,
                opacity,
            );
        }
    }
    if sticky.card_hovered && !sticky.editing_in_place {
        if let Some(pb) = card_pin_btn_rect_local(cfg) {
            let is_topmost = cfg.layer == WidgetLayer::TopMost;
            let rr = D2D1_ROUNDED_RECT {
                rect: rect(ox + pb.0, oy + pb.1, ox + pb.2, oy + pb.3),
                radiusX: 6.0,
                radiusY: 6.0,
            };
            let bg = if is_topmost {
                [accent[0], accent[1], accent[2], if sticky.pin_hovered { 0.28 } else { 0.18 } * opacity]
            } else if sticky.pin_hovered {
                [text_col[0], text_col[1], text_col[2], 0.14 * opacity]
            } else {
                [text_col[0], text_col[1], text_col[2], 0.08 * opacity]
            };
            let fg = if is_topmost {
                [accent[0], accent[1], accent[2], 0.95 * opacity]
            } else if sticky.pin_hovered {
                [text_col[0], text_col[1], text_col[2], 0.92 * opacity]
            } else {
                [text_col[0], text_col[1], text_col[2], 0.65 * opacity]
            };
            if let Some(b_bg) = mk_brush(rt, bg) {
                rt.FillRoundedRectangle(&rr, &b_bg);
            }
            if let Some(b_fg) = mk_brush(rt, fg) {
                icons::draw_kubai_icon(
                    rt,
                    KubaiIcon::Pin,
                    ox + pb.0 + 4.5,
                    oy + pb.1 + 4.5,
                    13.0,
                    &b_fg,
                    None,
                    is_topmost,
                );
            }
        }
        if let Some(cb) = card_close_btn_rect_local(cfg) {
            let rr = D2D1_ROUNDED_RECT {
                rect: rect(ox + cb.0, oy + cb.1, ox + cb.2, oy + cb.3),
                radiusX: 6.0,
                radiusY: 6.0,
            };
            let bg = if sticky.close_hovered {
                [0.94, 0.27, 0.27, 0.22 * opacity]
            } else {
                [text_col[0], text_col[1], text_col[2], 0.08 * opacity]
            };
            let fg = if sticky.close_hovered {
                [0.96, 0.34, 0.34, 0.95 * opacity]
            } else {
                [text_col[0], text_col[1], text_col[2], 0.65 * opacity]
            };
            if let Some(b_bg) = mk_brush(rt, bg) {
                rt.FillRoundedRectangle(&rr, &b_bg);
            }
            if let Some(b_fg) = mk_brush(rt, fg) {
                let cx = ox + (cb.0 + cb.2) * 0.5;
                let cy = oy + (cb.1 + cb.3) * 0.5;
                let r = 4.0;
                rt.DrawLine(pt(cx - r, cy - r), pt(cx + r, cy + r), &b_fg, 1.4, None);
                rt.DrawLine(pt(cx + r, cy - r), pt(cx - r, cy + r), &b_fg, 1.4, None);
            }
        }
    }
    md_outcome
}

/// Top-right hover close (`×`) button rectangle `(left, top, right, bottom)` in card-local DIPs.
pub fn card_close_btn_rect_local(cfg: &DesktopWidgetConfig) -> Option<(f32, f32, f32, f32)> {
    if cfg.width < 150 || cfg.height < 80 {
        return None;
    }
    let plan = compute_layout(cfg);
    let btn_s = 22.0;
    let right = (plan.content_right + 4.0).min(cfg.width as f32 - 12.0);
    let top = 14.0;
    Some((right - btn_s, top, right, top + btn_s))
}

/// Top-right hover Pin-TopMost button rectangle `(left, top, right, bottom)` immediately left of `×`.
pub fn card_pin_btn_rect_local(cfg: &DesktopWidgetConfig) -> Option<(f32, f32, f32, f32)> {
    if cfg.width < 180 || cfg.height < 80 {
        return None;
    }
    let cb = card_close_btn_rect_local(cfg)?;
    let btn_s = 22.0;
    let right = cb.0 - 4.0;
    Some((right - btn_s, cb.1, right, cb.3))
}

/// Whether card-local DIP point `(lx, ly)` hits the top-right hover close (`×`) button.
pub fn card_close_hit(cfg: &DesktopWidgetConfig, lx: f32, ly: f32) -> bool {
    let Some((l, t, r, b)) = card_close_btn_rect_local(cfg) else {
        return false;
    };
    lx >= l && lx <= r && ly >= t && ly <= b
}

/// Whether card-local DIP point `(lx, ly)` hits the top-right hover Pin-TopMost button.
pub fn card_pin_hit(cfg: &DesktopWidgetConfig, lx: f32, ly: f32) -> bool {
    let Some((l, t, r, b)) = card_pin_btn_rect_local(cfg) else {
        return false;
    };
    lx >= l && lx <= r && ly >= t && ly <= b
}

/// Top rich-text formatting toolbar button rects in card-local DIPs (visible while editing in-place).
pub fn sticky_format_bar_rects(cfg: &DesktopWidgetConfig) -> Vec<((f32, f32, f32, f32), StickyFormatOp)> {
    if !cfg.kind.is_sticky_note() || cfg.title.trim().is_empty() {
        return Vec::new();
    }
    let plan = compute_layout(cfg);
    let all = [
        StickyFormatOp::Bold,
        StickyFormatOp::Italic,
        StickyFormatOp::Strike,
        StickyFormatOp::Heading,
        StickyFormatOp::Bullet,
        StickyFormatOp::Todo,
        StickyFormatOp::Code,
        StickyFormatOp::Link,
    ];
    let btn_w = 24.0;
    let btn_h = 22.0;
    let gap = 4.0;
    let top = 14.0;
    let mut x = plan.content_left;
    let mut out = Vec::with_capacity(all.len());
    for op in all {
        if x + btn_w > plan.content_right + 2.0 {
            break;
        }
        out.push(((x, top, x + btn_w, top + btn_h), op));
        x += btn_w + gap;
    }
    out
}

/// Hit-tests the Sticky Note top formatting bar in card-local DIPs.
pub fn sticky_format_bar_hit(cfg: &DesktopWidgetConfig, lx: f32, ly: f32) -> Option<StickyFormatOp> {
    for ((l, t, r, b), op) in sticky_format_bar_rects(cfg) {
        if lx >= l && lx <= r && ly >= t && ly <= b {
            return Some(op);
        }
    }
    None
}

/// Quick 5-color theme swatch rects in the bottom-left of a Sticky Note card during in-place edit.
pub fn sticky_color_swatch_rects(cfg: &DesktopWidgetConfig) -> Vec<((f32, f32, f32, f32), usize)> {
    let Some((add, _)) = sticky_action_rects(cfg) else {
        return Vec::new();
    };
    let plan = compute_layout(cfg);
    let avail = add.0 - 8.0 - plan.content_left;
    let dot_d = 13.0;
    let gap = 6.0;
    if avail < dot_d * 3.0 {
        return Vec::new();
    }
    let cy = (add.1 + add.3) * 0.5;
    let top = cy - dot_d * 0.5;
    let mut x = plan.content_left;
    let mut out = Vec::with_capacity(STICKY_QUICK_THEMES.len());
    for idx in 0..STICKY_QUICK_THEMES.len() {
        if x + dot_d > add.0 - 6.0 {
            break;
        }
        out.push(((x, top, x + dot_d, top + dot_d), idx));
        x += dot_d + gap;
    }
    out
}

/// Hit-tests the bottom-left quick color swatch dots in card-local DIPs.
pub fn sticky_color_swatch_hit(cfg: &DesktopWidgetConfig, lx: f32, ly: f32) -> Option<usize> {
    for ((l, t, r, b), idx) in sticky_color_swatch_rects(cfg) {
        if lx >= l - 2.0 && lx <= r + 2.0 && ly >= t - 3.0 && ly <= b + 3.0 {
            return Some(idx);
        }
    }
    None
}

/// Draws subtle magnetic alignment guides for a card actively being dragged or resized.
///
/// Edge snaps draw along the outer card rim; center snaps draw short exterior rim ticks instead of
/// slicing a line through the middle of the card content.
pub unsafe fn draw_alignment_guides(
    rt: &ID2D1RenderTarget,
    cfg: &DesktopWidgetConfig,
    ox: f32,
    oy: f32,
    guide_x: Option<f32>,
    guide_y: Option<f32>,
) {
    if guide_x.is_none() && guide_y.is_none() {
        return;
    }
    let accent = hex_to_rgba(&cfg.accent_color, [0.36, 0.61, 0.97], 0.90);
    let Some(brush) = mk_brush(rt, [accent[0], accent[1], accent[2], 0.52]) else {
        return;
    };
    let w = cfg.width as f32;
    let h = cfg.height as f32;
    if let Some(gx) = guide_x {
        let clamped = gx.clamp(0.0, w);
        let x = ox + clamped;
        if clamped <= 4.0 || clamped >= w - 4.0 {
            rt.DrawLine(pt(x, oy + 6.0), pt(x, oy + h - 6.0), &brush, 1.5, None);
        } else {
            // Center snap: short exterior ticks at top & bottom rims (never across card content).
            rt.DrawLine(pt(x, oy - 7.0), pt(x, oy + 3.0), &brush, 1.5, None);
            rt.DrawLine(pt(x, oy + h - 3.0), pt(x, oy + h + 7.0), &brush, 1.5, None);
        }
    }
    if let Some(gy) = guide_y {
        let clamped = gy.clamp(0.0, h);
        let y = oy + clamped;
        if clamped <= 4.0 || clamped >= h - 4.0 {
            rt.DrawLine(pt(ox + 6.0, y), pt(ox + w - 6.0, y), &brush, 1.5, None);
        } else {
            // Center snap: short exterior ticks at left & right rims (never across card content).
            rt.DrawLine(pt(ox - 7.0, y), pt(ox + 3.0, y), &brush, 1.5, None);
            rt.DrawLine(pt(ox + w - 3.0, y), pt(ox + w + 7.0, y), &brush, 1.5, None);
        }
    }
}

/// Which inline action on a Sticky Note footer was clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StickyCardAction {
    AddTodo,
    Edit,
}

/// Footer strip height reserved for Sticky Note inline actions (DIPs).
pub const STICKY_ACTION_BAR_H: f32 = 38.0;

/// Whether this Sticky Note is tall enough to show the inline action strip.
pub fn sticky_actions_visible(cfg: &DesktopWidgetConfig) -> bool {
    cfg.kind.is_sticky_note() && cfg.height >= 130
}

/// Bottom of the Sticky Note content area in card-local DIPs (above the action strip).
pub fn sticky_body_bottom(cfg: &DesktopWidgetConfig) -> f32 {
    let actions = if sticky_actions_visible(cfg) { STICKY_ACTION_BAR_H } else { 0.0 };
    (cfg.height as f32 - 14.0 - actions).max(24.0)
}

/// Exact Sticky Note body rectangle `(left, top, right, bottom)` in card-local DIPs, shared by
/// Markdown rendering and the seamless in-place editor overlay.
pub fn sticky_body_rect_local(cfg: &DesktopWidgetConfig) -> (f32, f32, f32, f32) {
    let plan = compute_layout(cfg);
    let top = network_content_top(cfg);
    let bottom = sticky_body_bottom(cfg).max(top + 24.0);
    (plan.content_left, top, plan.content_right, bottom)
}

/// Inline action pill rects `(add_todo, edit)` in card-local DIPs, or `None` for tiny cards.
pub fn sticky_action_rects(cfg: &DesktopWidgetConfig) -> Option<((f32, f32, f32, f32), (f32, f32, f32, f32))> {
    if !sticky_actions_visible(cfg) {
        return None;
    }
    let plan = compute_layout(cfg);
    let left = plan.content_left;
    let right = plan.content_right;
    let width = right - left;
    if width < 60.0 {
        return None;
    }
    let bottom = cfg.height as f32 - 12.0;
    let top = bottom - 24.0;
    let (add_w, edit_w) = if width >= 170.0 { (68.0, 46.0) } else { (30.0, 30.0) };
    let edit = (right - edit_w, top, right, bottom);
    let add = (edit.0 - 6.0 - add_w, top, edit.0 - 6.0, bottom);
    Some((add, edit))
}

/// Hit-tests the Sticky Note inline action strip with card-local DIP coordinates.
pub fn sticky_action_hit(cfg: &DesktopWidgetConfig, lx: f32, ly: f32) -> Option<StickyCardAction> {
    let (add, edit) = sticky_action_rects(cfg)?;
    let hit = |r: (f32, f32, f32, f32)| lx >= r.0 && lx <= r.2 && ly >= r.1 && ly <= r.3;
    if hit(add) {
        Some(StickyCardAction::AddTodo)
    } else if hit(edit) {
        Some(StickyCardAction::Edit)
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_sticky_action_buttons(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    ox: f32,
    oy: f32,
    accent: [f32; 4],
    text_col: [f32; 4],
    opacity: f32,
    editing_in_place: bool,
) {
    let Some((add, edit)) = sticky_action_rects(cfg) else {
        return;
    };
    let plan = compute_layout(cfg);
    let labels = (plan.content_right - plan.content_left) >= 170.0;
    let bg_soft = [text_col[0], text_col[1], text_col[2], 0.07 * opacity];
    let border_soft = [text_col[0], text_col[1], text_col[2], 0.16 * opacity];
    let done_bg = [accent[0], accent[1], accent[2], 0.18 * opacity];
    let (Some(b_fill), Some(b_border), Some(b_add), Some(b_edit)) = (
        mk_brush(rt, bg_soft),
        mk_brush(rt, border_soft),
        mk_brush(rt, [accent[0], accent[1], accent[2], accent[3] * 0.95]),
        mk_brush(rt, [text_col[0], text_col[1], text_col[2], text_col[3] * 0.80]),
    ) else {
        return;
    };
    let b_done_bg = mk_brush(rt, done_bg);

    // Quick 5-color theme swatch dots while editing in-place (fallback to subtle hint on narrow cards).
    if editing_in_place {
        let swatches = sticky_color_swatch_rects(cfg);
        if !swatches.is_empty() {
            for (sr, idx) in swatches {
                let (_, bg_hex, _, _) = STICKY_QUICK_THEMES[idx];
                let sw_col = hex_to_rgba(bg_hex, [0.2, 0.2, 0.2], opacity);
                let cx = ox + (sr.0 + sr.2) * 0.5;
                let cy = oy + (sr.1 + sr.3) * 0.5;
                let rad = (sr.2 - sr.0) * 0.5;
                if let Some(b_sw) = mk_brush(rt, sw_col) {
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: pt(cx, cy),
                            radiusX: rad,
                            radiusY: rad,
                        },
                        &b_sw,
                    );
                }
                let active = cfg.bg_color.eq_ignore_ascii_case(bg_hex);
                let ring_col = if active {
                    [accent[0], accent[1], accent[2], 0.95 * opacity]
                } else {
                    [text_col[0], text_col[1], text_col[2], 0.26 * opacity]
                };
                if let Some(b_ring) = mk_brush(rt, ring_col) {
                    rt.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: pt(cx, cy),
                            radiusX: if active { rad + 1.4 } else { rad },
                            radiusY: if active { rad + 1.4 } else { rad },
                        },
                        &b_ring,
                        if active { 1.6 } else { 1.0 },
                        None,
                    );
                }
            }
        } else if labels {
            let hint_r = rect(
                ox + plan.content_left,
                oy + add.1 + 4.5,
                ox + add.0 - 8.0,
                oy + add.3,
            );
            if hint_r.right > hint_r.left + 32.0 {
                if let (Some(fmt), Some(b_hint)) = (
                    d2d_kit::cached_text_format(
                        typo,
                        d2d_kit::CachedFontKind::UiNormal,
                        10.5,
                        d2d_kit::CachedAlign::Leading,
                        false,
                    ),
                    mk_brush(rt, [text_col[0], text_col[1], text_col[2], text_col[3] * 0.48]),
                ) {
                    d2d_kit::draw_text_clipped(rt, &fmt, "MD · 自动保存", hint_r, &b_hint);
                }
            }
        }
    }

    let label_fmt = if labels {
        d2d_kit::cached_text_format(
            typo,
            d2d_kit::CachedFontKind::UiSemiBold,
            11.5,
            d2d_kit::CachedAlign::CenterMiddle,
            false,
        )
    } else {
        None
    };
    for (r, is_add) in [(add, true), (edit, false)] {
        let rr = rect(ox + r.0, oy + r.1, ox + r.2, oy + r.3);
        let fill_b = if !is_add && editing_in_place {
            b_done_bg.as_ref().unwrap_or(&b_fill)
        } else {
            &b_fill
        };
        fill_rr(rt, rr, 11.0, fill_b);
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: rr, radiusX: 11.0, radiusY: 11.0 },
            if !is_add && editing_in_place { &b_add } else { &b_border },
            1.0,
            None,
        );
        let brush = if is_add || editing_in_place { &b_add } else { &b_edit };
        if let Some(ref fmt) = label_fmt {
            let text = if is_add {
                "＋ 待办"
            } else if editing_in_place {
                "完成"
            } else {
                "编辑"
            };
            d2d_kit::draw_text_clipped(rt, fmt, text, rr, brush);
        } else {
            let cx = (rr.left + rr.right) * 0.5;
            let cy = (rr.top + rr.bottom) * 0.5;
            if is_add {
                rt.DrawLine(pt(cx - 4.5, cy), pt(cx + 4.5, cy), brush, 1.6, None);
                rt.DrawLine(pt(cx, cy - 4.5), pt(cx, cy + 4.5), brush, 1.6, None);
            } else if editing_in_place {
                rt.DrawLine(pt(cx - 3.6, cy + 0.3), pt(cx - 0.8, cy + 3.1), brush, 1.6, None);
                rt.DrawLine(pt(cx - 0.8, cy + 3.1), pt(cx + 4.0, cy - 2.6), brush, 1.6, None);
            } else {
                // Kubai `pen-line` vector motif scaled to 11x11 DIPs.
                rt.DrawLine(pt(cx - 3.0, cy + 1.2), pt(cx + 2.1, cy - 3.9), brush, 1.35, None);
                rt.DrawLine(pt(cx + 2.1, cy - 3.9), pt(cx + 3.9, cy - 2.1), brush, 1.35, None);
                rt.DrawLine(pt(cx + 3.9, cy - 2.1), pt(cx - 1.2, cy + 3.0), brush, 1.35, None);
                rt.DrawLine(pt(cx - 3.0, cy + 1.2), pt(cx - 3.9, cy + 3.9), brush, 1.35, None);
                rt.DrawLine(pt(cx - 3.9, cy + 3.9), pt(cx - 1.2, cy + 3.0), brush, 1.35, None);
                rt.DrawLine(pt(cx + 0.4, cy + 4.1), pt(cx + 4.2, cy + 4.1), brush, 1.35, None);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_sticky_note_card(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    header_title: Option<&str>,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    scroll_y: f32,
    bg_col: [f32; 4],
    accent: [f32; 4],
    text_col: [f32; 4],
    title_col: [f32; 4],
    opacity: f32,
) -> MdRenderOutcome {
    let code_bg_col = if is_light_bg(bg_col) {
        [0.05, 0.08, 0.14, 0.07 * opacity]
    } else {
        [1.0, 1.0, 1.0, 0.08 * opacity]
    };
    let style = MdRenderStyle {
        base_font_size: cfg.body_size.clamp(12.0, 22.0),
        text_col,
        muted_col: [title_col[0], title_col[1], title_col[2], title_col[3].max(0.55) * opacity],
        accent_col: accent,
        rule_col: card_hairline_col(bg_col, opacity),
        code_bg_col,
        opacity,
    };
    render_markdown_box(rt, typo, &cfg.body, header_title, rect(l, t, r, b), scroll_y, &style)
}

unsafe fn draw_weather_art(
    rt: &ID2D1RenderTarget,
    cond: weather_monitor::WeatherCondition,
    cx: f32,
    cy: f32,
    size: f32,
    light_bg: bool,
    opacity: f32,
) {
    use weather_monitor::WeatherCondition::*;
    let r = size * 0.42;
    let sun_col = [0.92, 0.70, 0.03, opacity];
    let cloud_col = if light_bg {
        [0.74, 0.79, 0.85, opacity]
    } else {
        [0.89, 0.91, 0.94, opacity]
    };
    let rain_col = [0.22, 0.74, 0.97, opacity];

    // Pure flat solid sun disc (zero glow halo).
    let draw_sun = |sx: f32, sy: f32, sr: f32, rays: bool| {
        if let Some(b_sun) = mk_brush(rt, sun_col) {
            rt.FillEllipse(&D2D1_ELLIPSE { point: pt(sx, sy), radiusX: sr, radiusY: sr }, &b_sun);
            if rays {
                for k in 0..8 {
                    let ang = k as f32 * std::f32::consts::FRAC_PI_4;
                    let (s, c) = ang.sin_cos();
                    rt.DrawLine(
                        pt(sx + c * sr * 1.28, sy + s * sr * 1.28),
                        pt(sx + c * sr * 1.62, sy + s * sr * 1.62),
                        &b_sun,
                        1.6,
                        None,
                    );
                }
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
        Sunny => draw_sun(cx, cy, r * 0.56, true),
        PartlyCloudy => {
            draw_sun(cx + r * 0.34, cy - r * 0.28, r * 0.44, false);
            draw_cloud(cx - r * 0.14, cy + r * 0.14, size / 44.0);
        }
        Cloudy => draw_cloud(cx, cy + 1.0, size / 40.0),
        Fog => {
            draw_cloud(cx, cy - 3.0, size / 44.0);
            if let Some(bf) = mk_brush(rt, cloud_col) {
                for dy in [9.0f32, 13.5] {
                    rt.DrawLine(pt(cx - 13.0, cy + dy), pt(cx + 13.0, cy + dy), &bf, 1.8, None);
                }
            }
        }
        Drizzle | Rain => {
            draw_cloud(cx, cy - 4.0, size / 44.0);
            if let Some(br) = mk_brush(rt, rain_col) {
                for dx in [-8.0f32, 0.0, 8.0] {
                    rt.DrawLine(pt(cx + dx, cy + 8.0), pt(cx + dx - 2.5, cy + 15.0), &br, 1.8, None);
                }
            }
        }
        Storm => {
            draw_cloud(cx, cy - 5.0, size / 44.0);
            if let Some(bs) = mk_brush(rt, sun_col) {
                rt.DrawLine(pt(cx + 1.0, cy + 6.0), pt(cx - 3.0, cy + 12.0), &bs, 2.0, None);
                rt.DrawLine(pt(cx - 3.0, cy + 12.0), pt(cx + 2.0, cy + 12.0), &bs, 2.0, None);
                rt.DrawLine(pt(cx + 2.0, cy + 12.0), pt(cx - 2.0, cy + 18.0), &bs, 2.0, None);
            }
        }
        Snow => {
            draw_cloud(cx, cy - 4.0, size / 44.0);
            if let Some(bs) = mk_brush(rt, rain_col) {
                for dx in [-8.0f32, 0.0, 8.0] {
                    rt.FillEllipse(&D2D1_ELLIPSE { point: pt(cx + dx, cy + 12.0), radiusX: 2.0, radiusY: 2.0 }, &bs);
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
    bg_col: [f32; 4],
    accent: [f32; 4],
    text_col: [f32; 4],
    title_col: [f32; 4],
    opacity: f32,
) {
    let w = (r - l).max(80.0);
    let h = (b - t).max(60.0);
    let light_bg = is_light_bg(bg_col);
    let hairline = card_hairline_col(bg_col, opacity);
    let track = card_track_col(bg_col, opacity);
    let warm = upload_curve_color(bg_col, opacity);
    let muted = [title_col[0], title_col[1], title_col[2], title_col[3] * 0.90];

    if !snap.ready {
        let msg = if let Some(ref err) = snap.error {
            err.as_str()
        } else {
            "正在获取实时天气…"
        };
        if let (Ok(f), Some(br)) = (ui_fmt_wrap(typo, DWRITE_FONT_WEIGHT_NORMAL, 12.0), mk_brush(rt, muted)) {
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            draw_text(rt, &f, msg, rect(l, t, r, b), &br, 2);
        }
        return;
    }

    // 1. Open-air editorial hero: big tabular temperature + high/low & feels-like on left, flat vector art on right.
    let hero_h = (h * 0.42).clamp(48.0, 68.0);
    let temp_str = snap.format_temp(cfg.weather_fahrenheit);
    let temp_fs = (cfg.body_size * 0.98).clamp(30.0, 44.0);
    if let (Ok(tf), Some(bt)) = (mono_fmt(typo, temp_fs), mk_brush(rt, text_col)) {
        let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        draw_text(rt, &tf, &temp_str, rect(l, t, l + 102.0, t + hero_h), &bt, 0);
    }

    let feels_str = if cfg.weather_fahrenheit {
        format!("体感 {:.0}°", (snap.feels_like_c * 9.0 / 5.0 + 32.0).round())
    } else {
        format!("体感 {:.0}°", snap.feels_like_c.round())
    };
    let mid_l = l + 98.0;
    let art_cx = r - 24.0;
    if mid_l + 44.0 < art_cx - 22.0 {
        if let (Ok(sf_b), Ok(sf), Some(bt), Some(bm)) = (
            ui_fmt(typo, DWRITE_FONT_WEIGHT_SEMI_BOLD, 11.0),
            ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, 10.5),
            mk_brush(rt, text_col),
            mk_brush(rt, muted),
        ) {
            let _ = sf_b.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = sf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let cy = t + hero_h * 0.5;
            draw_text(rt, &sf_b, &snap.format_range(cfg.weather_fahrenheit), rect(mid_l, cy - 16.0, art_cx - 26.0, cy), &bt, 0);
            draw_text(rt, &sf, &feels_str, rect(mid_l, cy + 1.0, art_cx - 26.0, cy + 17.0), &bm, 0);
        }
    }
    draw_weather_art(rt, snap.condition, art_cx, t + hero_h * 0.48, 40.0, light_bg, opacity);

    let mut y = t + hero_h + 4.0;
    // 2. Clean 1px hairline telemetry strip (zero boxed pills).
    if cfg.show_weather_details && y + 22.0 <= b {
        let strip_h = 20.0;
        let hum = format!("湿度 {}%", snap.humidity_pct);
        let wind = format!("风速 {:.0} km/h", snap.wind_kmh.round());
        let cond = snap.condition_label.clone();
        if let (Ok(pf), Some(bm)) = (
            ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, 10.5),
            mk_brush(rt, muted),
        ) {
            let _ = pf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = pf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            draw_text(rt, &pf, &hum, rect(l, y, l + w * 0.36, y + strip_h), &bm, 0);
            draw_text(rt, &pf, &wind, rect(l + w * 0.32, y, l + w * 0.72, y + strip_h), &bm, 2);
            draw_text(rt, &pf, &cond, rect(l + w * 0.68, y, r, y + strip_h), &bm, 1);
        }
        y += strip_h + 4.0;
        if cfg.show_weather_forecast && !snap.daily.is_empty() {
            if let Some(b_h) = mk_brush(rt, hairline) {
                rt.DrawLine(pt(l, y), pt(r, y), &b_h, 1.0, None);
            }
            y += 6.0;
        }
    }

    // 3. 3-day flat forecast rows with solid flat range bars (zero nested boxes or gradients).
    if cfg.show_weather_forecast && !snap.daily.is_empty() && y + 24.0 <= b {
        let days: Vec<_> = snap.daily.iter().take(3).collect();
        let row_h = ((b - y) / days.len() as f32).clamp(15.0, 22.0);
        let global_min = days.iter().map(|d| d.min_c).fold(f32::INFINITY, f32::min);
        let global_max = days.iter().map(|d| d.max_c).fold(f32::NEG_INFINITY, f32::max);
        let span = (global_max - global_min).max(1.0);
        let fmt_t = |c: f32| -> String {
            if cfg.weather_fahrenheit {
                format!("{:.0}°", (c * 9.0 / 5.0 + 32.0).round())
            } else {
                format!("{:.0}°", c.round())
            }
        };
        if let (Ok(df), Ok(df_b), Some(bm), Some(bt), Some(b_tr), Some(b_ac), Some(b_wm)) = (
            ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, 10.5),
            ui_fmt(typo, DWRITE_FONT_WEIGHT_SEMI_BOLD, 10.5),
            mk_brush(rt, muted),
            mk_brush(rt, text_col),
            mk_brush(rt, track),
            mk_brush(rt, accent),
            mk_brush(rt, warm),
        ) {
            let _ = df.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = df.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = df_b.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = df_b.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let lbl_w = 34.0;
            let cond_w = 36.0;
            let t_w = 26.0;
            let bar_l = l + lbl_w + cond_w + t_w + 6.0;
            let bar_r = r - t_w - 6.0;
            for (i, day) in days.iter().enumerate() {
                let ry = y + i as f32 * row_h;
                let active = i == 0;
                draw_text(rt, if active { &df_b } else { &df }, &day.day_label, rect(l, ry, l + lbl_w, ry + row_h), if active { &bt } else { &bm }, 0);
                draw_text(rt, &df, day.condition.label_zh(), rect(l + lbl_w, ry, l + lbl_w + cond_w, ry + row_h), &bm, 0);
                draw_text(rt, &df, &fmt_t(day.min_c), rect(l + lbl_w + cond_w, ry, bar_l - 6.0, ry + row_h), &bm, 1);
                if bar_r > bar_l + 12.0 {
                    let cy = ry + row_h * 0.5;
                    fill_rr(rt, rect(bar_l, cy - 2.0, bar_r, cy + 2.0), 2.0, &b_tr);
                    let f0 = ((day.min_c - global_min) / span).clamp(0.0, 1.0);
                    let f1 = ((day.max_c - global_min) / span).clamp(f0, 1.0);
                    let seg_l = bar_l + f0 * (bar_r - bar_l);
                    let seg_r = (bar_l + f1 * (bar_r - bar_l)).max(seg_l + 6.0).min(bar_r);
                    fill_rr(rt, rect(seg_l, cy - 2.0, seg_r, cy + 2.0), 2.0, if active { &b_ac } else { &b_wm });
                }
                draw_text(rt, &df_b, &fmt_t(day.max_c), rect(bar_r + 4.0, ry, r, ry + row_h), &bt, 1);
            }
        }
    }
}

fn load_tier_color(pct: f32, base: [f32; 4], opacity: f32) -> [f32; 4] {
    if pct >= 85.0 {
        [0.90, 0.32, 0.32, opacity]
    } else if pct >= 65.0 {
        [0.90, 0.64, 0.28, opacity]
    } else {
        base
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_system_monitor_card(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    sys: &sys_monitor::SystemSnapshot,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    bg_col: [f32; 4],
    accent: [f32; 4],
    text_col: [f32; 4],
    title_col: [f32; 4],
    opacity: f32,
    show_uptime_in_footer: bool,
) {
    let w = (r - l).max(80.0);
    let mem_col = secondary_metric_color(bg_col, opacity);
    let hairline = card_hairline_col(bg_col, opacity);
    let track = card_track_col(bg_col, opacity);
    let muted = [title_col[0], title_col[1], title_col[2], title_col[3] * 0.90];
    let mut y = t;

    // 1. Open-air dual CPU & Memory columns separated by a 1px hairline + 16-tick solid gauges.
    if cfg.show_cpu || cfg.show_mem {
        let both = cfg.show_cpu && cfg.show_mem;
        let mid_x = l + w * 0.5;
        let col_h = 54.0f32.min((b - y) * 0.44).max(42.0);

        if both {
            if let Some(b_h) = mk_brush(rt, hairline) {
                rt.DrawLine(pt(mid_x, y + 2.0), pt(mid_x, y + col_h - 2.0), &b_h, 1.0, None);
            }
        }

        let draw_metric_col = |cl_x: f32, cr_x: f32, label: &str, pct: f32, sub: &str, base_col: [f32; 4]| {
            let col = load_tier_color(pct, base_col, opacity);
            if let (Ok(lf), Ok(vf), Ok(sf), Some(bl), Some(bv), Some(bm)) = (
                ui_fmt(typo, DWRITE_FONT_WEIGHT_SEMI_BOLD, 10.5),
                mono_fmt(typo, 22.0),
                ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, 9.5),
                mk_brush(rt, col),
                mk_brush(rt, text_col),
                mk_brush(rt, muted),
            ) {
                let _ = lf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = vf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = sf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                draw_text(rt, &lf, label, rect(cl_x, y, cr_x, y + 15.0), &bl, 0);
                if !sub.is_empty() {
                    draw_text(rt, &sf, sub, rect(cl_x, y + 1.0, cr_x, y + 15.0), &bm, 1);
                }
                let val_txt = if sys.has_sample { format!("{:.0}%", pct.round()) } else { "—".to_string() };
                draw_text(rt, &vf, &val_txt, rect(cl_x, y + 15.0, cr_x, y + 42.0), &bv, 0);
            }
            // 16-segment uniform solid flat tick bar
            draw_solid_ticks(rt, cl_x, y + col_h - 5.5, cr_x, 4.5, if sys.has_sample { pct } else { 0.0 }, col, track, 16);
        };

        if cfg.show_cpu {
            let cr_x = if both { mid_x - 10.0 } else { r };
            draw_metric_col(l, cr_x, "CPU", sys.cpu_percent, "实时", accent);
        }
        if cfg.show_mem {
            let ml_x = if both { mid_x + 12.0 } else { l };
            let sub = if sys.mem_total_bytes > 0 {
                format!(
                    "{}/{}",
                    sys_monitor::format_gb(sys.mem_used_bytes).trim_end_matches(" GB"),
                    sys_monitor::format_gb(sys.mem_total_bytes)
                )
            } else {
                String::new()
            };
            draw_metric_col(ml_x, r, "内存", sys.mem_percent, &sub, mem_col);
        }
        y += col_h + 10.0;
    }

    let need_footer = cfg.show_disk || (cfg.show_uptime && show_uptime_in_footer);
    let footer_h = if need_footer { 24.0 } else { 0.0 };

    // 2. Pure flat dual PCHIP line chart (zero background box, zero gradient fill)
    if cfg.show_sys_chart && (b - footer_h - y) >= 28.0 {
        let ch_b = (b - footer_h - if need_footer { 6.0 } else { 0.0 }).max(y + 26.0);
        let pt_y = y + 3.0;
        let pb_y = ch_b - 3.0;
        let pw = (r - l).max(8.0);
        let ph = (pb_y - pt_y).max(8.0);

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
            if let Some(bg) = mk_brush(rt, hairline) {
                rt.DrawLine(pt(l, pt_y + ph * 0.5), pt(r, pt_y + ph * 0.5), &bg, 1.0, dash.as_ref());
            }
        }
        if let (Ok(mf), Some(bm)) = (ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, 9.0), mk_brush(rt, muted)) {
            let _ = mf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            draw_text(rt, &mf, "50%", rect(r - 36.0, pt_y, r, pt_y + 12.0), &bm, 1);
        }

        let win = cfg.chart_window_secs.clamp(30, 300);
        let pts = sys.window_points(win);
        if pts.len() >= 2 {
            let win_f = win as f64;
            let cpu_pts: Vec<(f32, f32)> = pts
                .iter()
                .map(|&(rel, cpu, _)| {
                    let x = l + ((rel / win_f).clamp(0.0, 1.0) as f32) * pw;
                    let py = pb_y - (cpu / 100.0).clamp(0.0, 1.0) * ph;
                    (x, py)
                })
                .collect();
            let mem_pts: Vec<(f32, f32)> = pts
                .iter()
                .map(|&(rel, _, mem)| {
                    let x = l + ((rel / win_f).clamp(0.0, 1.0) as f32) * pw;
                    let py = pb_y - (mem / 100.0).clamp(0.0, 1.0) * ph;
                    (x, py)
                })
                .collect();
            if let Ok(factory) = rt.GetFactory() {
                let sm_cpu = catmull_rom_smooth(&cpu_pts, 4);
                let sm_mem = catmull_rom_smooth(&mem_pts, 4);
                draw_curve_stroke(rt, &factory, &sm_mem, l, pt_y, r, pb_y, mem_col, 1.4);
                draw_curve_stroke(rt, &factory, &sm_cpu, l, pt_y, r, pb_y, accent, 1.8);
            }
        }
        y = ch_b + 6.0;
    }

    // 3. Clean 1px top-bordered Disk C: footer with 10-tick gauge
    if need_footer && y + 18.0 <= b + 2.0 {
        if let Some(b_h) = mk_brush(rt, hairline) {
            rt.DrawLine(pt(l, y), pt(r, y), &b_h, 1.0, None);
        }
        let fy = y + 4.0;
        let fh = (b - fy).clamp(16.0, 24.0);
        if let (Ok(sf), Some(bt), Some(bm)) = (
            ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, 10.5),
            mk_brush(rt, text_col),
            mk_brush(rt, muted),
        ) {
            let _ = sf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = sf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            if cfg.show_disk {
                draw_text(rt, &sf, "系统盘 C:", rect(l, fy, l + 64.0, fy + fh), &bm, 0);
                let d_txt = if sys.disk_total_bytes > 0 {
                    format!("{:.0}%", sys.disk_percent.round())
                } else {
                    "—".to_string()
                };
                if cfg.show_uptime && show_uptime_in_footer {
                    let u_txt = if sys.has_sample {
                        format!("{} · 运行 {}", d_txt, sys_monitor::format_uptime(sys.uptime_secs))
                    } else {
                        d_txt
                    };
                    draw_text(rt, &sf, &u_txt, rect(l + 68.0, fy, r, fy + fh), &bt, 1);
                } else {
                    let tick_r = r - 38.0;
                    let tick_l = (tick_r - 68.0).max(l + 68.0);
                    if tick_r > tick_l + 16.0 {
                        let d_col = load_tier_color(sys.disk_percent, accent, opacity);
                        draw_solid_ticks(rt, tick_l, fy + (fh - 4.0) * 0.5, tick_r, 4.0, sys.disk_percent, d_col, track, 10);
                    }
                    draw_text(rt, &sf, &d_txt, rect(r - 36.0, fy, r, fy + fh), &bt, 1);
                }
            } else if cfg.show_uptime && show_uptime_in_footer {
                let u_txt = if sys.has_sample {
                    format!("运行 {}", sys_monitor::format_uptime(sys.uptime_secs))
                } else {
                    "运行 —".to_string()
                };
                draw_text(rt, &sf, &u_txt, rect(l, fy, r, fy + fh), &bm, 1);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalendarCardHit {
    PrevMonth,
    NextMonth,
    AddTag,
    DayCell(i32, u32, u32),
    OpenTimeline,
}

#[derive(Debug, Clone, Copy)]
struct CalendarCardGeom {
    pad_x: f32,
    hdr_top: f32,
    prev_rect: (f32, f32, f32, f32),
    next_rect: (f32, f32, f32, f32),
    add_rect: (f32, f32, f32, f32),
    wk_top: f32,
    grid_top: f32,
    cell_w: f32,
    cell_h: f32,
    grid_bot: f32,
    footer_top: f32,
}

fn calendar_card_geom(card_w: f32, card_h: f32) -> CalendarCardGeom {
    let pad_x = 16.0f32.min(card_w * 0.08);
    let inner_w = (card_w - pad_x * 2.0).max(120.0);
    let hdr_top = 14.0f32;
    let btn_y0 = hdr_top + 1.0;
    let btn_y1 = hdr_top + 25.0;
    let prev_x0 = (pad_x + 96.0).min(card_w - pad_x - 76.0).max(pad_x + 68.0);
    let prev_rect = (prev_x0, btn_y0, prev_x0 + 22.0, btn_y1);
    let next_rect = (prev_x0 + 24.0, btn_y0, prev_x0 + 46.0, btn_y1);
    let add_rect = (card_w - pad_x - 24.0, btn_y0, card_w - pad_x, btn_y1);

    let wk_top = hdr_top + 32.0;
    let grid_top = wk_top + 20.0;
    let footer_h = if card_h >= 300.0 { 66.0 } else { 44.0 };
    let grid_h = (card_h - grid_top - footer_h - 10.0).max(114.0);
    let cell_w = inner_w / 7.0;
    let cell_h = grid_h / 6.0;
    let grid_bot = grid_top + cell_h * 6.0;
    let footer_top = grid_bot + 8.0;
    CalendarCardGeom {
        pad_x,
        hdr_top,
        prev_rect,
        next_rect,
        add_rect,
        wk_top,
        grid_top,
        cell_w,
        cell_h,
        grid_bot,
        footer_top,
    }
}

#[inline]
fn pt_in_box(px: f32, py: f32, b: (f32, f32, f32, f32)) -> bool {
    px >= b.0 && px <= b.2 && py >= b.1 && py <= b.3
}

/// Shared hit-tester for Desktop Calendar Card controls (month arrows, `+` tag button,
/// 6x7 day grid cells, and bottom summary bar to jump into Dynamic Island timeline).
pub fn calendar_card_hit(
    cfg: &DesktopWidgetConfig,
    view_year: i32,
    view_month: u32,
    lx: f32,
    ly: f32,
) -> Option<CalendarCardHit> {
    if !cfg.kind.is_calendar() {
        return None;
    }
    let w = cfg.width as f32;
    let h = cfg.height as f32;
    if lx < 0.0 || ly < 0.0 || lx > w || ly > h {
        return None;
    }
    let g = calendar_card_geom(w, h);
    if pt_in_box(lx, ly, g.prev_rect) {
        return Some(CalendarCardHit::PrevMonth);
    }
    if pt_in_box(lx, ly, g.next_rect) {
        return Some(CalendarCardHit::NextMonth);
    }
    if pt_in_box(lx, ly, g.add_rect) {
        return Some(CalendarCardHit::AddTag);
    }
    if lx >= g.pad_x
        && lx < g.pad_x + g.cell_w * 7.0
        && ly >= g.grid_top
        && ly < g.grid_bot
    {
        let col = (((lx - g.pad_x) / g.cell_w).floor() as usize).min(6);
        let row = (((ly - g.grid_top) / g.cell_h).floor() as usize).min(5);
        let idx = row * 7 + col;
        let cells = build_month_grid(view_year, view_month, today_local_ymd());
        if let Some(cell) = cells.get(idx) {
            return Some(CalendarCardHit::DayCell(cell.year, cell.month, cell.day));
        }
    }
    if ly >= g.footer_top && ly <= h - 6.0 && lx >= g.pad_x && lx <= w - g.pad_x {
        return Some(CalendarCardHit::OpenTimeline);
    }
    None
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_calendar_card(
    rt: &ID2D1RenderTarget,
    typo: &TypographyContext,
    cfg: &DesktopWidgetConfig,
    cal: &CalendarCardLive,
    ox: f32,
    oy: f32,
    bg_col: [f32; 4],
    accent: [f32; 4],
    text_col: [f32; 4],
    title_col: [f32; 4],
    hairline_col: [f32; 4],
    opacity: f32,
) {
    let card_w = cfg.width as f32;
    let card_h = cfg.height as f32;
    let g = calendar_card_geom(card_w, card_h);
    let light = is_light_bg(bg_col);

    let muted_col = [title_col[0], title_col[1], title_col[2], title_col[3] * 0.85];
    let dim_col = [title_col[0], title_col[1], title_col[2], title_col[3] * 0.45];
    let sel_fill = [accent[0], accent[1], accent[2], if light { 0.14 } else { 0.24 } * opacity];
    let sel_border = [accent[0], accent[1], accent[2], 0.72 * opacity];
    let tag_dot_col = [0.95, 0.55, 0.16, 0.92 * opacity];

    let Some(b_txt) = mk_brush(rt, text_col) else { return };
    let Some(b_muted) = mk_brush(rt, muted_col) else { return };
    let Some(b_dim) = mk_brush(rt, dim_col) else { return };
    let Some(b_acc) = mk_brush(rt, accent) else { return };
    let Some(b_sel_fill) = mk_brush(rt, sel_fill) else { return };
    let Some(b_sel_bd) = mk_brush(rt, sel_border) else { return };
    let Some(b_tag_dot) = mk_brush(rt, tag_dot_col) else { return };

    // 1. Header: `2026年12月   <  >   +`
    let month_title = format!("{}年{}月", cal.view_year, cal.view_month);
    if let Ok(hf) = ui_fmt(typo, DWRITE_FONT_WEIGHT_SEMI_BOLD, 15.0) {
        let _ = hf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = hf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        draw_text(
            rt,
            &hf,
            &month_title,
            rect(ox + g.pad_x, oy + g.hdr_top, ox + g.prev_rect.0 - 2.0, oy + g.hdr_top + 26.0),
            &b_txt,
            0,
        );
    }
    if let Ok(bf) = ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, 13.5) {
        let _ = bf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = bf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        draw_text(
            rt,
            &bf,
            "‹",
            rect(ox + g.prev_rect.0, oy + g.prev_rect.1, ox + g.prev_rect.2, oy + g.prev_rect.3),
            &b_muted,
            2,
        );
        draw_text(
            rt,
            &bf,
            "›",
            rect(ox + g.next_rect.0, oy + g.next_rect.1, ox + g.next_rect.2, oy + g.next_rect.3),
            &b_muted,
            2,
        );
        draw_text(
            rt,
            &bf,
            "+",
            rect(ox + g.add_rect.0, oy + g.add_rect.1, ox + g.add_rect.2, oy + g.add_rect.3),
            &b_txt,
            2,
        );
    }

    // 2. Weekday strip: 一 二 三 四 五 六 日 (Monday first)
    let weekdays = ["一", "二", "三", "四", "五", "六", "日"];
    if let Ok(wf) = ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, 11.0) {
        let _ = wf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = wf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        for (i, wk) in weekdays.iter().enumerate() {
            let x0 = ox + g.pad_x + i as f32 * g.cell_w;
            draw_text(rt, &wf, wk, rect(x0, oy + g.wk_top, x0 + g.cell_w, oy + g.wk_top + 18.0), &b_muted, 2);
        }
    }

    // 3. 6x7 Month Grid
    let today = today_local_ymd();
    let cells = build_month_grid(cal.view_year, cal.view_month, today);
    let sel_key = format_day_key(cal.sel_year, cal.sel_month, cal.sel_day);
    let num_fmt = ui_fmt(typo, DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.5).ok();
    let sub_fmt = ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, 9.0).ok();
    if let Some(ref f) = num_fmt {
        let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    }
    if let Some(ref f) = sub_fmt {
        let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    }

    for (idx, cell) in cells.iter().enumerate() {
        let col = (idx % 7) as f32;
        let row = (idx / 7) as f32;
        let x0 = ox + g.pad_x + col * g.cell_w;
        let y0 = oy + g.grid_top + row * g.cell_h;
        let is_selected = cell.day_key == sel_key;
        let sum = cal.month_summaries.get(&cell.day_key);
        let count = sum.map(|s| s.total_count).unwrap_or(0);
        let first_tag = sum.and_then(|s| s.tags.first()).map(String::as_str);

        if is_selected {
            let rr = D2D1_ROUNDED_RECT {
                rect: rect(x0 + 2.0, y0 + 1.5, x0 + g.cell_w - 2.0, y0 + g.cell_h - 1.5),
                radiusX: 8.0,
                radiusY: 8.0,
            };
            rt.FillRoundedRectangle(&rr, &b_sel_fill);
            rt.DrawRoundedRectangle(&rr, &b_sel_bd, 1.15, None);
        } else if cell.is_today {
            let rr = D2D1_ROUNDED_RECT {
                rect: rect(x0 + 2.0, y0 + 1.5, x0 + g.cell_w - 2.0, y0 + g.cell_h - 1.5),
                radiusX: 8.0,
                radiusY: 8.0,
            };
            rt.DrawRoundedRectangle(&rr, &b_sel_bd, 0.9, None);
        }

        let day_brush = if is_selected || cell.is_today {
            &b_acc
        } else if cell.in_current_month {
            &b_txt
        } else {
            &b_dim
        };
        if let Some(ref nf) = num_fmt {
            let d_str = format!("{}", cell.day);
            let num_h = (g.cell_h * 0.56).max(14.0);
            draw_text(rt, nf, &d_str, rect(x0, y0 + 2.0, x0 + g.cell_w, y0 + 2.0 + num_h), day_brush, 2);
        }

        // Subtle sub-label under day number: first tag or activity count (e.g., `12条`)
        if let Some(ref sf) = sub_fmt {
            let sub_top = y0 + (g.cell_h * 0.54).max(16.0);
            let sub_bot = y0 + g.cell_h - 2.0;
            if sub_bot > sub_top + 6.0 {
                if let Some(tag) = first_tag {
                    let short: String = tag.chars().take(3).collect();
                    draw_text(rt, sf, &short, rect(x0 + 1.0, sub_top, x0 + g.cell_w - 1.0, sub_bot), &b_acc, 2);
                } else if count > 0 {
                    let c_str = format!("{count}条");
                    let c_brush = if is_selected { &b_acc } else if cell.in_current_month { &b_muted } else { &b_dim };
                    draw_text(rt, sf, &c_str, rect(x0 + 1.0, sub_top, x0 + g.cell_w - 1.0, sub_bot), c_brush, 2);
                }
            }
        }
        if first_tag.is_some() {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: pt(x0 + g.cell_w - 6.5, y0 + 6.5),
                    radiusX: 2.2,
                    radiusY: 2.2,
                },
                &b_tag_dot,
            );
        }
    }

    // 4. Bottom context strip (date + weekday + tags + narrative)
    if let Some(b_hair) = mk_brush(rt, hairline_col) {
        rt.DrawLine(
            pt(ox + g.pad_x, oy + g.footer_top - 4.0),
            pt(ox + card_w - g.pad_x, oy + g.footer_top - 4.0),
            &b_hair,
            1.0,
            None,
        );
    }
    let is_sel_today = (cal.sel_year, cal.sel_month, cal.sel_day) == today;
    let wk = weekday_cn(cal.sel_year, cal.sel_month, cal.sel_day);
    let mut date_line = format!(
        "{}月{}日 {}{}",
        cal.sel_month,
        cal.sel_day,
        wk,
        if is_sel_today { " · 今天" } else { "" }
    );
    if !cal.sel_tags.is_empty() {
        let tags_str = cal
            .sel_tags
            .iter()
            .take(2)
            .map(|t| format!("#{t}"))
            .collect::<Vec<_>>()
            .join(" ");
        date_line.push_str("  ");
        date_line.push_str(&tags_str);
    }
    if let Ok(df) = ui_fmt(typo, DWRITE_FONT_WEIGHT_SEMI_BOLD, 11.5) {
        let _ = df.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = df.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        draw_text(
            rt,
            &df,
            &date_line,
            rect(ox + g.pad_x, oy + g.footer_top + 2.0, ox + card_w - g.pad_x, oy + g.footer_top + 20.0),
            &b_txt,
            0,
        );
    }
    if let Ok(nf) = ui_fmt(typo, DWRITE_FONT_WEIGHT_NORMAL, 10.5) {
        let _ = nf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = nf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let sub = if cal.sel_total_count > 0 {
            format!("{}条 · {}", cal.sel_total_count, cal.sel_narrative)
        } else {
            "当天暂无记录 · 双击查看时间轴".to_string()
        };
        draw_text(
            rt,
            &nf,
            &sub,
            rect(
                ox + g.pad_x,
                oy + g.footer_top + 24.0,
                ox + card_w - g.pad_x,
                (oy + card_h - 8.0).max(oy + g.footer_top + 40.0),
            ),
            &b_muted,
            0,
        );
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

    #[test]
    fn sticky_action_buttons_hit_test_and_respect_compact_cards() {
        let cfg = DesktopWidgetConfig::for_kind(WidgetKind::StickyNote, 0);
        let (add, edit) = sticky_action_rects(&cfg).expect("default sticky note has action strip");
        assert!(add.2 < edit.0, "add-todo pill sits left of edit pill");
        assert!(edit.2 <= cfg.width as f32 && edit.3 < cfg.height as f32);
        let add_center = ((add.0 + add.2) * 0.5, (add.1 + add.3) * 0.5);
        let edit_center = ((edit.0 + edit.2) * 0.5, (edit.1 + edit.3) * 0.5);
        assert_eq!(sticky_action_hit(&cfg, add_center.0, add_center.1), Some(StickyCardAction::AddTodo));
        assert_eq!(sticky_action_hit(&cfg, edit_center.0, edit_center.1), Some(StickyCardAction::Edit));
        // Text lines above the footer are never mistaken for action buttons.
        assert_eq!(sticky_action_hit(&cfg, add_center.0, add.1 - 4.0), None);
        assert!(sticky_body_bottom(&cfg) <= add.1, "body area ends above action strip");

        // Too-short cards drop the action strip rather than covering content.
        let mut tiny = cfg.clone();
        tiny.height = 90;
        assert_eq!(sticky_action_rects(&tiny), None);
        assert_eq!(sticky_action_hit(&tiny, 100.0, 80.0), None);
        assert!(sticky_body_bottom(&tiny) > 50.0);

        // Compact widths use icon-only pills but keep both actions reachable.
        let mut narrow = cfg.clone();
        narrow.width = 150;
        let (add, edit) = sticky_action_rects(&narrow).expect("narrow card still gets compact actions");
        assert!(edit.2 - edit.0 <= 30.0 && add.2 - add.0 <= 30.0);
        assert!(add.0 >= 0.0);
    }
}
