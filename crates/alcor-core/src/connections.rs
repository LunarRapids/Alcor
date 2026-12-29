//! TCP and UDP endpoints with their owning process (what `netstat -ano` shows).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    /// `tcp` | `udp`
    pub protocol: &'static str,
    pub ipv6: bool,
    pub local_address: String,
    pub local_port: u16,
    /// None for listening TCP sockets and for UDP.
    pub remote_address: Option<String>,
    pub remote_port: Option<u16>,
    /// TCP only: `listen` | `established` | `synSent` | `synReceived` | `finWait1` |
    /// `finWait2` | `closeWait` | `closing` | `lastAck` | `timeWait` | `closed`
    pub state: Option<&'static str>,
    pub pid: u32,
}

/// Exposure scope of a listening TCP socket or bound UDP socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PortExposure {
    /// Bound strictly to a loopback address (`127.0.0.0/8` or `::1`).
    Loopback,
    /// Bound to wildcard (`0.0.0.0`, `::`) or a non-loopback LAN/WAN interface address.
    External,
}

impl Connection {
    /// Returns the exposure classification for listening TCP sockets and fixed-port
    /// (`local_port < 49152`) UDP sockets, or `None` for non-listening TCP sessions
    /// (`established`, `timeWait`, etc.) and ephemeral outbound UDP sockets (`>= 49152`).
    pub fn exposure(&self) -> Option<PortExposure> {
        let is_tcp_listen = self.state == Some("listen");
        let is_fixed_udp = self.protocol == "udp" && self.local_port > 0 && self.local_port < 49152;
        if !is_tcp_listen && !is_fixed_udp {
            return None;
        }
        let addr = self.local_address.trim();
        if let Ok(v4) = addr.parse::<std::net::Ipv4Addr>() {
            return Some(if v4.is_loopback() {
                PortExposure::Loopback
            } else {
                PortExposure::External
            });
        }
        if let Ok(v6) = addr.parse::<std::net::Ipv6Addr>() {
            if v6.is_loopback() {
                return Some(PortExposure::Loopback);
            }
            if let Some(mapped) = v6.to_ipv4_mapped()
                && mapped.is_loopback()
            {
                return Some(PortExposure::Loopback);
            }
            return Some(PortExposure::External);
        }
        Some(PortExposure::External)
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ConnectionWire {
    protocol: String,
    ipv6: bool,
    local_address: String,
    local_port: u16,
    remote_address: Option<String>,
    remote_port: Option<u16>,
    state: Option<String>,
    pid: u32,
}

impl<'de> serde::Deserialize<'de> for Connection {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let w = <ConnectionWire as serde::Deserialize>::deserialize(deserializer)?;
        Ok(Self {
            protocol: if w.protocol.is_empty() {
                ""
            } else {
                crate::serde_intern::intern(&w.protocol, crate::serde_intern::CONNECTION_PROTOCOLS)
            },
            ipv6: w.ipv6,
            local_address: w.local_address,
            local_port: w.local_port,
            remote_address: w.remote_address,
            remote_port: w.remote_port,
            state: w
                .state
                .map(|s| crate::serde_intern::intern(&s, crate::serde_intern::CONNECTION_STATES)),
            pid: w.pid,
        })
    }
}

#[cfg(windows)]
mod native {
    use std::net::{Ipv4Addr, Ipv6Addr};

    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
    use windows::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP_STATE_DELETE_TCB, MIB_TCP6ROW_OWNER_PID,
        MIB_TCPROW_LH, MIB_TCPROW_LH_0, MIB_TCPROW_OWNER_PID, MIB_UDP6ROW_OWNER_PID,
        MIB_UDPROW_OWNER_PID, SetTcpEntry, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
    };
    use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};

    use super::Connection;
    use crate::actions::ActionError;
    use crate::util::AlignedBuf;

    pub fn list() -> Vec<Connection> {
        let mut out = Vec::new();
        let mut buf = AlignedBuf::with_capacity(64 * 1024);
        tcp4(&mut out, &mut buf);
        tcp6(&mut out, &mut buf);
        udp4(&mut out, &mut buf);
        udp6(&mut out, &mut buf);
        out
    }

    /// Ports are stored in network byte order in the low 16 bits.
    fn port(raw: u32) -> u16 {
        u16::from_be(raw as u16)
    }

    fn table(
        buf: &mut AlignedBuf,
        fill: impl Fn(Option<*mut core::ffi::c_void>, &mut u32) -> u32,
    ) -> bool {
        let mut size = 0u32;
        for _ in 0..4 {
            size = size.max(buf.len() as u32);
            match fill(Some(buf.as_mut_ptr()), &mut size) {
                r if r == NO_ERROR.0 => return true,
                r if r == ERROR_INSUFFICIENT_BUFFER.0 => {
                    if !buf.try_grow_to((size as usize).saturating_add(4096)) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        false
    }

    /// Rows of a `MIB_*TABLE_OWNER_PID`: a u32 count followed by the rows.
    fn rows<T>(buf: &AlignedBuf) -> &[T] {
        let count = unsafe { *(buf.as_ptr() as *const u32) } as usize;
        // Rows start at the first offset aligned for T after the count.
        let offset = std::mem::align_of::<T>().max(4);
        let max = (buf.len() - offset) / std::mem::size_of::<T>();
        unsafe { std::slice::from_raw_parts(buf.as_ptr().add(offset) as *const T, count.min(max)) }
    }

    fn tcp_state(state: u32) -> &'static str {
        match state {
            1 => "closed",
            2 => "listen",
            3 => "synSent",
            4 => "synReceived",
            5 => "established",
            6 => "finWait1",
            7 => "finWait2",
            8 => "closeWait",
            9 => "closing",
            10 => "lastAck",
            11 => "timeWait",
            _ => "closed",
        }
    }

    fn tcp4(out: &mut Vec<Connection>, buf: &mut AlignedBuf) {
        if !table(buf, |p, size| unsafe {
            GetExtendedTcpTable(p, size, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_ALL, 0)
        }) {
            return;
        }
        for r in rows::<MIB_TCPROW_OWNER_PID>(buf) {
            let listening = r.dwState == 2;
            out.push(Connection {
                protocol: "tcp",
                ipv6: false,
                local_address: Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()).to_string(),
                local_port: port(r.dwLocalPort),
                remote_address: (!listening)
                    .then(|| Ipv4Addr::from(r.dwRemoteAddr.to_ne_bytes()).to_string()),
                remote_port: (!listening).then(|| port(r.dwRemotePort)),
                state: Some(tcp_state(r.dwState)),
                pid: r.dwOwningPid,
            });
        }
    }

    fn tcp6(out: &mut Vec<Connection>, buf: &mut AlignedBuf) {
        if !table(buf, |p, size| unsafe {
            GetExtendedTcpTable(
                p,
                size,
                false,
                AF_INET6.0 as u32,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        }) {
            return;
        }
        for r in rows::<MIB_TCP6ROW_OWNER_PID>(buf) {
            let listening = r.dwState == 2;
            out.push(Connection {
                protocol: "tcp",
                ipv6: true,
                local_address: Ipv6Addr::from(r.ucLocalAddr).to_string(),
                local_port: port(r.dwLocalPort),
                remote_address: (!listening).then(|| Ipv6Addr::from(r.ucRemoteAddr).to_string()),
                remote_port: (!listening).then(|| port(r.dwRemotePort)),
                state: Some(tcp_state(r.dwState)),
                pid: r.dwOwningPid,
            });
        }
    }

    fn udp4(out: &mut Vec<Connection>, buf: &mut AlignedBuf) {
        if !table(buf, |p, size| unsafe {
            GetExtendedUdpTable(p, size, false, AF_INET.0 as u32, UDP_TABLE_OWNER_PID, 0)
        }) {
            return;
        }
        for r in rows::<MIB_UDPROW_OWNER_PID>(buf) {
            out.push(Connection {
                protocol: "udp",
                ipv6: false,
                local_address: Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()).to_string(),
                local_port: port(r.dwLocalPort),
                remote_address: None,
                remote_port: None,
                state: None,
                pid: r.dwOwningPid,
            });
        }
    }

    fn udp6(out: &mut Vec<Connection>, buf: &mut AlignedBuf) {
        if !table(buf, |p, size| unsafe {
            GetExtendedUdpTable(p, size, false, AF_INET6.0 as u32, UDP_TABLE_OWNER_PID, 0)
        }) {
            return;
        }
        for r in rows::<MIB_UDP6ROW_OWNER_PID>(buf) {
            out.push(Connection {
                protocol: "udp",
                ipv6: true,
                local_address: Ipv6Addr::from(r.ucLocalAddr).to_string(),
                local_port: port(r.dwLocalPort),
                remote_address: None,
                remote_port: None,
                state: None,
                pid: r.dwOwningPid,
            });
        }
    }

    /// Resets an IPv4 TCP connection (needs administrator rights; Windows offers
    /// no equivalent for IPv6).
    pub fn close_tcp(
        local: &str,
        local_port: u16,
        remote: &str,
        remote_port: u16,
    ) -> Result<(), ActionError> {
        let parse = |s: &str| s.parse::<Ipv4Addr>().map_err(|_| ActionError::Ipv4Only);
        let row = MIB_TCPROW_LH {
            Anonymous: MIB_TCPROW_LH_0 {
                State: MIB_TCP_STATE_DELETE_TCB,
            },
            dwLocalAddr: u32::from_ne_bytes(parse(local)?.octets()),
            dwLocalPort: local_port.to_be() as u32,
            dwRemoteAddr: u32::from_ne_bytes(parse(remote)?.octets()),
            dwRemotePort: remote_port.to_be() as u32,
        };
        match unsafe { SetTcpEntry(&row) } {
            0 => Ok(()),
            // 317 is what SetTcpEntry returns without elevation.
            5 | 317 => Err(ActionError::AccessDenied),
            code => Err(
                windows::core::Error::from(windows::core::WIN32_ERROR(code).to_hresult()).into(),
            ),
        }
    }
}

#[cfg(windows)]
pub use native::*;
