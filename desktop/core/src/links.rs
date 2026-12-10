//! When the links under the terminals may have died without a word: the
//! machine slept, or its network changed. Either leaves a connection
//! looking open that carries nothing, and its terminals show no output
//! until a keepalive gives up on it. Told when that may have happened,
//! the app asks each link whether it still answers.
//!
//! A sleep is the wall clock running ahead of the monotonic one, which
//! stops while a Mac or Linux machine sleeps. A network change is this
//! machine's addresses changing. The question waits for an address that
//! leads somewhere: just awake, the network is still joining, and a link
//! asked then would not answer though it is alive.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::time::{Duration, Instant, SystemTime};

/// How far the wall clock may run ahead of the monotonic one before it is
/// a sleep rather than a clock being set.
const SLEPT: Duration = Duration::from_secs(10);

/// What was seen last, and whether the links are owed a question.
#[derive(Debug)]
pub struct Watch {
    monotonic: Instant,
    wall: SystemTime,
    addresses: BTreeSet<IpAddr>,
    owed: bool,
}

impl Watch {
    pub fn new(monotonic: Instant, wall: SystemTime, addresses: BTreeSet<IpAddr>) -> Self {
        Self { monotonic, wall, addresses, owed: false }
    }

    /// Looked at again: `true` when the links should be asked now — the
    /// machine slept or its addresses changed since they were last asked,
    /// and it has an address that leads somewhere.
    pub fn look(
        &mut self,
        monotonic: Instant,
        wall: SystemTime,
        addresses: BTreeSet<IpAddr>,
    ) -> bool {
        let awake = monotonic.saturating_duration_since(self.monotonic);
        let passed = wall.duration_since(self.wall).unwrap_or_default();
        if passed.saturating_sub(awake) > SLEPT || addresses != self.addresses {
            self.owed = true;
        }
        self.monotonic = monotonic;
        self.wall = wall;
        self.addresses = addresses;
        let ask = self.owed && self.addresses.iter().any(leads_somewhere);
        if ask {
            self.owed = false;
        }
        ask
    }
}

/// Neither loopback nor link-local: an address a network gave.
fn leads_somewhere(address: &IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => !v4.is_loopback() && !v4.is_link_local() && !v4.is_unspecified(),
        IpAddr::V6(v6) => {
            !v6.is_loopback() && !v6.is_unspecified() && (v6.segments()[0] & 0xffc0) != 0xfe80
        }
    }
}

/// This machine's interface addresses. Empty where they are not read
/// (Windows): there only a sleep is noticed.
pub fn addresses() -> BTreeSet<IpAddr> {
    #[cfg(unix)]
    {
        unix_addresses()
    }
    #[cfg(not(unix))]
    {
        BTreeSet::new()
    }
}

#[cfg(unix)]
fn unix_addresses() -> BTreeSet<IpAddr> {
    let mut found = BTreeSet::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `getifaddrs` fills `list` with a list it allocated, freed below.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return found;
    }
    let mut next = list;
    while !next.is_null() {
        // SAFETY: each entry of the list stays valid until `freeifaddrs`.
        let entry = unsafe { &*next };
        // SAFETY: `ifa_addr` is null or a `sockaddr` of the family it names.
        if let Some(address) = unsafe { entry.ifa_addr.as_ref() }.and_then(read) {
            found.insert(address);
        }
        next = entry.ifa_next;
    }
    // SAFETY: `list` came from `getifaddrs` and is freed once.
    unsafe { libc::freeifaddrs(list) };
    found
}

#[cfg(unix)]
fn read(address: &libc::sockaddr) -> Option<IpAddr> {
    let address: *const libc::sockaddr = address;
    // SAFETY: the family says which `sockaddr` this is, and so how long.
    match i32::from(unsafe { (*address).sa_family }) {
        libc::AF_INET => {
            let v4 = unsafe { &*address.cast::<libc::sockaddr_in>() };
            Some(IpAddr::from(u32::from_be(v4.sin_addr.s_addr).to_be_bytes()))
        }
        libc::AF_INET6 => {
            let v6 = unsafe { &*address.cast::<libc::sockaddr_in6>() };
            Some(IpAddr::from(v6.sin6_addr.s6_addr))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(addresses: &[&str]) -> BTreeSet<IpAddr> {
        addresses.iter().map(|address| address.parse().unwrap()).collect()
    }

    const WIFI: &[&str] = &["127.0.0.1", "::1", "fe80::1", "192.168.1.20"];

    #[test]
    fn nothing_changed_asks_nothing() {
        let (start, wall) = (Instant::now(), SystemTime::now());
        let mut watch = Watch::new(start, wall, set(WIFI));
        let later = Duration::from_secs(3);
        assert!(!watch.look(start + later, wall + later, set(WIFI)));
    }

    /// The wall clock ran on while the monotonic one stood still.
    #[test]
    fn a_sleep_asks_once_awake_on_a_network() {
        let (start, wall) = (Instant::now(), SystemTime::now());
        let mut watch = Watch::new(start, wall, set(WIFI));
        let tick = Duration::from_secs(3);
        let asleep = Duration::from_secs(600);
        // Awake, the network still joining: only loopback and link-local.
        assert!(!watch.look(start + tick, wall + asleep, set(&["127.0.0.1", "fe80::1"])));
        // Joined: asked now, and once.
        assert!(watch.look(start + tick * 2, wall + asleep + tick, set(WIFI)));
        assert!(!watch.look(start + tick * 3, wall + asleep + tick * 2, set(WIFI)));
    }

    #[test]
    fn a_new_network_asks() {
        let (start, wall) = (Instant::now(), SystemTime::now());
        let mut watch = Watch::new(start, wall, set(WIFI));
        let tick = Duration::from_secs(3);
        let moved = set(&["127.0.0.1", "10.0.0.7"]);
        assert!(watch.look(start + tick, wall + tick, moved));
    }

    /// A clock set back, or nudged, is not a sleep.
    #[test]
    fn a_clock_set_is_not_a_sleep() {
        let (start, wall) = (Instant::now(), SystemTime::now());
        let mut watch = Watch::new(start, wall, set(WIFI));
        let tick = Duration::from_secs(3);
        let set_back = wall - Duration::from_secs(3600);
        assert!(!watch.look(start + tick, set_back, set(WIFI)));
        // Nudged a few seconds ahead of the monotonic clock.
        assert!(!watch.look(start + tick * 2, set_back + tick + Duration::from_secs(5), set(WIFI)));
    }

    #[test]
    fn loopback_and_link_local_lead_nowhere() {
        for address in ["127.0.0.1", "::1", "fe80::1", "169.254.3.4", "0.0.0.0"] {
            assert!(!leads_somewhere(&address.parse().unwrap()), "{address}");
        }
        for address in ["192.168.1.20", "10.0.0.7", "2001:db8::5", "fd00::1"] {
            assert!(leads_somewhere(&address.parse().unwrap()), "{address}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn this_machine_has_its_loopback() {
        assert!(addresses().contains(&"127.0.0.1".parse::<IpAddr>().unwrap()));
    }
}
