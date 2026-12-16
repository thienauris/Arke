//! The addresses a phone on the same network can use to reach this computer.
//!
//! Ported from file-transfer-to-android (MIT, ctbot000), internal/netaddr/netaddr.go.
//! On Windows the adapters come from `GetAdaptersAddresses`, so the friendly name ("Wi-Fi",
//! "vEthernet (WSL)") and the description ("VMware Virtual Ethernet Adapter") both count when
//! telling a real LAN adapter from a virtual or VPN one.

use std::collections::HashSet;
use std::net::{Ipv4Addr, UdpSocket};

/// One IPv4 address of this computer and the adapter it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// The address itself.
    pub ip: Ipv4Addr,
    /// The adapter's friendly name ("Wi-Fi", "Ethernet").
    pub interface: String,
    /// A VM, container, tunnel or VPN adapter: a phone on the Wi-Fi can't reach it.
    pub is_virtual: bool,
}

/// An address as the system lists it, before ranking.
#[derive(Clone, Debug)]
pub(crate) struct IfaceAddr {
    pub name: String,
    /// Windows' adapter description; empty elsewhere.
    pub description: String,
    pub ip: Ipv4Addr,
    pub point_to_point: bool,
}

/// This computer's LAN IPv4 addresses, the one a phone on the same Wi-Fi most likely reaches
/// first. Loopback, link-local, VM, container and VPN adapters are left out, unless nothing else
/// is there (then the ranked list of everything, so the page still shows an address).
pub fn lan_addrs() -> Vec<Ipv4Addr> {
    let all = candidates();
    let real: Vec<Ipv4Addr> = all.iter().filter(|c| !c.is_virtual).map(|c| c.ip).collect();
    if real.is_empty() {
        all.into_iter().map(|c| c.ip).collect()
    } else {
        real
    }
}

/// Every usable IPv4 address, best first, virtual adapters last and flagged.
pub fn candidates() -> Vec<Candidate> {
    rank(&system_addrs(), default_route_ip())
}

/// The cgnat shared space (100.64.0.0/10) that Tailscale and some carriers use.
fn is_cgnat(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 100 && (o[1] & 0xC0) == 64
}

/// Orders addresses by how likely a phone on the local network can reach them: the address of
/// the default route first, then private LAN addresses, VPN, container and VM adapters last.
/// Ties keep the system's adapter order.
pub(crate) fn rank(addrs: &[IfaceAddr], preferred: Option<Ipv4Addr>) -> Vec<Candidate> {
    let mut seen = HashSet::new();
    let mut list: Vec<(Candidate, i32)> = Vec::new();
    for a in addrs {
        let ip = a.ip;
        if ip.is_loopback()
            || ip.is_link_local()
            || ip.is_multicast()
            || ip.is_unspecified()
            || ip.is_broadcast()
        {
            continue;
        }
        if !seen.insert(ip) {
            continue;
        }
        let mut score = 0;
        if Some(ip) == preferred {
            score += 100;
        }
        if ip.is_private() {
            score += 50;
        } else if is_cgnat(ip) {
            score += 10;
        }
        let is_virtual = a.point_to_point || is_virtual(&a.name) || is_virtual(&a.description);
        if is_virtual {
            score -= 60;
        }
        list.push((
            Candidate {
                ip,
                interface: a.name.clone(),
                is_virtual,
            },
            score,
        ));
    }
    // A stable sort, so ties keep the system's order.
    list.sort_by(|a, b| b.1.cmp(&a.1));
    list.into_iter().map(|(c, _)| c).collect()
}

/// Interface name prefixes of tunnels, bridges and container or VM networks (macOS and Linux
/// names, kept from the original; harmless on Windows).
const VIRTUAL_PREFIXES: &[&str] = &[
    "anpi",
    "awdl",
    "br-",
    "bridge",
    "docker",
    "gif",
    "llw",
    "stf",
    "tailscale",
    "tap",
    "tun",
    "utun",
    "vboxnet",
    "veth",
    "virbr",
    "vmnet",
    "wg",
    "zt",
];

/// Words in Windows' adapter names and descriptions.
const VIRTUAL_WORDS: &[&str] = &[
    "virtual",
    "vethernet",
    "vmware",
    "virtualbox",
    "hyper-v",
    "wsl",
    "vpn",
    "loopback",
    "tailscale",
    "zerotier",
    "wireguard",
    "wintun",
    "tap-windows",
    "openvpn",
    "hamachi",
    "nordlynx",
    "tunnel",
    "docker",
    "anyconnect",
    "fortinet",
    "pangp",
];

pub(crate) fn is_virtual(name: &str) -> bool {
    let lower = name.to_lowercase();
    VIRTUAL_PREFIXES.iter().any(|p| lower.starts_with(p))
        || VIRTUAL_WORDS.iter().any(|w| lower.contains(w))
}

/// The local address of the default route. Connecting a UDP socket sends nothing: it only asks
/// the system which address it would send from. The destination is TEST-NET-1, never contacted.
fn default_route_ip() -> Option<Ipv4Addr> {
    let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    sock.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match sock.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

#[cfg(windows)]
fn system_addrs() -> Vec<IfaceAddr> {
    use windows::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
        GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    const ERROR_SUCCESS: u32 = 0;
    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    const IF_TYPE_PPP: u32 = 23;
    const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
    const IF_TYPE_TUNNEL: u32 = 131;
    const IF_OPER_STATUS_UP: i32 = 1;

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut len: u32 = 16 * 1024;
    // u64 words keep the buffer aligned for IP_ADAPTER_ADDRESSES_LH.
    let mut buf: Vec<u64>;
    let mut tries = 0;
    loop {
        buf = vec![0u64; (len as usize).div_ceil(8)];
        let first = buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: `buf` holds `len` bytes, aligned, and outlives the call.
        let rc =
            unsafe { GetAdaptersAddresses(AF_INET.0 as u32, flags, None, Some(first), &mut len) };
        match rc {
            ERROR_SUCCESS => break,
            ERROR_BUFFER_OVERFLOW if tries < 3 => tries += 1,
            _ => return Vec::new(),
        }
    }

    let mut out = Vec::new();
    let mut cur = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    // SAFETY: the list and every string and address it points to live inside `buf`, which the
    // system filled above; the loop only reads it.
    unsafe {
        while let Some(a) = cur.as_ref() {
            cur = a.Next;
            if a.OperStatus.0 != IF_OPER_STATUS_UP || a.IfType == IF_TYPE_SOFTWARE_LOOPBACK {
                continue;
            }
            let name = if a.FriendlyName.is_null() {
                String::new()
            } else {
                a.FriendlyName.to_string().unwrap_or_default()
            };
            let description = if a.Description.is_null() {
                String::new()
            } else {
                a.Description.to_string().unwrap_or_default()
            };
            let point_to_point = a.IfType == IF_TYPE_PPP || a.IfType == IF_TYPE_TUNNEL;
            let mut u = a.FirstUnicastAddress;
            while let Some(ua) = u.as_ref() {
                u = ua.Next;
                let sa = ua.Address.lpSockaddr;
                if sa.is_null() || (*sa).sa_family != AF_INET {
                    continue;
                }
                let sin = &*sa.cast::<SOCKADDR_IN>();
                // S_addr is in network byte order: its bytes in memory are the octets.
                let ip = Ipv4Addr::from(sin.sin_addr.S_un.S_addr.to_ne_bytes());
                out.push(IfaceAddr {
                    name: name.clone(),
                    description: description.clone(),
                    ip,
                    point_to_point,
                });
            }
        }
    }
    out
}

#[cfg(not(windows))]
fn system_addrs() -> Vec<IfaceAddr> {
    // Arke is Windows-only; elsewhere only the default route's address is known.
    default_route_ip()
        .map(|ip| {
            vec![IfaceAddr {
                name: String::new(),
                description: String::new(),
                ip,
                point_to_point: false,
            }]
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(name: &str, desc: &str, ip: [u8; 4]) -> IfaceAddr {
        IfaceAddr {
            name: name.into(),
            description: desc.into(),
            ip: Ipv4Addr::from(ip),
            point_to_point: false,
        }
    }

    fn ips(c: &[Candidate]) -> Vec<Ipv4Addr> {
        c.iter().map(|c| c.ip).collect()
    }

    #[test]
    fn default_route_first_then_private_then_virtual() {
        let addrs = vec![
            a(
                "vEthernet (WSL)",
                "Hyper-V Virtual Ethernet Adapter",
                [172, 28, 16, 1],
            ),
            a("Ethernet", "Realtek PCIe GbE", [10, 0, 0, 5]),
            a("Tailscale", "Tailscale Tunnel", [100, 101, 102, 103]),
            a("Wi-Fi", "Intel(R) Wi-Fi 6 AX201", [192, 168, 1, 23]),
            a("Public", "Some NIC", [203, 0, 113, 7]),
        ];
        let got = rank(&addrs, Some(Ipv4Addr::new(192, 168, 1, 23)));
        assert_eq!(
            ips(&got),
            vec![
                Ipv4Addr::new(192, 168, 1, 23),
                Ipv4Addr::new(10, 0, 0, 5),
                Ipv4Addr::new(203, 0, 113, 7),
                Ipv4Addr::new(172, 28, 16, 1),
                Ipv4Addr::new(100, 101, 102, 103),
            ]
        );
        assert!(!got[0].is_virtual && got[0].interface == "Wi-Fi");
        assert!(got[3].is_virtual && got[4].is_virtual);
    }

    #[test]
    fn skips_loopback_link_local_and_duplicates() {
        let addrs = vec![
            a("Loopback Pseudo-Interface 1", "", [127, 0, 0, 1]),
            a("Ethernet 2", "", [169, 254, 10, 20]),
            a("Wi-Fi", "", [192, 168, 0, 9]),
            a("Wi-Fi again", "", [192, 168, 0, 9]),
            a("Odd", "", [0, 0, 0, 0]),
        ];
        let got = rank(&addrs, None);
        assert_eq!(ips(&got), vec![Ipv4Addr::new(192, 168, 0, 9)]);
        assert_eq!(got[0].interface, "Wi-Fi");
    }

    #[test]
    fn virtual_by_description_alone() {
        // A VMware adapter keeps a plain friendly name; its description gives it away.
        let addrs = vec![
            a(
                "Ethernet 3",
                "VMware Virtual Ethernet Adapter for VMnet8",
                [192, 168, 80, 1],
            ),
            a(
                "Ethernet",
                "Intel(R) Ethernet Connection",
                [192, 168, 1, 50],
            ),
            a(
                "Ethernet 4",
                "VirtualBox Host-Only Ethernet Adapter",
                [192, 168, 56, 1],
            ),
        ];
        let got = rank(&addrs, None);
        assert_eq!(got[0].ip, Ipv4Addr::new(192, 168, 1, 50));
        assert!(got[1].is_virtual && got[2].is_virtual);
    }

    #[test]
    fn point_to_point_counts_as_virtual() {
        let mut vpn = a("Office", "Corp", [10, 8, 0, 2]);
        vpn.point_to_point = true;
        let got = rank(&[vpn, a("Wi-Fi", "", [192, 168, 1, 2])], None);
        assert_eq!(got[0].ip, Ipv4Addr::new(192, 168, 1, 2));
        assert!(got[1].is_virtual);
    }

    #[test]
    fn ties_keep_system_order() {
        let got = rank(
            &[
                a("A", "", [192, 168, 1, 2]),
                a("B", "", [10, 1, 1, 1]),
                a("C", "", [172, 16, 0, 1]),
            ],
            None,
        );
        assert_eq!(
            got.iter().map(|c| c.interface.as_str()).collect::<Vec<_>>(),
            ["A", "B", "C"]
        );
    }

    #[test]
    fn cgnat_range() {
        assert!(is_cgnat(Ipv4Addr::new(100, 64, 0, 1)));
        assert!(is_cgnat(Ipv4Addr::new(100, 127, 255, 254)));
        assert!(!is_cgnat(Ipv4Addr::new(100, 128, 0, 1)));
        assert!(!is_cgnat(Ipv4Addr::new(100, 63, 0, 1)));
    }

    #[test]
    fn virtual_names() {
        for n in [
            "vEthernet (Default Switch)",
            "VMware Network Adapter VMnet1",
            "Tailscale",
            "docker0",
            "WSL",
            "utun3",
        ] {
            assert!(is_virtual(n), "{n}");
        }
        for n in [
            "Wi-Fi",
            "Ethernet",
            "Intel(R) Wi-Fi 6E AX211 160MHz",
            "Realtek USB GbE Family Controller",
        ] {
            assert!(!is_virtual(n), "{n}");
        }
    }

    #[test]
    fn system_lookup_runs() {
        // On the CI runner there is at least one adapter; the point is that the Windows call and
        // its parsing don't crash, and nothing unusable comes back.
        for c in candidates() {
            assert!(
                !c.ip.is_loopback() && !c.ip.is_link_local() && !c.ip.is_unspecified(),
                "{c:?}"
            );
        }
        let _ = lan_addrs();
    }
}
