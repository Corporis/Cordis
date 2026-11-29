//! GitHub's answers to Install Latest Release, coverage-guided.
//!
//! Two things the far side writes reach the host (spec §18): the latest
//! release's JSON, whose tag becomes a path segment of the next request,
//! and the redirect the archive request reports, which is fetched next.
//! A tag that comes back can only be a plain name; an address that is
//! followed is HTTPS and carries nothing curl would read differently.

#![no_main]

use libfuzzer_sys::fuzz_target;
use tether_desktop_core::web_plugins::fuzzing;

fuzz_target!(|data: &[u8]| {
    if let Ok(tag) = fuzzing::release_tag(data) {
        assert!((1..=128).contains(&tag.len()), "{tag:?}");
        assert!(!tag.contains("..") && tag != ".", "{tag:?}");
        assert!(tag.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b)), "{tag:?}");
    }
    if let Some(next) = fuzzing::redirect(data) {
        assert!(next.to_ascii_lowercase().starts_with("https://"), "{next:?}");
        assert!(!next.contains(|c: char| c.is_whitespace() || c.is_control()), "{next:?}");
    }
});
