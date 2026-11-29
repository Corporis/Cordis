//! A web plugin's release archive, coverage-guided.
//!
//! Install Latest Release reads a zip GitHub served (spec §18). Whatever
//! the bytes, the reader returns an error or entries that keep its
//! promises: plain relative names, each once, and no more than the limit
//! in all. Nothing is written; extraction only places what this returned.

#![no_main]

use std::collections::BTreeSet;

use libfuzzer_sys::fuzz_target;
use tether_desktop_core::web_plugins::fuzzing;

fuzz_target!(|data: &[u8]| {
    let Ok(entries) = fuzzing::zip(data) else { return };
    let mut seen = BTreeSet::new();
    let mut total = 0usize;
    for (parts, content) in &entries {
        assert!(!parts.is_empty());
        for part in parts {
            assert!(!part.is_empty() && part != "." && part != "..", "{parts:?}");
            assert!(!part.contains(['/', '\\', ':', '\0']), "{parts:?}");
        }
        assert!(seen.insert(parts.join("/")), "named twice: {parts:?}");
        total += content.as_ref().map_or(0, Vec::len);
    }
    assert!(total <= fuzzing::ZIP_LIMIT);
});
