//! Pure native WinHTTP live weather telemetry service powered by Open-Meteo (zero API key,
//! zero external HTTP crates, zero idle CPU via Condvar, 20-minute auto-refresh).

use serde_json::Value;
use std::collections::HashMap;
use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::sync::{Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts, URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_INTERNET_SCHEME,
    WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub use crate::platform_win::messages::WM_WEATHER_UPDATED;

const REFRESH_TTL_MS: i64 = 20 * 60 * 1000;
const ERROR_RETRY_MS: i64 = 90 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WeatherCondition {
    #[default]
    Sunny,
    PartlyCloudy,
    Cloudy,
    Fog,
    Drizzle,
    Rain,
    Storm,
    Snow,
}

impl WeatherCondition {
    pub fn from_wmo(code: i64) -> Self {
        match code {
            0 => WeatherCondition::Sunny,
            1 | 2 => WeatherCondition::PartlyCloudy,
            3 => WeatherCondition::Cloudy,
            45 | 48 => WeatherCondition::Fog,
            51 | 53 | 55 | 56 | 57 => WeatherCondition::Drizzle,
            61 | 63 | 65 | 66 | 67 | 80 | 81 | 82 => WeatherCondition::Rain,
            71 | 73 | 75 | 77 | 85 | 86 => WeatherCondition::Snow,
            95 | 96 | 99 => WeatherCondition::Storm,
            _ => WeatherCondition::PartlyCloudy,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            WeatherCondition::Sunny => "晴朗",
            WeatherCondition::PartlyCloudy => "多云",
            WeatherCondition::Cloudy => "阴天",
            WeatherCondition::Fog => "有雾",
            WeatherCondition::Drizzle => "小雨",
            WeatherCondition::Rain => "降雨",
            WeatherCondition::Storm => "雷阵雨",
            WeatherCondition::Snow => "降雪",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DailyForecast {
    pub day_label: String,
    pub min_c: f32,
    pub max_c: f32,
    pub condition: WeatherCondition,
}

#[derive(Debug, Clone, Default)]
pub struct WeatherSnapshot {
    pub ready: bool,
    pub loading: bool,
    pub city: String,
    pub temp_c: f32,
    pub feels_like_c: f32,
    pub temp_min_c: f32,
    pub temp_max_c: f32,
    pub humidity_pct: u8,
    pub wind_kmh: f32,
    pub condition: WeatherCondition,
    pub condition_label: String,
    pub daily: Vec<DailyForecast>,
    pub updated_at_ms: i64,
    pub error: Option<String>,
}

impl WeatherSnapshot {
    pub fn format_temp(&self, fahrenheit: bool) -> String {
        let v = if fahrenheit {
            self.temp_c * 9.0 / 5.0 + 32.0
        } else {
            self.temp_c
        };
        format!("{:.0}°", v.round())
    }

    pub fn format_range(&self, fahrenheit: bool) -> String {
        let conv = |c: f32| {
            if fahrenheit {
                c * 9.0 / 5.0 + 32.0
            } else {
                c
            }
        };
        format!("{:.0}° / {:.0}°", conv(self.temp_min_c).round(), conv(self.temp_max_c).round())
    }
}

struct PendingReq {
    city_key: String,
    force: bool,
}

struct WeatherService {
    ctrl: Mutex<(usize, Vec<PendingReq>)>,
    cv: Condvar,
    cache: Mutex<HashMap<String, WeatherSnapshot>>,
}

static SERVICE: OnceLock<WeatherService> = OnceLock::new();

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn normalize_city_key(city: &str) -> String {
    city.trim().to_string()
}

fn service() -> &'static WeatherService {
    SERVICE.get_or_init(|| {
        let svc = WeatherService {
            ctrl: Mutex::new((0, Vec::new())),
            cv: Condvar::new(),
            cache: Mutex::new(HashMap::new()),
        };
        let _ = thread::Builder::new()
            .name("clipisland-weather".into())
            .spawn(worker_loop);
        svc
    })
}

fn worker_loop() {
    let svc = service();
    loop {
        let (hwnd_raw, req) = {
            let mut st = svc.ctrl.lock().unwrap();
            while st.1.is_empty() {
                st = svc.cv.wait(st).unwrap();
            }
            let r = st.1.remove(0);
            (st.0, r)
        };

        let now = now_unix_ms();
        let should_fetch = if req.force {
            true
        } else {
            let cache = svc.cache.lock().unwrap();
            match cache.get(&req.city_key) {
                Some(snap) if snap.ready && now - snap.updated_at_ms < REFRESH_TTL_MS => false,
                Some(snap) if snap.error.is_some() && now - snap.updated_at_ms < ERROR_RETRY_MS => {
                    false
                }
                _ => true,
            }
        };
        if !should_fetch {
            continue;
        }

        if let Ok(mut cache) = svc.cache.lock() {
            let entry = cache.entry(req.city_key.clone()).or_default();
            entry.loading = true;
            entry.error = None;
        }

        let result = fetch_weather_for_city(&req.city_key);
        let updated_ms = now_unix_ms();

        if let Ok(mut cache) = svc.cache.lock() {
            match result {
                Ok(mut snap) => {
                    snap.updated_at_ms = updated_ms;
                    snap.loading = false;
                    snap.ready = true;
                    cache.insert(req.city_key.clone(), snap);
                }
                Err(err) => {
                    let entry = cache.entry(req.city_key.clone()).or_default();
                    entry.loading = false;
                    entry.updated_at_ms = updated_ms;
                    entry.error = Some(err);
                }
            }
        }

        let notify_raw = svc
            .ctrl
            .lock()
            .map(|g| if g.0 != 0 { g.0 } else { hwnd_raw })
            .unwrap_or(hwnd_raw);
        if notify_raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    HWND(notify_raw as *mut c_void),
                    WM_WEATHER_UPDATED,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

/// Registers the main island HWND early at startup so initial weather card fetches
/// (which call `snapshot` with `HWND::default()`) always deliver `WM_WEATHER_UPDATED`.
pub fn register_notify_hwnd(notify_hwnd: HWND) {
    if notify_hwnd.0 as usize == 0 {
        return;
    }
    let svc = service();
    if let Ok(mut st) = svc.ctrl.lock() {
        st.0 = notify_hwnd.0 as usize;
    }
}

/// Non-blocking cache lookup; schedules an async background fetch if missing or expired.
pub fn snapshot(city: &str, notify_hwnd: HWND) -> WeatherSnapshot {
    let svc = service();
    let key = normalize_city_key(city);
    let now = now_unix_ms();

    let (snap, need_queue) = {
        let cache = svc.cache.lock().unwrap();
        match cache.get(&key) {
            Some(s) => {
                let stale = if s.ready {
                    now - s.updated_at_ms >= REFRESH_TTL_MS
                } else {
                    !s.loading && (now - s.updated_at_ms >= ERROR_RETRY_MS)
                };
                (s.clone(), stale)
            }
            None => (
                WeatherSnapshot {
                    loading: true,
                    city: if key.is_empty() {
                        "自动定位".to_string()
                    } else {
                        key.clone()
                    },
                    ..Default::default()
                },
                true,
            ),
        }
    };

    if need_queue {
        queue_fetch(&key, notify_hwnd, false);
    }
    snap
}

/// Forces an immediate background refresh for the specified city (empty = auto-locate).
pub fn refresh(city: &str, notify_hwnd: HWND) {
    let key = normalize_city_key(city);
    queue_fetch(&key, notify_hwnd, true);
}

fn queue_fetch(city_key: &str, notify_hwnd: HWND, force: bool) {
    let svc = service();
    if let Ok(mut st) = svc.ctrl.lock() {
        if notify_hwnd.0 as usize != 0 {
            st.0 = notify_hwnd.0 as usize;
        }
        if !st.1.iter().any(|r| r.city_key == city_key && (!force || r.force)) {
            st.1.push(PendingReq {
                city_key: city_key.to_string(),
                force,
            });
            svc.cv.notify_one();
        }
    }
}

fn fetch_weather_for_city(city: &str) -> Result<WeatherSnapshot, String> {
    let (resolved_city, lat, lon) = if city.is_empty() {
        resolve_location_by_ip()?
    } else {
        geocode_city(city)?
    };

    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat:.4}&longitude={lon:.4}\
         &current=temperature_2m,relative_humidity_2m,apparent_temperature,weather_code,wind_speed_10m\
         &daily=weather_code,temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=4"
    );
    let body = http_get_text(&url)?;
    let root: Value = serde_json::from_str(&body).map_err(|_| "天气数据解析失败".to_string())?;
    let cur = root.get("current").ok_or("缺少实时天气字段")?;
    let temp_c = cur.get("temperature_2m").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    let feels_like_c = cur
        .get("apparent_temperature")
        .and_then(|v| v.as_f64())
        .unwrap_or(temp_c as f64) as f32;
    let humidity_pct = cur
        .get("relative_humidity_2m")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
        .clamp(0.0, 100.0) as u8;
    let wind_kmh = cur.get("wind_speed_10m").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    let code = cur.get("weather_code").and_then(|v| v.as_i64()).unwrap_or(1);
    let condition = WeatherCondition::from_wmo(code);

    let mut temp_min_c = temp_c - 3.0;
    let mut temp_max_c = temp_c + 3.0;
    let mut daily_out = Vec::new();
    if let Some(daily) = root.get("daily") {
        let dates = daily.get("time").and_then(|v| v.as_array());
        let mins = daily.get("temperature_2m_min").and_then(|v| v.as_array());
        let maxs = daily.get("temperature_2m_max").and_then(|v| v.as_array());
        let codes = daily.get("weather_code").and_then(|v| v.as_array());
        if let (Some(dates), Some(mins), Some(maxs), Some(codes)) = (dates, mins, maxs, codes) {
            if let (Some(lo), Some(hi)) = (
                mins.first().and_then(|v| v.as_f64()),
                maxs.first().and_then(|v| v.as_f64()),
            ) {
                temp_min_c = lo as f32;
                temp_max_c = hi as f32;
            }
            let labels = ["今天", "明天", "后天", "大后天"];
            for i in 0..dates.len().min(3) {
                let d_min = mins.get(i).and_then(|v| v.as_f64()).unwrap_or(temp_min_c as f64) as f32;
                let d_max = maxs.get(i).and_then(|v| v.as_f64()).unwrap_or(temp_max_c as f64) as f32;
                let d_code = codes.get(i).and_then(|v| v.as_i64()).unwrap_or(code);
                let lbl = labels
                    .get(i)
                    .copied()
                    .map(String::from)
                    .unwrap_or_else(|| {
                        dates
                            .get(i)
                            .and_then(|v| v.as_str())
                            .map(|s| s.chars().skip(5).collect())
                            .unwrap_or_default()
                    });
                daily_out.push(DailyForecast {
                    day_label: lbl,
                    min_c: d_min,
                    max_c: d_max,
                    condition: WeatherCondition::from_wmo(d_code),
                });
            }
        }
    }

    Ok(WeatherSnapshot {
        ready: true,
        loading: false,
        city: resolved_city,
        temp_c,
        feels_like_c,
        temp_min_c,
        temp_max_c,
        humidity_pct,
        wind_kmh,
        condition,
        condition_label: condition.label_zh().to_string(),
        daily: daily_out,
        updated_at_ms: 0,
        error: None,
    })
}

fn resolve_location_by_ip() -> Result<(String, f64, f64), String> {
    if let Ok(text) = http_get_text("https://get.geojs.io/v1/ip/geo.json") {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            let lat = v
                .get("latitude")
                .and_then(|x| x.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| x.as_f64()));
            let lon = v
                .get("longitude")
                .and_then(|x| x.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| x.as_f64()));
            if let (Some(la), Some(lo)) = (lat, lon) {
                let city = v
                    .get("city")
                    .and_then(|x| x.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| v.get("region").and_then(|x| x.as_str()))
                    .unwrap_or("本地")
                    .to_string();
                return Ok((city, la, lo));
            }
        }
    }
    if let Ok(text) = http_get_text("https://ipwho.is/") {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            if let (Some(la), Some(lo)) = (
                v.get("latitude").and_then(|x| x.as_f64()),
                v.get("longitude").and_then(|x| x.as_f64()),
            ) {
                let city = v
                    .get("city")
                    .and_then(|x| x.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("本地")
                    .to_string();
                return Ok((city, la, lo));
            }
        }
    }
    Err("无法自动定位，请在详情页填写城市名".to_string())
}

fn geocode_city(city: &str) -> Result<(String, f64, f64), String> {
    let encoded = percent_encode(city);
    let url = format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={encoded}&count=1&language=zh&format=json"
    );
    let text = http_get_text(&url)?;
    let root: Value = serde_json::from_str(&text).map_err(|_| "城市解析失败".to_string())?;
    let first = root
        .get("results")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .ok_or_else(|| format!("未找到城市「{city}」"))?;
    let name = first
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or(city)
        .to_string();
    let lat = first.get("latitude").and_then(|v| v.as_f64()).ok_or("缺少纬度")?;
    let lon = first.get("longitude").and_then(|v| v.as_f64()).ok_or("缺少经度")?;
    Ok((name, lat, lon))
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

struct WinHttpGuard(*mut c_void);
impl Drop for WinHttpGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn http_get_text(url: &str) -> Result<String, String> {
    unsafe {
        let ua = to_wide_null(OsStr::new("ClipIsland-Weather/1.0"));
        let mut h_session = WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h_session.is_null() {
            h_session = WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_NO_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            );
        }
        if h_session.is_null() {
            return Err("无法初始化网络请求".to_string());
        }
        let _sess = WinHttpGuard(h_session);
        let _ = WinHttpSetTimeouts(h_session, 6000, 6000, 6000, 8000);

        let url_w = to_wide_null(OsStr::new(url));
        let mut host_buf = vec![0u16; 256];
        let mut path_buf = vec![0u16; 2048];
        let mut comps = URL_COMPONENTS {
            dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
            lpszHostName: windows::core::PWSTR(host_buf.as_mut_ptr()),
            dwHostNameLength: host_buf.len() as u32,
            lpszUrlPath: windows::core::PWSTR(path_buf.as_mut_ptr()),
            dwUrlPathLength: path_buf.len() as u32,
            ..Default::default()
        };
        WinHttpCrackUrl(&url_w[..url_w.len() - 1], 0, &mut comps)
            .map_err(|_| "无效天气接口地址".to_string())?;
        host_buf[comps.dwHostNameLength as usize] = 0;
        path_buf[comps.dwUrlPathLength as usize] = 0;

        let h_conn = WinHttpConnect(h_session, PCWSTR(host_buf.as_ptr()), comps.nPort, 0);
        if h_conn.is_null() {
            return Err("无法连接天气服务器".to_string());
        }
        let _conn = WinHttpGuard(h_conn);

        let verb_w = to_wide_null(OsStr::new("GET"));
        let flags = if comps.nScheme == WINHTTP_INTERNET_SCHEME(2) {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let h_req = WinHttpOpenRequest(
            h_conn,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_buf.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if h_req.is_null() {
            return Err("创建天气请求失败".to_string());
        }
        let _req = WinHttpGuard(h_req);

        let hdr_w = to_wide_null(OsStr::new("Accept: application/json\r\n"));
        WinHttpSendRequest(h_req, Some(&hdr_w[..hdr_w.len() - 1]), None, 0, 0, 0)
            .map_err(|_| "天气请求失败，请检查网络".to_string())?;
        WinHttpReceiveResponse(h_req, std::ptr::null_mut())
            .map_err(|_| "天气响应超时".to_string())?;

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            h_req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut _),
            &mut status_len,
            std::ptr::null_mut(),
        );
        if !(200..300).contains(&status) {
            return Err(format!("天气服务返回 HTTP {status}"));
        }

        let mut bytes: Vec<u8> = Vec::with_capacity(4096);
        loop {
            let mut avail: u32 = 0;
            if WinHttpQueryDataAvailable(h_req, &mut avail).is_err() || avail == 0 {
                break;
            }
            let chunk_len = (avail as usize).min(16 * 1024);
            let mut chunk = vec![0u8; chunk_len];
            let mut read: u32 = 0;
            if WinHttpReadData(h_req, chunk.as_mut_ptr() as *mut _, chunk_len as u32, &mut read)
                .is_err()
                || read == 0
            {
                break;
            }
            bytes.extend_from_slice(&chunk[..read as usize]);
            if bytes.len() > 256 * 1024 {
                break;
            }
        }
        String::from_utf8(bytes).map_err(|_| "天气响应编码异常".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_wmo_codes_cleanly() {
        assert_eq!(WeatherCondition::from_wmo(0), WeatherCondition::Sunny);
        assert_eq!(WeatherCondition::from_wmo(2), WeatherCondition::PartlyCloudy);
        assert_eq!(WeatherCondition::from_wmo(63), WeatherCondition::Rain);
        assert_eq!(WeatherCondition::from_wmo(95), WeatherCondition::Storm);
        assert_eq!(WeatherCondition::from_wmo(73), WeatherCondition::Snow);
    }
}
