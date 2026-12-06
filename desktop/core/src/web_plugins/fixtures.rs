//! What the package and plugin tests share: a scratch directory and a package to install.

use std::path::{Path, PathBuf};

pub(crate) fn scratch() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "cordis-web-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub(crate) fn write_package(root: &Path, manifest_body: &str, html: &str) {
    std::fs::create_dir_all(root.join("web")).unwrap();
    std::fs::write(root.join("manifest.json"), manifest_body).unwrap();
    std::fs::write(root.join("web/index.html"), html).unwrap();
}

pub(crate) fn sample_manifest(extra: &str) -> String {
    format!(
        r#"{{"id":"dev.example.jobs","name":"Jobs","publisher":"Example","version":"0.1.0","api":1,"runtime":"web","entrypoint":"web/index.html","ageRating":"4+","link":"https://example.com/jobs","permissions":["storage.plugin"],"contributions":[{{"kind":"panel","id":"panel/jobs"}},{{"kind":"command","id":"command/refresh"}}], "summary":"Jobs on this host"{extra}}}"#
    )
}
