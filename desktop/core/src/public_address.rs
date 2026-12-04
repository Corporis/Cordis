//! This device's address as the internet sees it, for a server that
//! refuses by where a connection comes from — a key limited to `from=`, a
//! site's allow list, `PerSourcePenalties`. Asked only when a person asks,
//! of a public STUN server (RFC 8489): one binding request, no account,
//! nothing sent but the request itself.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

/// Asked in order until one answers.
const SERVERS: [&str; 2] = ["stun.cloudflare.com:3478", "stun.l.google.com:19302"];
/// How long one server is given.
const WAIT: Duration = Duration::from_secs(3);
const MAGIC: [u8; 4] = [0x21, 0x12, 0xA4, 0x42];
const BINDING_REQUEST: [u8; 2] = [0x00, 0x01];
const BINDING_SUCCESS: [u8; 2] = [0x01, 0x01];
const XOR_MAPPED_ADDRESS: u16 = 0x0020;

/// A binding request with this transaction id.
pub fn request(id: [u8; 12]) -> [u8; 20] {
    let mut packet = [0u8; 20];
    packet[..2].copy_from_slice(&BINDING_REQUEST);
    packet[4..8].copy_from_slice(&MAGIC);
    packet[8..].copy_from_slice(&id);
    packet
}

/// The address a success response for `id` says the request came from;
/// `None` for anything else.
pub fn mapped(response: &[u8], id: [u8; 12]) -> Option<IpAddr> {
    let header = response.get(..20)?;
    if header[..2] != BINDING_SUCCESS || header[4..8] != MAGIC || header[8..20] != id {
        return None;
    }
    let length = usize::from(u16::from_be_bytes([header[2], header[3]]));
    let mut attributes = response.get(20..20 + length)?;
    while attributes.len() >= 4 {
        let kind = u16::from_be_bytes([attributes[0], attributes[1]]);
        let size = usize::from(u16::from_be_bytes([attributes[2], attributes[3]]));
        let value = attributes.get(4..4 + size)?;
        if kind == XOR_MAPPED_ADDRESS {
            return unmasked(value, id);
        }
        // Attributes are padded to four bytes.
        attributes = attributes.get((4 + size).next_multiple_of(4)..).unwrap_or_default();
    }
    None
}

/// An XOR-MAPPED-ADDRESS value: the family, then the address masked with
/// the magic cookie (and, for IPv6, the transaction id).
fn unmasked(value: &[u8], id: [u8; 12]) -> Option<IpAddr> {
    let mask: Vec<u8> = MAGIC.iter().chain(&id).copied().collect();
    match *value.get(1)? {
        0x01 => {
            let bytes: [u8; 4] =
                std::array::from_fn(|i| value.get(4 + i).map_or(0, |b| b ^ mask[i]));
            (value.len() >= 8).then(|| IpAddr::V4(Ipv4Addr::from(bytes)))
        }
        0x02 => {
            let bytes: [u8; 16] =
                std::array::from_fn(|i| value.get(4 + i).map_or(0, |b| b ^ mask[i]));
            (value.len() >= 20).then(|| IpAddr::V6(Ipv6Addr::from(bytes)))
        }
        _ => None,
    }
}

/// This device's public address, or `None` when no server answered.
pub async fn look_up() -> Option<IpAddr> {
    for server in SERVERS {
        if let Ok(Some(address)) = tokio::time::timeout(WAIT, ask(server)).await {
            return Some(address);
        }
    }
    None
}

async fn ask(server: &str) -> Option<IpAddr> {
    let to: SocketAddr = tokio::net::lookup_host(server).await.ok()?.next()?;
    let here: SocketAddr = if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }.parse().ok()?;
    let socket = tokio::net::UdpSocket::bind(here).await.ok()?;
    let mut id = [0u8; 12];
    getrandom::fill(&mut id).ok()?;
    socket.send_to(&request(id), to).await.ok()?;
    let mut buffer = [0u8; 512];
    loop {
        let (read, from) = socket.recv_from(&mut buffer).await.ok()?;
        if from == to
            && let Some(address) = mapped(&buffer[..read], id)
        {
            return Some(address);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: [u8; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];

    fn response(attributes: &[u8]) -> Vec<u8> {
        let mut packet = vec![0x01, 0x01];
        packet.extend((attributes.len() as u16).to_be_bytes());
        packet.extend(MAGIC);
        packet.extend(ID);
        packet.extend(attributes);
        packet
    }

    #[test]
    fn a_request_is_a_binding_request_with_its_id() {
        let packet = request(ID);
        assert_eq!(packet[..8], [0, 1, 0, 0, 0x21, 0x12, 0xA4, 0x42]);
        assert_eq!(packet[8..], ID);
    }

    #[test]
    fn the_mapped_address_is_read_past_other_attributes() {
        // 203.0.113.4, port 54321, masked; after a 5-byte SOFTWARE padded to 8.
        let ip = [203u8, 0, 113, 4];
        let masked: Vec<u8> = ip.iter().zip(MAGIC).map(|(b, m)| b ^ m).collect();
        let port = (54321u16 ^ 0x2112).to_be_bytes();
        let mut attributes = vec![0x80, 0x22, 0, 5, b'h', b'e', b'l', b'l', b'o', 0, 0, 0];
        attributes.extend([0x00, 0x20, 0, 8, 0, 0x01, port[0], port[1]]);
        attributes.extend(masked);
        let address = mapped(&response(&attributes), ID);
        assert_eq!(address, Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 4))));
    }

    #[test]
    fn a_response_to_another_request_or_a_failure_says_nothing() {
        let attributes = [0x00, 0x20, 0, 8, 0, 0x01, 0, 0, 0xEA, 0x12, 0xD5, 0x46];
        assert!(mapped(&response(&attributes), ID).is_some());
        assert_eq!(mapped(&response(&attributes), [0; 12]), None);
        let mut failure = response(&attributes);
        failure[1] = 0x11;
        assert_eq!(mapped(&failure, ID), None);
        assert_eq!(mapped(&response(&attributes)[..24], ID), None);
    }
}
