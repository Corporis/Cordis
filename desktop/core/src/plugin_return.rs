//! Where a tap on a plugin's notification or Live Activity goes:
//! `tether://plugin/<id>`, the address the Swift app and its widget used
//! (`PluginReturn`), so one already on a lock screen still lands.

const SCHEME: &str = "tether";
const HOST: &str = "plugin";

/// The address of `plugin`, its id percent-encoded as one path segment.
pub fn url(plugin: &str) -> Option<String> {
    if plugin.is_empty() {
        return None;
    }
    let mut address = url::Url::parse(&format!("{SCHEME}://{HOST}/")).ok()?;
    address.path_segments_mut().ok()?.push(plugin);
    Some(address.to_string())
}

/// The plugin an address names, when it is one of these.
pub fn plugin(address: &str) -> Option<String> {
    let address = url::Url::parse(address).ok()?;
    if address.scheme() != SCHEME || address.host_str() != Some(HOST) {
        return None;
    }
    let mut segments = address.path_segments()?.filter(|segment| !segment.is_empty());
    let id = segments.next()?;
    if segments.next().is_some() {
        return None;
    }
    let id = percent_decode(id)?;
    (!id.is_empty()).then_some(id)
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_goes_there_and_back() {
        assert_eq!(url("nerve.jobs").as_deref(), Some("tether://plugin/nerve.jobs"));
        assert_eq!(plugin("tether://plugin/nerve.jobs").as_deref(), Some("nerve.jobs"));
        for id in ["a/b", "space here", "名前"] {
            assert_eq!(plugin(&url(id).unwrap()).as_deref(), Some(id), "{id}");
        }
        assert_eq!(url(""), None);
    }

    #[test]
    fn only_a_plugin_address_names_one() {
        assert_eq!(plugin("https://plugin/x"), None);
        assert_eq!(plugin("tether://host/x"), None);
        assert_eq!(plugin("tether://plugin/"), None);
        assert_eq!(plugin("tether://plugin/a/b"), None);
        assert_eq!(plugin("not a url"), None);
    }
}
