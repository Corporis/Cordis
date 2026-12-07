fn main() {
    println!("cargo:rerun-if-changed=windows.rc");
    println!("cargo:rerun-if-changed=assets/cordis.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile_for("windows.rc", ["cordis-desktop"], embed_resource::NONE)
            .manifest_required()
            .expect("embed the Cordis Windows icon");
    }
}
