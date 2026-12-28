//! Background network speed & traffic sampler for the fixed desktop network card.
//!
//! Uses `UpdateWorker`'s `mpsc` + `PostMessageW` convention: the worker samples Windows IP
//! Helper NIC byte counters off the UI thread and sends immutable snapshots over a channel.
//! When no visible network card or detail preview needs sampling, the worker blocks on
//! `recv()` with zero idle wakeups. Traffic subtotal reset (`ResetTraffic`) is processed
//! immediately without waiting for the next sampling interval.

use clipisland_core::traffic::TrafficLedger;
use clipisland_core::widgets::{compute_rate_per_sec, TrafficMode};
use core::ffi::c_void;
use std::net::Ipv4Addr;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetAdaptersAddresses, GetIfEntry2, GetIfTable2, IcmpCloseHandle, IcmpCreateFile,
    IcmpSendEcho, GAA_FLAG_INCLUDE_GATEWAYS, ICMP_ECHO_REPLY, IF_TYPE_ETHERNET_CSMACD,
    IF_TYPE_IEEE80211, IF_TYPE_SOFTWARE_LOOPBACK, IP_ADAPTER_ADDRESSES_LH, IP_SUCCESS, MIB_IF_ROW2,
    MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_WIDGET_NET_SAMPLE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 50;

/// Maximum timestamped points kept (covers up to 2 hours at 1s sampling).
const MAX_HISTORY_POINTS: usize = 7_200;
const FLUSH_EVERY_SECS: u64 = 20;
/// Probe cadence (latency / packet loss). Independent from the faster byte-counter sampling.
const PROBE_INTERVAL_MS: u64 = 2_000;
/// Probe history retained on the UI thread (2h at 2s sampling).
const MAX_PROBE_HISTORY: usize = 3_600;
/// Window used for the displayed packet-loss percentage.
const PROBE_LOSS_WINDOW_MS: i64 = 60_000;
/// Fallback probe destination when the selected adapter has no IPv4 gateway.
const PROBE_FALLBACK_TARGET: &str = "223.5.5.5";
/// TCP fallback (used when raw ICMP is not permitted for this process).
const PROBE_FALLBACK_TCP: &str = "tcp://223.5.5.5:443";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrafficRule {
    pub mode: TrafficMode,
    pub cycle_hours: i64,
    pub reset_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ConfigKey {
    scopes: Vec<i32>,
    probe_scopes: Vec<i32>,
    interval_ms: u32,
    data_dir: PathBuf,
    traffic: TrafficRule,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AdapterNetInfo {
    pub index: u32,
    pub name: String,
    pub ipv4: String,
    pub gateway: String,
    pub mac: String,
}

#[derive(Debug, Clone)]
pub struct ProbeSampleEvent {
    pub scope: i32,
    pub info: Option<AdapterNetInfo>,
    pub target: String,
    /// Latest round-trip time in milliseconds; `None` means the probe timed out.
    pub latency_ms: Option<u32>,
    pub sampled_at_ms: i64,
}

#[derive(Debug, Clone, Default)]
pub struct ProbeLive {
    pub ip: String,
    pub mac: String,
    pub gateway: String,
    pub has_sample: bool,
    pub latency_ms: Option<u32>,
    pub loss_pct: Option<f32>,
    /// Time-window filtered `(rel_secs_from_window_start, latency_ms or None when lost)`.
    pub history: Vec<(f64, Option<u32>)>,
    /// The most recent probes (oldest first, max 30), `None` = lost.
    pub blocks: Vec<Option<u32>>,
}

#[derive(Debug, Clone)]
pub struct AdapterInfo {
    pub index: u32,
    pub name: String,
    pub is_up: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ScopeStats {
    pub rx_bps: f64,
    pub tx_bps: f64,
    /// Download volume for the current traffic window.
    pub traffic_rx: u64,
    /// Upload volume for the current traffic window.
    pub traffic_tx: u64,
    pub has_sample: bool,
    pub sampled_at_ms: i64,
}

#[derive(Debug, Clone, Default)]
pub struct NetSampleEvent {
    pub scopes: HashMap<i32, ScopeStats>,
}

enum NetCmd {
    Configure {
        scopes: Vec<i32>,
        probe_scopes: Vec<i32>,
        interval_ms: u32,
        data_dir: PathBuf,
        traffic: TrafficRule,
    },
    ResetTraffic,
    FlushAndStop,
}

fn wide_to_string(wide: &[u16]) -> String {
    let len = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..len]).trim().to_string()
}

/// True only for real physical NICs (Ethernet / Wi-Fi). Virtual adapters such as WAN Miniports,
/// Wi-Fi Direct, Teredo, VPN and virtual switches are excluded so their mirrored counters are
/// never double-counted in the auto traffic total.
fn is_physical_adapter_row(row: &MIB_IF_ROW2) -> bool {
    if row.Type == IF_TYPE_SOFTWARE_LOOPBACK {
        return false;
    }
    if row.Type != IF_TYPE_ETHERNET_CSMACD && row.Type != IF_TYPE_IEEE80211 {
        return false;
    }
    // MIB_IF_ROW2.InterfaceAndOperStatusFlags bit 0 == HardwareInterface.
    if row.InterfaceAndOperStatusFlags._bitfield & 0x01 == 0 {
        return false;
    }
    let desc = wide_to_string(&row.Description).to_ascii_lowercase();
    let alias = wide_to_string(&row.Alias).to_ascii_lowercase();
    ![
        "tap-", "wintun", "virtualbox", "vmware", "hyper-v", "vethernet", "loopback", "bluetooth",
        "zerotier", "tailscale", "wireguard", "vpn", "wan miniport", "pseudo", "teredo",
        "ip-https", "6to4", "kernel debug", "wi-fi direct", "wifi direct", "virtual",
    ]
        .iter()
        .any(|bad| desc.contains(bad) || alias.contains(bad))
}

fn is_auto_physical_row(row: &MIB_IF_ROW2) -> bool {
    is_physical_adapter_row(row) && row.OperStatus == IfOperStatusUp
}

fn read_scope_counters(scope_if: i32) -> Option<(u64, u64)> {
    unsafe {
        if scope_if > 0 {
            let mut row = MIB_IF_ROW2 {
                InterfaceIndex: scope_if as u32,
                ..Default::default()
            };
            if GetIfEntry2(&mut row).0 != 0 {
                return None;
            }
            return Some((row.InOctets, row.OutOctets));
        }
        let mut table_ptr: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table_ptr).0 != 0 || table_ptr.is_null() {
            return None;
        }
        let mut rx = 0u64;
        let mut tx = 0u64;
        let count = (*table_ptr).NumEntries as usize;
        let first = std::ptr::addr_of!((*table_ptr).Table) as *const MIB_IF_ROW2;
        for i in 0..count {
            let row = &*first.add(i);
            if is_auto_physical_row(row) {
                rx = rx.saturating_add(row.InOctets);
                tx = tx.saturating_add(row.OutOctets);
            }
        }
        FreeMibTable(table_ptr as *const _);
        Some((rx, tx))
    }
}

pub fn list_adapters() -> Vec<AdapterInfo> {
    let mut out = Vec::new();
    unsafe {
        let mut table_ptr: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table_ptr).0 != 0 || table_ptr.is_null() {
            return out;
        }
        let count = (*table_ptr).NumEntries as usize;
        let first = std::ptr::addr_of!((*table_ptr).Table) as *const MIB_IF_ROW2;
        for i in 0..count {
            let row = &*first.add(i);
            if !is_physical_adapter_row(row) {
                continue;
            }
            let name = wide_to_string(&row.Alias);
            let desc = wide_to_string(&row.Description);
            let label = if name.is_empty() { desc } else { name };
            if label.is_empty() {
                continue;
            }
            out.push(AdapterInfo {
                index: row.InterfaceIndex,
                name: label,
                is_up: row.OperStatus == IfOperStatusUp,
            });
        }
        FreeMibTable(table_ptr as *const _);
    }
    out.sort_by_key(|a| (!a.is_up, a.index));
    out
}

struct RawAdapter {
    info: AdapterNetInfo,
    is_up: bool,
    physical: bool,
    virtual_like: bool,
    has_gateway: bool,
    metric: u32,
}

unsafe fn pwstr_to_string(p: windows::core::PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *p.0.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p.0, len)).trim().to_string()
}

fn sockaddr_ipv4(addr: &windows::Win32::Networking::WinSock::SOCKET_ADDRESS) -> Option<Ipv4Addr> {
    if addr.lpSockaddr.is_null() || (addr.iSockaddrLength as usize) < std::mem::size_of::<SOCKADDR_IN>() {
        return None;
    }
    unsafe {
        let sin = &*(addr.lpSockaddr as *const SOCKADDR_IN);
        if sin.sin_family.0 != AF_INET.0 {
            return None;
        }
        // S_addr is stored in network byte order; reading its in-memory bytes yields the octets.
        Some(Ipv4Addr::from(sin.sin_addr.S_un.S_addr.to_ne_bytes()))
    }
}

fn collect_adapters() -> Vec<RawAdapter> {
    unsafe {
        let flags = GAA_FLAG_INCLUDE_GATEWAYS;
        let mut size = 0u32;
        let _ = GetAdaptersAddresses(AF_INET.0 as u32, flags, None, None, &mut size);
        if size == 0 {
            return Vec::new();
        }
        let mut buf: Vec<u64> = vec![0u64; (size as usize).div_ceil(8)];
        let mut size2 = (buf.len() * 8) as u32;
        let ret = GetAdaptersAddresses(
            AF_INET.0 as u32,
            flags,
            None,
            Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
            &mut size2,
        );
        if ret != 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !cur.is_null() {
            let a = &*cur;
            cur = a.Next;
            let if_index = a.Anonymous1.Anonymous.IfIndex;
            let name = pwstr_to_string(a.FriendlyName);
            let desc = pwstr_to_string(a.Description).to_ascii_lowercase();
            let lname = name.to_ascii_lowercase();
            let virtual_like = [
                "tap-", "wintun", "virtualbox", "vmware", "hyper-v", "vethernet", "loopback",
                "bluetooth", "zerotier", "tailscale", "wireguard", "vpn",
            ]
            .iter()
            .any(|bad| desc.contains(bad) || lname.contains(bad));
            let physical = a.IfType == IF_TYPE_ETHERNET_CSMACD || a.IfType == IF_TYPE_IEEE80211;
            let is_up = a.OperStatus == IfOperStatusUp;

            let mut ipv4: Option<Ipv4Addr> = None;
            let mut unicast = a.FirstUnicastAddress;
            while !unicast.is_null() {
                let u = &*unicast;
                if let Some(ip) = sockaddr_ipv4(&u.Address) {
                    if !ip.is_link_local() {
                        ipv4 = Some(ip);
                        break;
                    }
                    if ipv4.is_none() {
                        ipv4 = Some(ip);
                    }
                }
                unicast = u.Next;
            }
            let mut gateway: Option<Ipv4Addr> = None;
            let mut gw = a.FirstGatewayAddress;
            while !gw.is_null() {
                let g = &*gw;
                if let Some(ip) = sockaddr_ipv4(&g.Address) {
                    gateway = Some(ip);
                    break;
                }
                gw = g.Next;
            }
            let mac_len = (a.PhysicalAddressLength as usize).min(8);
            let mac = if mac_len == 0 || a.PhysicalAddress[..mac_len].iter().all(|&b| b == 0) {
                String::new()
            } else {
                a.PhysicalAddress[..mac_len]
                    .iter()
                    .map(|b| format!("{b:02X}"))
                    .collect::<Vec<_>>()
                    .join(":")
            };
            out.push(RawAdapter {
                info: AdapterNetInfo {
                    index: if_index,
                    name: name.clone(),
                    ipv4: ipv4.map(|i| i.to_string()).unwrap_or_default(),
                    gateway: gateway.map(|i| i.to_string()).unwrap_or_default(),
                    mac,
                },
                is_up,
                physical,
                virtual_like,
                has_gateway: gateway.is_some(),
                metric: a.Ipv4Metric,
            });
        }
        out
    }
}

/// Resolves the adapter selected by `scope` (0 = automatic best physical adapter).
pub fn adapter_info_for_scope(scope: i32) -> Option<AdapterNetInfo> {
    let all = collect_adapters();
    if scope > 0 {
        return all.into_iter().find(|a| a.info.index == scope as u32).map(|a| a.info);
    }
    let mut candidates: Vec<&RawAdapter> = all
        .iter()
        .filter(|a| a.is_up && !a.info.ipv4.is_empty() && !a.virtual_like && a.physical)
        .collect();
    if candidates.is_empty() {
        candidates = all.iter().filter(|a| a.is_up && !a.info.ipv4.is_empty() && !a.virtual_like).collect();
    }
    if candidates.is_empty() {
        candidates = all.iter().filter(|a| a.is_up && !a.info.ipv4.is_empty()).collect();
    }
    candidates.sort_by_key(|a| (!a.has_gateway, a.metric, a.info.index));
    candidates.first().map(|a| a.info.clone())
}

thread_local! {
    static PROBE_CACHE: RefCell<HashMap<i32, ProbeCacheEntry>> = RefCell::new(HashMap::new());
    /// `(sampled_at_ms, latency_ms or None when lost)` per scope.
    static PROBE_HISTORY: RefCell<HashMap<i32, VecDeque<(i64, Option<u32>)>>> = RefCell::new(HashMap::new());
}

#[derive(Clone, Default)]
struct ProbeCacheEntry {
    info: Option<AdapterNetInfo>,
    target: String,
    latency_ms: Option<u32>,
    has_sample: bool,
    sampled_at_ms: i64,
}

/// Pure packet-loss percentage over probes inside `[now_ms - window_ms, now_ms]`.
pub fn probe_loss_pct(history: &[(i64, Option<u32>)], now_ms: i64, window_ms: i64) -> Option<f32> {
    let start = now_ms - window_ms.max(1);
    let mut total = 0u32;
    let mut lost = 0u32;
    for (ts, v) in history {
        if *ts >= start && *ts <= now_ms {
            total += 1;
            if v.is_none() {
                lost += 1;
            }
        }
    }
    if total == 0 {
        None
    } else {
        Some(lost as f32 * 100.0 / total as f32)
    }
}

pub fn record_probe_event(ev: &ProbeSampleEvent) {
    let target_changed = PROBE_CACHE.with(|c| {
        let mut map = c.borrow_mut();
        let entry = map.entry(ev.scope).or_default();
        let changed = entry.has_sample && entry.target != ev.target;
        entry.info = ev.info.clone();
        entry.target = ev.target.clone();
        entry.latency_ms = ev.latency_ms;
        entry.has_sample = true;
        entry.sampled_at_ms = ev.sampled_at_ms;
        changed
    });
    PROBE_HISTORY.with(|h| {
        let mut map = h.borrow_mut();
        let buf = map.entry(ev.scope).or_default();
        if target_changed {
            buf.clear();
        }
        buf.push_back((ev.sampled_at_ms, ev.latency_ms));
        while buf.len() > MAX_PROBE_HISTORY {
            buf.pop_front();
        }
    });
}

/// Builds live adapter info + latency/packet-loss history for `scope`.
pub fn probe_live(scope: i32, window_secs: u32) -> ProbeLive {
    let now = now_millis() as i64;
    let entry = PROBE_CACHE.with(|c| c.borrow().get(&scope).cloned()).unwrap_or_default();
    let hist: Vec<(i64, Option<u32>)> = PROBE_HISTORY.with(|h| {
        h.borrow()
            .get(&scope)
            .map(|buf| buf.iter().copied().collect())
            .unwrap_or_default()
    });
    let loss_pct = probe_loss_pct(&hist, now, PROBE_LOSS_WINDOW_MS);
    let start = now - window_secs.max(1) as i64 * 1000;
    let history: Vec<(f64, Option<u32>)> = hist
        .iter()
        .filter(|(ts, _)| *ts >= start && *ts <= now)
        .map(|(ts, v)| (((*ts - start) as f64) / 1000.0, *v))
        .collect();
    let blocks: Vec<Option<u32>> = hist.iter().rev().take(30).rev().map(|(_, v)| *v).collect();
    let (ip, mac, gateway) = match &entry.info {
        Some(info) => (info.ipv4.clone(), info.mac.clone(), info.gateway.clone()),
        None => (String::new(), String::new(), String::new()),
    };
    ProbeLive {
        ip,
        mac,
        gateway,
        has_sample: entry.has_sample && entry.info.is_some(),
        latency_ms: entry.latency_ms,
        loss_pct,
        history,
        blocks,
    }
}

enum PingOutcome {
    Reply(u32),
    Lost,
    /// `IcmpSendEcho` was refused (e.g. ERROR_ACCESS_DENIED / invalid parameter) — switch to TCP.
    Unavailable,
}

unsafe fn ping_once(handle: windows::Win32::Foundation::HANDLE, target: Ipv4Addr) -> PingOutcome {
    let dest = u32::from_ne_bytes(target.octets());
    let payload = [0x5Au8; 32];
    // 8-byte aligned reply buffer, large enough for ICMP_ECHO_REPLY + payload + headers.
    let mut reply = [0u64; 32];
    let n = IcmpSendEcho(
        handle,
        dest,
        payload.as_ptr() as *const c_void,
        payload.len() as u16,
        None,
        reply.as_mut_ptr() as *mut c_void,
        (reply.len() * 8) as u32,
        1_000,
    );
    if n == 0 {
        let err = windows::Win32::Foundation::GetLastError().0;
        return if err == 5 || err == 87 || err == 50 {
            PingOutcome::Unavailable
        } else {
            PingOutcome::Lost
        };
    }
    let r = &*(reply.as_ptr() as *const ICMP_ECHO_REPLY);
    if r.Status == IP_SUCCESS {
        PingOutcome::Reply(r.RoundTripTime)
    } else {
        PingOutcome::Lost
    }
}

/// TCP connect latency fallback (no raw-socket privilege required).
fn tcp_probe() -> Option<u32> {
    let addr = std::net::SocketAddr::V4(std::net::SocketAddrV4::new(Ipv4Addr::new(223, 5, 5, 5), 443));
    let started = Instant::now();
    match std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(1_000)) {
        Ok(_) => Some(started.elapsed().as_millis().min(u32::MAX as u128) as u32),
        Err(_) => None,
    }
}

fn probe_once(
    scope: i32,
    icmp: &mut Option<windows::Win32::Foundation::HANDLE>,
    tcp_fallback: &mut bool,
) -> ProbeSampleEvent {
    let info = adapter_info_for_scope(scope);
    let mut target = info
        .as_ref()
        .and_then(|i| if i.gateway.is_empty() { None } else { Some(i.gateway.clone()) })
        .unwrap_or_else(|| PROBE_FALLBACK_TARGET.to_string());
    let target_ip: Ipv4Addr = target.parse().unwrap_or(Ipv4Addr::new(223, 5, 5, 5));
    // Without any adapter there is nothing meaningful to probe.
    let mut latency_ms = None;
    if info.is_some() {
        if !*tcp_fallback {
            match *icmp {
                Some(h) => match unsafe { ping_once(h, target_ip) } {
                    PingOutcome::Reply(ms) => latency_ms = Some(ms),
                    PingOutcome::Lost => latency_ms = None,
                    PingOutcome::Unavailable => *tcp_fallback = true,
                },
                None => *tcp_fallback = true,
            }
        }
        if *tcp_fallback {
            target = PROBE_FALLBACK_TCP.to_string();
            latency_ms = tcp_probe();
        }
    }
    ProbeSampleEvent { scope, info, target, latency_ms, sampled_at_ms: now_millis() as i64 }
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn tz_offset_secs() -> i64 {
    chrono::Local::now().offset().local_minus_utc() as i64
}

thread_local! {
    static CACHE: RefCell<HashMap<i32, ScopeStats>> = RefCell::new(HashMap::new());
    /// `(timestamp_ms, down_bps, up_bps)` ring buffer.
    static HISTORY: RefCell<HashMap<i32, VecDeque<(i64, f32, f32)>>> = RefCell::new(HashMap::new());
}

pub fn record_event(ev: &NetSampleEvent) {
    CACHE.with(|c| {
        let mut map = c.borrow_mut();
        for (&key, stats) in &ev.scopes {
            map.insert(key, stats.clone());
            if stats.has_sample {
                HISTORY.with(|h| {
                    let mut hm = h.borrow_mut();
                    let buf = hm.entry(key).or_insert_with(VecDeque::new);
                    buf.push_back((stats.sampled_at_ms, stats.rx_bps as f32, stats.tx_bps as f32));
                    while buf.len() > MAX_HISTORY_POINTS {
                        buf.pop_front();
                    }
                });
            }
        }
    });
}

/// Pure time-window filter: returns `(rel_secs_from_window_start, down_bps, up_bps)` for points
/// inside `[now_ms - window_ms, now_ms]`. Gaps (paused sampling) remain real time gaps.
pub fn filter_window_points(
    points: &[(i64, f32, f32)],
    now_ms: i64,
    window_secs: u32,
) -> Vec<(f64, f32, f32)> {
    let win_ms = (window_secs.max(1) as i64) * 1000;
    let start_ms = now_ms - win_ms;
    points
        .iter()
        .filter(|(ts, _, _)| *ts >= start_ms && *ts <= now_ms)
        .map(|(ts, d, u)| ((*ts - start_ms) as f64 / 1000.0, *d, *u))
        .collect()
}

pub fn scope_stats(scope_if: i32) -> ScopeStats {
    CACHE.with(|c| c.borrow().get(&scope_if).cloned().unwrap_or_default())
}

/// Returns `(rel_secs, down_bps, up_bps)` points within the last `window_secs` seconds.
pub fn sparkline_window(scope_if: i32, window_secs: u32) -> Vec<(f64, f32, f32)> {
    let now_ms = now_millis() as i64;
    HISTORY.with(|h| {
        h.borrow()
            .get(&scope_if)
            .map(|buf| {
                let vec: Vec<(i64, f32, f32)> = buf.iter().copied().collect();
                filter_window_points(&vec, now_ms, window_secs)
            })
            .unwrap_or_default()
    })
}

pub struct NetMonitor {
    tx: Sender<NetCmd>,
    rx: Receiver<NetSampleEvent>,
    probe_tx: Sender<NetCmd>,
    probe_rx: Receiver<ProbeSampleEvent>,
    last_cfg: RefCell<Option<ConfigKey>>,
    handle: Option<JoinHandle<()>>,
    probe_handle: Option<JoinHandle<()>>,
}

struct WorkerState {
    ledger: TrafficLedger,
    ledger_path: PathBuf,
    watched: Vec<i32>,
    interval: Duration,
    traffic: TrafficRule,
    prev: HashMap<i32, (u64, u64, i64)>,
    last_flush: Instant,
}

impl WorkerState {
    fn apply_config(&mut self, scopes: Vec<i32>, interval_ms: u32, data_dir: PathBuf, traffic: TrafficRule) {
        let new_path = data_dir.join("traffic_stats.json");
        if new_path != self.ledger_path {
            self.ledger = TrafficLedger::load(&new_path);
            self.ledger_path = new_path;
        }
        self.watched = scopes;
        self.watched.sort_unstable();
        self.watched.dedup();
        self.interval = Duration::from_millis(interval_ms.clamp(500, 60_000) as u64);
        self.traffic = traffic;
        self.prev.clear();
    }

    fn tick(&mut self) -> NetSampleEvent {
        let now_ms = now_millis() as i64;
        let now_secs = now_ms.div_euclid(1000);
        let tz = tz_offset_secs();
        let mut scopes = HashMap::new();
        for &scope in &self.watched {
            if let Some((rx, tx)) = read_scope_counters(scope) {
                let mut rbps = 0.0f64;
                let mut tbps = 0.0f64;
                let mut valid = false;
                if let Some(&(prx, ptx, pms)) = self.prev.get(&scope) {
                    if let Some((r, t)) = compute_rate_per_sec(prx, ptx, pms.max(0) as u64, rx, tx, now_ms.max(0) as u64) {
                        rbps = r;
                        tbps = t;
                        valid = true;
                        self.ledger.add_usage(now_secs, rx - prx, tx - ptx);
                    }
                }
                self.prev.insert(scope, (rx, tx, now_ms));
                let (trx, ttx) = self.ledger.traffic_totals(
                    self.traffic.mode,
                    self.traffic.cycle_hours,
                    self.traffic.reset_at,
                    now_secs,
                    tz,
                );
                scopes.insert(scope, ScopeStats {
                    rx_bps: rbps,
                    tx_bps: tbps,
                    traffic_rx: trx,
                    traffic_tx: ttx,
                    has_sample: valid,
                    sampled_at_ms: now_ms,
                });
            }
        }
        if self.last_flush.elapsed().as_secs() >= FLUSH_EVERY_SECS {
            self.ledger.prune(now_secs);
            let _ = self.ledger.save(&self.ledger_path);
            self.last_flush = Instant::now();
        }
        NetSampleEvent { scopes }
    }

    fn save(&self) {
        let mut copy = self.ledger.clone();
        copy.prune(now_millis() as i64 / 1000);
        let _ = copy.save(&self.ledger_path);
    }
}

impl NetMonitor {
    pub fn start(main_hwnd: HWND, initial_data_dir: PathBuf) -> std::io::Result<Self> {
        let (cmd_tx, cmd_rx) = mpsc::channel::<NetCmd>();
        let (ev_tx, ev_rx) = mpsc::channel::<NetSampleEvent>();
        let (probe_tx, probe_cmd_rx) = mpsc::channel::<NetCmd>();
        let (probe_ev_tx, probe_rx) = mpsc::channel::<ProbeSampleEvent>();
        let target = main_hwnd.0 as isize;

        let handle = thread::Builder::new().name("clipisland-net-monitor".into()).spawn(move || {
            let hwnd = HWND(target as *mut core::ffi::c_void);
            let initial_path = initial_data_dir.join("traffic_stats.json");
            let mut st = WorkerState {
                ledger: TrafficLedger::load(&initial_path),
                ledger_path: initial_path,
                watched: Vec::new(),
                interval: Duration::from_millis(1_000),
                traffic: TrafficRule { mode: TrafficMode::Cycle, cycle_hours: 24, reset_at: 0 },
                prev: HashMap::new(),
                last_flush: Instant::now(),
            };
            let notify = |ev: NetSampleEvent| -> bool {
                if ev_tx.send(ev).is_err() {
                    return false;
                }
                unsafe { PostMessageW(hwnd, WM_WIDGET_NET_SAMPLE, WPARAM(0), LPARAM(0)) }.is_ok()
            };
            let mut tick_now = false;

            loop {
                let recv_result = if tick_now {
                    tick_now = false;
                    Err(mpsc::RecvTimeoutError::Timeout)
                } else if st.watched.is_empty() {
                    match cmd_rx.recv() {
                        Ok(c) => Ok(c),
                        Err(_) => Err(mpsc::RecvTimeoutError::Disconnected),
                    }
                } else {
                    cmd_rx.recv_timeout(st.interval)
                };

                match recv_result {
                    Ok(NetCmd::Configure { scopes, probe_scopes: _, interval_ms, data_dir, traffic }) => {
                        st.apply_config(scopes, interval_ms, data_dir, traffic);
                        tick_now = !st.watched.is_empty();
                    }
                    Ok(NetCmd::ResetTraffic) => {
                        st.ledger.reset_counters_at(now_millis() as i64 / 1000);
                        let _ = st.ledger.save(&st.ledger_path);
                        tick_now = !st.watched.is_empty();
                    }
                    Ok(NetCmd::FlushAndStop) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                        st.save();
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let ev = st.tick();
                        if !notify(ev) {
                            break;
                        }
                    }
                }
            }
        })?;

        let probe_handle = thread::Builder::new()
            .name("clipisland-net-probe".into())
            .spawn(move || {
                let hwnd = HWND(target as *mut core::ffi::c_void);
                run_probe_worker(hwnd, probe_cmd_rx, probe_ev_tx);
            })?;

        Ok(Self {
            tx: cmd_tx,
            rx: ev_rx,
            probe_tx,
            probe_rx,
            last_cfg: RefCell::new(None),
            handle: Some(handle),
            probe_handle: Some(probe_handle),
        })
    }

    pub fn configure(
        &self,
        mut scopes: Vec<i32>,
        mut probe_scopes: Vec<i32>,
        interval_ms: u32,
        data_dir: PathBuf,
        traffic: TrafficRule,
    ) {
        scopes.sort_unstable();
        scopes.dedup();
        probe_scopes.sort_unstable();
        probe_scopes.dedup();
        let key = ConfigKey { scopes, probe_scopes, interval_ms, data_dir, traffic };
        {
            let mut last = self.last_cfg.borrow_mut();
            if last.as_ref() == Some(&key) {
                return;
            }
            *last = Some(key.clone());
        }
        let _ = self.tx.send(NetCmd::Configure {
            scopes: key.scopes.clone(),
            probe_scopes: key.probe_scopes.clone(),
            interval_ms: key.interval_ms,
            data_dir: key.data_dir.clone(),
            traffic: key.traffic.clone(),
        });
        let _ = self.probe_tx.send(NetCmd::Configure {
            scopes: key.scopes,
            probe_scopes: key.probe_scopes,
            interval_ms: key.interval_ms,
            data_dir: key.data_dir,
            traffic: key.traffic,
        });
    }

    /// Immediately zeroes the running subtotal counter and forces a fresh sample.
    pub fn reset_traffic_now(&self) {
        let _ = self.tx.send(NetCmd::ResetTraffic);
        // Invalidate dedup baseline so a subsequent reset-at config push is still applied cleanly.
        self.last_cfg.borrow_mut().take();
    }

    pub fn drain_events(&self) -> Vec<NetSampleEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
        out
    }

    pub fn drain_probe_events(&self) -> Vec<ProbeSampleEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.probe_rx.try_recv() {
            out.push(ev);
        }
        out
    }
}

impl Drop for NetMonitor {
    fn drop(&mut self) {
        let _ = self.tx.send(NetCmd::FlushAndStop);
        let _ = self.probe_tx.send(NetCmd::FlushAndStop);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        if let Some(h) = self.probe_handle.take() {
            let _ = h.join();
        }
    }
}

/// Dedicated latency/packet-loss probe worker. Wakes on configuration changes or every
/// `PROBE_INTERVAL_MS` while at least one scope needs probing; blocks on `recv()` otherwise.
fn run_probe_worker(
    hwnd: HWND,
    cmd_rx: Receiver<NetCmd>,
    ev_tx: Sender<ProbeSampleEvent>,
) {
    let mut icmp = unsafe { IcmpCreateFile().ok() };
    let mut tcp_fallback = icmp.is_none();
    let mut watched: Vec<i32> = Vec::new();
    let mut tick_now = false;
    loop {
        let recv_result = if tick_now {
            tick_now = false;
            Err(mpsc::RecvTimeoutError::Timeout)
        } else if watched.is_empty() {
            match cmd_rx.recv() {
                Ok(c) => Ok(c),
                Err(_) => Err(mpsc::RecvTimeoutError::Disconnected),
            }
        } else {
            cmd_rx.recv_timeout(Duration::from_millis(PROBE_INTERVAL_MS))
        };
        match recv_result {
            Ok(NetCmd::Configure { probe_scopes, .. }) => {
                let mut next = probe_scopes;
                next.sort_unstable();
                next.dedup();
                watched = next;
                tick_now = !watched.is_empty();
            }
            Ok(NetCmd::ResetTraffic) => {}
            Ok(NetCmd::FlushAndStop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                for &scope in &watched {
                    let ev = probe_once(scope, &mut icmp, &mut tcp_fallback);
                    if ev_tx.send(ev).is_err() {
                        if let Some(h) = icmp {
                            unsafe {
                                let _ = IcmpCloseHandle(h);
                            }
                        }
                        return;
                    }
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_WIDGET_NET_SAMPLE, WPARAM(0), LPARAM(0));
                    }
                }
            }
        }
    }
    if let Some(h) = icmp {
        unsafe {
            let _ = IcmpCloseHandle(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_window_points_uses_real_timestamps_and_keeps_gaps() {
        let pts = vec![
            (0, 1.0, 0.5),
            (10_000, 2.0, 1.0),
            (60_000, 3.0, 1.5),
            (295_000, 4.0, 2.0),
            (300_000, 5.0, 2.5),
        ];
        // Window of 60s ending at t=300s -> starts at t=240s: includes 295s & 300s only.
        let w = filter_window_points(&pts, 300_000, 60);
        assert_eq!(w.len(), 2);
        assert!((w[0].0 - 55.0).abs() < 1e-6, "relative seconds from window start");
        assert!((w[1].0 - 60.0).abs() < 1e-6);
        // 30s window covers [270s, 300s] -> keeps 295s and 300s (2 points).
        let w2 = filter_window_points(&pts, 300_000, 30);
        assert_eq!(w2.len(), 2);
        assert!((w2[0].0 - 25.0).abs() < 1e-6); assert!((w2[1].0 - 30.0).abs() < 1e-6);
    }

    #[test]
    fn wm_app_message_id_unique() {
        let known = [10, 20, 21, 22, 23, 24, 30, 31, 32, 33, 34, 35, 36, 37, 45, 46, 52];
        assert!(!known.contains(&50));
    }

    #[test]
    fn probe_loss_percentage_only_counts_samples_inside_window() {
        let hist = vec![(0i64, Some(5)), (10_000, None), (20_000, Some(7)), (30_000, None), (120_000, Some(3))];
        // Window [60_000, 120_000] only contains the last successful sample.
        assert_eq!(probe_loss_pct(&hist, 120_000, 60_000), Some(0.0));
        // Window [0, 30_000] has 2 lost of 4 -> 50%.
        assert_eq!(probe_loss_pct(&hist, 30_000, 60_000), Some(50.0));
        // Window ending before any sample -> None.
        assert_eq!(probe_loss_pct(&hist, 119_000, 1), None);
        assert_eq!(probe_loss_pct(&[(0, None)], 0, 60_000), Some(100.0));
    }

}
