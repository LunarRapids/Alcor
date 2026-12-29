//! Demand-driven real-time network latency (ICMP Echo / Ping) probe using Windows' native
//! `iphlpapi.dll` (`IcmpCreateFile` / `IcmpSendEcho` / `IcmpCloseHandle`) — standard user rights.
//!
//! Power & privacy discipline:
//! - Strictly 0 packets, 0 threads, 0 CPU when disabled (i.e. when Ping is not placed in any
//!   active Desktop Monitor or Taskbar Monitor).
//! - Default target is the active interface's IPv4 router gateway (auto-discovered via
//!   `GetAdaptersAddresses` with `GAA_FLAG_INCLUDE_GATEWAYS`), cached for 15 s.

use std::net::{Ipv4Addr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Target selection mode for the Ping latency probe.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PingTargetMode {
    /// Current default IPv4 router gateway (default; zero external internet traffic).
    #[default]
    Gateway,
    /// Public DNS node (`223.5.5.5`, `1.1.1.1`, `8.8.8.8`, or custom IP/hostname).
    Host(String),
}

/// Latest ICMP Echo latency measurement.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PingSnapshot {
    /// Round-trip latency in milliseconds (`None` when unreachable / timeout / not yet measured).
    pub rtt_ms: Option<f32>,
    /// Resolved IPv4 target string (e.g. `192.168.1.1` or `223.5.5.5`).
    pub target: String,
    /// Whether `target` was resolved from the local default gateway.
    pub is_gateway: bool,
    /// True when the last echo timed out or failed to reach the target.
    pub timeout: bool,
}

/// Discovers the IPv4 default gateway of the primary active non-loopback adapter.
#[cfg(windows)]
pub fn default_gateway_ipv4() -> Option<Ipv4Addr> {
    use windows::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_DNS_SERVER
        | GAA_FLAG_SKIP_MULTICAST;
    let mut size = 16 * 1024u32;
    let mut buf = crate::util::AlignedBuf::with_capacity(size as usize);
    let mut ok = false;
    for _ in 0..3 {
        let err = unsafe {
            GetAdaptersAddresses(AF_INET.0 as u32, flags, None, Some(buf.as_mut_ptr().cast()), &mut size)
        };
        match err {
            0 => {
                ok = true;
                break;
            }
            111 => buf.grow_to(size as usize),
            _ => return None,
        }
    }
    if !ok {
        return None;
    }

    let mut cur: *const IP_ADAPTER_ADDRESSES_LH = buf.as_ptr().cast();
    // Prefer non-tunnel physical interfaces (IfType != 131) over VPN/tunnel adapters.
    let mut best: Option<(bool, u32, Ipv4Addr)> = None;
    while !cur.is_null() {
        let adapter = unsafe { &*cur };
        if adapter.OperStatus == IfOperStatusUp && adapter.IfType != 24 {
            let is_tunnel = adapter.IfType == 131;
            let mut gw = adapter.FirstGatewayAddress;
            while !gw.is_null() {
                let g = unsafe { &*gw };
                if !g.Address.lpSockaddr.is_null()
                    && g.Address.iSockaddrLength >= std::mem::size_of::<SOCKADDR_IN>() as i32
                {
                    let sin = unsafe {
                        std::ptr::read_unaligned(g.Address.lpSockaddr.cast::<SOCKADDR_IN>())
                    };
                    if sin.sin_family == AF_INET {
                        let ip = Ipv4Addr::from(unsafe { sin.sin_addr.S_un.S_addr }.to_ne_bytes());
                        if !ip.is_unspecified() && !ip.is_loopback() {
                            let metric = adapter.Ipv4Metric;
                            if best.is_none_or(|(bt, bm, _)| (is_tunnel, metric) < (bt, bm)) {
                                best = Some((is_tunnel, metric, ip));
                            }
                        }
                    }
                }
                gw = g.Next;
            }
        }
        cur = adapter.Next;
    }
    best.map(|(_, _, ip)| ip)
}

#[cfg(not(windows))]
pub fn default_gateway_ipv4() -> Option<Ipv4Addr> {
    None
}

/// Sends a single native ICMP Echo packet (32-byte payload, standard user rights) and returns
/// the round-trip time in milliseconds, or `None` on timeout/failure.
#[cfg(windows)]
pub fn icmp_echo_once(target: Ipv4Addr, timeout_ms: u32) -> Option<f32> {
    use std::ffi::c_void;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::core::{PCSTR, w};

    // On 64-bit Windows `IcmpSendEcho` returns `ICMP_ECHO_REPLY32` (4-byte data/options pointers).
    // Reading status (offset 4) and round_trip_time (offset 8) from an 8-byte aligned stack buffer
    // avoids both heap allocation and any pointer-width struct mismatch or alignment UB.
    #[repr(C, align(8))]
    struct AlignedReplyBuf([u8; 160]);

    type IcmpCreateFileFn = unsafe extern "system" fn() -> HANDLE;
    type IcmpCloseHandleFn = unsafe extern "system" fn(HANDLE) -> i32;
    type IcmpSendEchoFn = unsafe extern "system" fn(
        HANDLE,
        u32,
        *const c_void,
        u16,
        *const c_void,
        *mut c_void,
        u32,
        u32,
    ) -> u32;

    struct Procs {
        create: IcmpCreateFileFn,
        close: IcmpCloseHandleFn,
        send: IcmpSendEchoFn,
    }

    static PROCS: OnceLock<Option<Procs>> = OnceLock::new();
    let procs = PROCS.get_or_init(|| unsafe {
        let hmod = LoadLibraryW(w!("iphlpapi.dll")).ok()?;
        let create: IcmpCreateFileFn = std::mem::transmute(GetProcAddress(
            hmod,
            PCSTR(c"IcmpCreateFile".as_ptr().cast()),
        )?);
        let close: IcmpCloseHandleFn = std::mem::transmute(GetProcAddress(
            hmod,
            PCSTR(c"IcmpCloseHandle".as_ptr().cast()),
        )?);
        let send: IcmpSendEchoFn = std::mem::transmute(GetProcAddress(
            hmod,
            PCSTR(c"IcmpSendEcho".as_ptr().cast()),
        )?);
        Some(Procs {
            create,
            close,
            send,
        })
    })
    .as_ref()?;

    let handle = unsafe { (procs.create)() };
    if handle.is_invalid() || handle.0.is_null() {
        return None;
    }

    let payload = [0x41u8; 32];
    let mut reply_buf = AlignedReplyBuf([0u8; 160]);
    let dest = u32::from_ne_bytes(target.octets());
    let start = Instant::now();
    let count = unsafe {
        (procs.send)(
            handle,
            dest,
            payload.as_ptr().cast(),
            payload.len() as u16,
            std::ptr::null(),
            reply_buf.0.as_mut_ptr().cast(),
            reply_buf.0.len() as u32,
            timeout_ms.clamp(200, 4000),
        )
    };
    let elapsed_ms = start.elapsed().as_secs_f32() * 1000.0;
    unsafe {
        let _ = (procs.close)(handle);
    }

    if count == 0 {
        return None;
    }
    let status = u32::from_ne_bytes([
        reply_buf.0[4],
        reply_buf.0[5],
        reply_buf.0[6],
        reply_buf.0[7],
    ]);
    if status != 0 {
        return None;
    }
    let round_trip_time = u32::from_ne_bytes([
        reply_buf.0[8],
        reply_buf.0[9],
        reply_buf.0[10],
        reply_buf.0[11],
    ]);
    // `round_trip_time` is integer ms (often 0 on LAN); use sub-ms wall-clock precision when < 2 ms.
    let rtt = if round_trip_time == 0 {
        elapsed_ms.clamp(0.1, 1.5)
    } else {
        round_trip_time as f32
    };
    Some(rtt)
}

#[cfg(not(windows))]
pub fn icmp_echo_once(_target: Ipv4Addr, _timeout_ms: u32) -> Option<f32> {
    None
}

/// Resolves a `PingTargetMode` into `(Ipv4Addr, display_target, is_gateway)`.
pub fn resolve_target(mode: &PingTargetMode) -> Option<(Ipv4Addr, String, bool)> {
    match mode {
        PingTargetMode::Gateway => {
            let gw = default_gateway_ipv4()?;
            Some((gw, gw.to_string(), true))
        }
        PingTargetMode::Host(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                let gw = default_gateway_ipv4()?;
                return Some((gw, gw.to_string(), true));
            }
            if let Ok(ip) = trimmed.parse::<Ipv4Addr>() {
                return Some((ip, ip.to_string(), false));
            }
            let addr = (trimmed, 0)
                .to_socket_addrs()
                .ok()?
                .find_map(|sa| match sa.ip() {
                    std::net::IpAddr::V4(v4) => Some(v4),
                    std::net::IpAddr::V6(_) => None,
                })?;
            Some((addr, trimmed.to_owned(), false))
        }
    }
}

/// Runs a one-shot ping measurement for MCP / on-demand queries without starting the background worker.
pub fn probe_once(mode: &PingTargetMode) -> PingSnapshot {
    let Some((ip, label, is_gateway)) = resolve_target(mode) else {
        return PingSnapshot {
            rtt_ms: None,
            target: String::new(),
            is_gateway: matches!(mode, PingTargetMode::Gateway),
            timeout: true,
        };
    };
    let rtt_ms = icmp_echo_once(ip, 1000);
    PingSnapshot {
        rtt_ms,
        target: label,
        is_gateway,
        timeout: rtt_ms.is_none(),
    }
}

struct SharedState {
    enabled: AtomicBool,
    mode: Mutex<PingTargetMode>,
    snapshot: Mutex<PingSnapshot>,
    wake: (Mutex<u64>, Condvar),
    worker_started: AtomicBool,
}

static PING_STATE: OnceLock<Arc<SharedState>> = OnceLock::new();

fn shared() -> &'static Arc<SharedState> {
    PING_STATE.get_or_init(|| {
        Arc::new(SharedState {
            enabled: AtomicBool::new(false),
            mode: Mutex::new(PingTargetMode::Gateway),
            snapshot: Mutex::new(PingSnapshot::default()),
            wake: (Mutex::new(0), Condvar::new()),
            worker_started: AtomicBool::new(false),
        })
    })
}

/// Enables or disables background 2-second Ping sampling and updates the target mode.
/// When `enabled == false`, the worker sleeps indefinitely on a `Condvar` (0 packets, 0 CPU).
pub fn configure_ping_service(enabled: bool, mode: PingTargetMode) {
    let s = shared();
    let prev_enabled = s.enabled.swap(enabled, Ordering::AcqRel);
    let mode_changed = {
        let mut guard = s.mode.lock().unwrap_or_else(|e| e.into_inner());
        let changed = *guard != mode;
        *guard = mode.clone();
        changed
    };
    if !prev_enabled || mode_changed {
        let mut snap = s.snapshot.lock().unwrap_or_else(|e| e.into_inner());
        snap.rtt_ms = None;
        snap.timeout = false;
        if mode_changed {
            snap.target.clear();
            snap.is_gateway = matches!(mode, PingTargetMode::Gateway);
        }
    }
    if !enabled {
        if prev_enabled {
            let (lock, cvar) = &s.wake;
            let mut seq = lock.lock().unwrap_or_else(|e| e.into_inner());
            *seq = seq.wrapping_add(1);
            cvar.notify_all();
        }
        return;
    }
    if !s.worker_started.swap(true, Ordering::AcqRel) {
        let worker_state = s.clone();
        if std::thread::Builder::new()
            .name("alcor-ping".into())
            .spawn(move || ping_worker_loop(worker_state))
            .is_err()
        {
            s.worker_started.store(false, Ordering::Release);
        }
    } else if !prev_enabled || mode_changed {
        let (lock, cvar) = &s.wake;
        let mut seq = lock.lock().unwrap_or_else(|e| e.into_inner());
        *seq = seq.wrapping_add(1);
        cvar.notify_all();
    }
}

/// Wakes the background ping worker when display power or session lock state changes,
/// so the worker parks with zero timer wakeups while asleep and resumes immediately on wake.
pub(crate) fn notify_power_state_changed() {
    if let Some(s) = PING_STATE.get() {
        let (lock, cvar) = &s.wake;
        let mut seq = lock.lock().unwrap_or_else(|e| e.into_inner());
        *seq = seq.wrapping_add(1);
        cvar.notify_all();
    }
}

/// Returns the latest cached `PingSnapshot` (`None` when the Ping service is currently disabled).
pub fn latest_ping() -> Option<PingSnapshot> {
    let s = shared();
    if !s.enabled.load(Ordering::Acquire) {
        return None;
    }
    let snap = s.snapshot.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Some(snap)
}

fn ping_worker_loop(s: Arc<SharedState>) {
    crate::qos::apply_background_eco_qos();
    let mut cached_target: Option<(PingTargetMode, Ipv4Addr, String, bool, Instant)> = None;
    loop {
        if !s.enabled.load(Ordering::Acquire) {
            let (lock, cvar) = &s.wake;
            let mut seq = lock.lock().unwrap_or_else(|e| e.into_inner());
            while !s.enabled.load(Ordering::Acquire) {
                seq = cvar.wait(seq).unwrap_or_else(|e| e.into_inner());
            }
            cached_target = None;
        }
        // Pause ICMP probes while display is off or session is locked (zero wakeups until resumed).
        if !crate::qos::is_display_on() || crate::qos::is_session_locked() {
            let (lock, cvar) = &s.wake;
            let seq = lock.lock().unwrap_or_else(|e| e.into_inner());
            drop(
                cvar.wait_while(seq, |_| {
                    s.enabled.load(Ordering::Acquire)
                        && (!crate::qos::is_display_on() || crate::qos::is_session_locked())
                })
                .unwrap_or_else(|e| e.into_inner()),
            );
            continue;
        }

        // Capture wake generation BEFORE reading mode / sending probe so an in-flight
        // reconfiguration is never overwritten by the old target's result and never waits 2s.
        let before = *s.wake.0.lock().unwrap_or_else(|e| e.into_inner());
        let mode = s.mode.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let resolved = match &cached_target {
            Some((m, ip, label, is_gw, at))
                if *m == mode && at.elapsed() < Duration::from_secs(15) =>
            {
                Some((*ip, label.clone(), *is_gw))
            }
            _ => {
                let fresh = resolve_target(&mode);
                if let Some((ip, ref label, is_gw)) = fresh {
                    cached_target = Some((mode.clone(), ip, label.clone(), is_gw, Instant::now()));
                } else {
                    cached_target = None;
                }
                fresh
            }
        };

        let snap = if let Some((ip, label, is_gateway)) = resolved {
            let rtt_ms = icmp_echo_once(ip, 1000);
            PingSnapshot {
                rtt_ms,
                target: label,
                is_gateway,
                timeout: rtt_ms.is_none(),
            }
        } else {
            PingSnapshot {
                rtt_ms: None,
                target: String::new(),
                is_gateway: matches!(mode, PingTargetMode::Gateway),
                timeout: true,
            }
        };

        let (lock, cvar) = &s.wake;
        let seq = lock.lock().unwrap_or_else(|e| e.into_inner());
        if *seq == before && s.enabled.load(Ordering::Acquire) {
            *s.snapshot.lock().unwrap_or_else(|e| e.into_inner()) = snap;
        }
        let _ = cvar
            .wait_timeout_while(seq, Duration::from_secs(2), |g| {
                *g == before && s.enabled.load(Ordering::Acquire)
            })
            .unwrap_or_else(|e| e.into_inner());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_ping_service_returns_none() {
        configure_ping_service(false, PingTargetMode::Gateway);
        assert!(latest_ping().is_none());
    }

    #[test]
    fn resolves_literal_ipv4_without_dns() {
        let (ip, label, is_gw) =
            resolve_target(&PingTargetMode::Host("223.5.5.5".to_owned())).unwrap();
        assert_eq!(ip, Ipv4Addr::new(223, 5, 5, 5));
        assert_eq!(label, "223.5.5.5");
        assert!(!is_gw);
    }

    #[cfg(windows)]
    #[test]
    fn loopback_icmp_echo_succeeds_without_admin() {
        let rtt = icmp_echo_once(Ipv4Addr::LOCALHOST, 1000);
        assert!(rtt.is_some_and(|ms| ms > 0.0 && ms < 200.0));
    }
}
