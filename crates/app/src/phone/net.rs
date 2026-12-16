//! LAN addresses the phone can reach, best first.
//! ported from file-transfer-to-android (MIT, ctbot000): internal/netaddr/netaddr.go

use std::net::Ipv4Addr;

/// IPv4 addresses of this computer, best first: no loopback, no link-local, no virtual or VPN
/// adapters (vEthernet, VMware, VirtualBox, Tailscale, WSL).
pub fn lan_addrs() -> Vec<Ipv4Addr> {
    // Stub: filled in by hd/phone-netqr.
    Vec::new()
}
