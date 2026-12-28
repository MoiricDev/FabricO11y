//! Listening sockets from `/proc/net/tcp` and `tcp6`.

use fabric_core::flight_deck::BindObservation;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Acumen's edge endpoint, the default of Nomos' `acumenEdge.port`.
const INFERENCE_PORT: u16 = 8_080;
/// Loopback end of the Spindle tunnel to the workstation.
pub(super) const TUNNEL_PORT: u16 = 17_440;

/// Address and port of a listening socket in `/proc/net/tcp` or `tcp6`.
pub(super) fn listener(line: &str) -> Option<(IpAddr, u16)> {
    const LISTEN: &str = "0A";
    let mut cells = line.split_whitespace().skip(1);
    let (address, port) = cells.next()?.split_once(':')?;
    if cells.nth(1)? != LISTEN || !address.is_ascii() {
        return None;
    }
    let port = u16::from_str_radix(port, 16).ok()?;
    // Each 32-bit group is printed in host byte order.
    let mut bytes = Vec::new();
    for group in address.as_bytes().chunks(8) {
        let word = u32::from_str_radix(std::str::from_utf8(group).ok()?, 16).ok()?;
        bytes.extend_from_slice(&word.to_ne_bytes());
    }
    let ip = if let Ok(v4) = <[u8; 4]>::try_from(bytes.as_slice()) {
        IpAddr::V4(Ipv4Addr::from(v4))
    } else {
        let v6 = Ipv6Addr::from(<[u8; 16]>::try_from(bytes.as_slice()).ok()?);
        v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4)
    };
    Some((ip, port))
}

/// The widest scope on which the inference port is open.
pub(super) fn bind_scope(listeners: &[(IpAddr, u16)]) -> BindObservation {
    listeners
        .iter()
        .filter(|(_, port)| *port == INFERENCE_PORT)
        .map(|(ip, _)| {
            if ip.is_loopback() {
                BindObservation::Loopback
            } else if is_mesh(*ip) {
                BindObservation::AuthenticatedMesh
            } else {
                BindObservation::Exposed
            }
        })
        .max_by_key(|scope| *scope as u8)
        .unwrap_or(BindObservation::NotListening)
}

/// The ranges Nomos accepts as mesh addresses for the Acumen edge service.
fn is_mesh(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            (a == 100 && (64..128).contains(&b)) || (a, b, c) == (10, 77, 0)
        }
        IpAddr::V6(ip) => ip.is_unique_local(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listeners_are_classified_by_their_widest_scope() {
        let line = |address: &str, port: u16, state: &str| {
            format!("   0: {address}:{port:04X} 00000000:0000 {state} 00000000:00000000")
        };
        let loopback = line("0100007F", 8_080, "0A");
        let mesh = line("01004064", 8_080, "0A");
        let any = line("00000000", 8_080, "0A");
        let mapped = line("0000000000000000FFFF00000100007F", 17_440, "0A");
        let scope = |lines: &[&String]| {
            let found: Vec<_> = lines.iter().filter_map(|line| listener(line)).collect();
            bind_scope(&found)
        };
        assert_eq!(scope(&[]), BindObservation::NotListening);
        assert_eq!(scope(&[&loopback]), BindObservation::Loopback);
        assert_eq!(
            scope(&[&loopback, &mesh]),
            BindObservation::AuthenticatedMesh
        );
        assert_eq!(scope(&[&mesh, &any]), BindObservation::Exposed);
        assert!(listener(&line("0100007F", 8_080, "01")).is_none());
        let (ip, port) = listener(&mapped).unwrap();
        assert!(ip.is_loopback() && port == TUNNEL_PORT);
    }
}
