//! The adapter list straight from Windows (`GetAdaptersAddresses`), used when the engine is not
//! there to ask. The engine's own list is preferred because it also classifies and counts bytes.

use super::from_wide;
use crate::wincore::snapshot::OsAdapter;
use std::net::Ipv4Addr;
use windows::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
use windows::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses,
    IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR, SOCKADDR_IN};

fn ipv4(address: *const SOCKADDR) -> Option<Ipv4Addr> {
    if address.is_null() {
        return None;
    }
    // SAFETY: the pointer comes from the adapter list; the family is checked before the cast.
    unsafe {
        if (*address).sa_family != AF_INET {
            return None;
        }
        let v4 = &*(address as *const SOCKADDR_IN);
        Some(Ipv4Addr::from(u32::from_be(v4.sin_addr.S_un.S_addr)))
    }
}

pub fn list() -> Vec<OsAdapter> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    let mut size = 16 * 1024u32;
    let mut buffer: Vec<u64>;
    loop {
        buffer = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: the buffer holds at least `size` bytes and is 8-byte aligned.
        let result = unsafe {
            GetAdaptersAddresses(
                AF_INET.0 as u32,
                flags,
                None,
                Some(buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>()),
                &mut size,
            )
        };
        if result == ERROR_BUFFER_OVERFLOW.0 {
            continue;
        }
        if result != 0 {
            return Vec::new();
        }
        break;
    }
    let mut adapters = Vec::new();
    // SAFETY: Windows filled `buffer` with a linked list that stays valid while `buffer` lives.
    unsafe {
        let mut current = buffer.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !current.is_null() {
            let item = &*current;
            let mut addresses = Vec::new();
            let mut unicast = item.FirstUnicastAddress;
            while !unicast.is_null() {
                let entry = &*unicast;
                if let Some(ip) = ipv4(entry.Address.lpSockaddr) {
                    addresses.push(format!("{ip}/{}", entry.OnLinkPrefixLength));
                }
                unicast = entry.Next;
            }
            let mut gateway = None;
            let mut gateways = item.FirstGatewayAddress;
            while !gateways.is_null() && gateway.is_none() {
                gateway = ipv4((*gateways).Address.lpSockaddr).map(|ip| ip.to_string());
                gateways = (*gateways).Next;
            }
            let mut dns = Vec::new();
            let mut servers = item.FirstDnsServerAddress;
            while !servers.is_null() {
                if let Some(ip) = ipv4((*servers).Address.lpSockaddr) {
                    dns.push(ip.to_string());
                }
                servers = (*servers).Next;
            }
            adapters.push(OsAdapter {
                name: from_wide(item.FriendlyName.as_wide()),
                description: from_wide(item.Description.as_wide()),
                if_type: item.IfType,
                up: item.OperStatus == IfOperStatusUp,
                ipv4: addresses,
                gateway,
                dns,
            });
            current = item.Next;
        }
    }
    adapters
}
