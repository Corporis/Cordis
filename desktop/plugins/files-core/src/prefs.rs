//! The browser's two preferences (`FilesPreferences`): how large a file
//! must be before fetching it asks, and where a download goes without
//! asking. Kept in the plugin's own storage; shown under its switch in
//! Settings ▸ Extensions.

use cordis_plugin::{Host, Notice, Row, SettingsEvent};

/// Decimal megabytes, the same counting the size in the question uses.
const ASK_ABOVE: &str = "askAboveMegabytes";
const DEFAULT_MEGABYTES: u64 = 50;
const MEGABYTE: u64 = 1_000_000;
/// A local folder's path. Empty, missing or no longer a folder means ask.
const DOWNLOADS: &str = "downloadFolder";
const CHOOSE: &str = "chooseDownloads";
const ASK_EACH_TIME: &str = "askEachTime";

/// Bytes above which a fetch asks first.
pub fn ask_above(host: &dyn Host) -> u64 {
    megabytes(host).saturating_mul(MEGABYTE)
}

fn megabytes(host: &dyn Host) -> u64 {
    host.get(ASK_ABOVE).and_then(|stored| stored.parse().ok()).unwrap_or(DEFAULT_MEGABYTES)
}

/// The folder a download uses without asking.
pub fn download_folder(host: &dyn Host) -> Option<String> {
    host.get(DOWNLOADS).filter(|path| !path.is_empty() && std::path::Path::new(path).is_dir())
}

/// `~/Desktop` reads better than the whole path.
fn shorten(host: &dyn Host, path: &str) -> String {
    let home = host.home_folder().unwrap_or_default();
    let home = home.trim_end_matches('/');
    match path.strip_prefix(home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => {
            format!("~{rest}")
        }
        _ => path.to_owned(),
    }
}

pub fn rows(host: &dyn Host) -> Vec<Row> {
    let folder = download_folder(host);
    let mut rows = vec![
        Row::Field {
            id: ASK_ABOVE.into(),
            label: "Confirm Downloads Over (MB)".into(),
            value: megabytes(host).to_string(),
            placeholder: DEFAULT_MEGABYTES.to_string(),
            secure: false,
        },
        Row::Command {
            label: "Save Downloads To".into(),
            value: folder
                .as_deref()
                .map_or_else(|| "Ask Each Time".to_owned(), |path| shorten(host, path)),
            id: CHOOSE.into(),
            title: "Choose…".into(),
            destructive: false,
        },
    ];
    if folder.is_some() {
        rows.push(Row::Button {
            id: ASK_EACH_TIME.into(),
            title: "Ask Each Time".into(),
            destructive: false,
        });
    }
    rows
}

pub fn setting(host: &dyn Host, event: &SettingsEvent) {
    let kept = match event {
        // The stored number stays until the field holds a number again.
        SettingsEvent::Changed(id, text) if id == ASK_ABOVE => match text.trim().parse::<u64>() {
            Ok(value) => host.set(ASK_ABOVE, &value.to_string()),
            Err(_) => Ok(()),
        },
        SettingsEvent::Button(id) if id == CHOOSE => {
            host.choose_folder(DOWNLOADS);
            Ok(())
        }
        SettingsEvent::Button(id) if id == ASK_EACH_TIME => host.set(DOWNLOADS, ""),
        _ => Ok(()),
    };
    if let Err(reason) = kept {
        host.notice(Notice { title: "Not Saved".into(), body: reason, activation: None });
    }
}

#[cfg(test)]
mod tests {
    use cordis_plugin::testing::FakeHost;

    use super::*;

    #[test]
    fn the_threshold_is_fifty_megabytes_until_a_number_is_typed() {
        let host = FakeHost::default();
        assert_eq!(ask_above(&host), 50_000_000);
        setting(&host, &SettingsEvent::Changed(ASK_ABOVE.into(), "".into()));
        setting(&host, &SettingsEvent::Changed(ASK_ABOVE.into(), "12a".into()));
        assert_eq!(ask_above(&host), 50_000_000);
        setting(&host, &SettingsEvent::Changed(ASK_ABOVE.into(), "200".into()));
        assert_eq!(ask_above(&host), 200_000_000);
        assert!(matches!(&rows(&host)[0], Row::Field { value, .. } if value == "200"));
    }

    #[test]
    fn downloads_ask_until_a_folder_is_chosen_and_again_when_told() {
        let host = FakeHost::default();
        assert_eq!(download_folder(&host), None);
        assert_eq!(rows(&host).len(), 2);
        let folder = std::env::temp_dir().display().to_string();
        *host.folder.lock().unwrap() = Some(folder.clone());
        setting(&host, &SettingsEvent::Button(CHOOSE.into()));
        assert_eq!(download_folder(&host), Some(folder));
        assert_eq!(rows(&host).len(), 3);
        setting(&host, &SettingsEvent::Button(ASK_EACH_TIME.into()));
        assert_eq!(download_folder(&host), None);
        // A folder that is gone is asked about again.
        host.set(DOWNLOADS, "/nowhere/at/all").unwrap();
        assert_eq!(download_folder(&host), None);
    }

    #[test]
    fn a_folder_in_the_home_folder_is_named_from_it() {
        let host = FakeHost::default();
        assert_eq!(shorten(&host, "/Users/ada/Downloads"), "/Users/ada/Downloads");
        *host.home.lock().unwrap() = Some("/Users/ada".into());
        assert_eq!(shorten(&host, "/Users/ada/Downloads"), "~/Downloads");
        assert_eq!(shorten(&host, "/Users/ada"), "~");
        assert_eq!(shorten(&host, "/Users/adam/Downloads"), "/Users/adam/Downloads");
    }

    #[test]
    fn a_setting_the_host_refuses_is_told_not_dropped() {
        let host = FakeHost::default();
        *host.refuse.lock().unwrap() = Some("The disk is full.".into());
        setting(&host, &SettingsEvent::Changed(ASK_ABOVE.into(), "200".into()));
        assert_eq!(ask_above(&host), 50_000_000);
        let notices = host.notices.lock().unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].body, "The disk is full.");
    }
}
