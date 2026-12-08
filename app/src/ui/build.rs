//! Embeds the app icon (ID 101; built by app/resources/make_icon.py) and
//! the version information: the same product name and version as
//! bluecaster-core.exe. Code signing checks these fields.

include!("../../resources/version_rc.rs");

/// The development features stay out of a build that is given out: one with
/// the updater's key (build-release.ps1 sets it) does not compile with them
fn refuse_dev_features_in_a_release() {
    println!("cargo:rerun-if-env-changed=BLUECASTER_UPDATER_PUBKEY");
    let dev = ["UI_SHOT", "DEV_TOOLS"].iter().any(|f| std::env::var_os(format!("CARGO_FEATURE_{f}")).is_some());
    let keyed = std::env::var("BLUECASTER_UPDATER_PUBKEY").is_ok_and(|key| !key.trim().is_empty());
    assert!(
        !(dev && keyed),
        "the ui-shot and dev-tools features are for development: not with BLUECASTER_UPDATER_PUBKEY"
    );
}

fn main() {
    refuse_dev_features_in_a_release();
    embed_resource::compile("resources/ui.rc", embed_resource::NONE).manifest_optional().unwrap();
    let rc = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("version.rc");
    std::fs::write(&rc, version_rc("bluecaster.exe", "BlueCaster")).unwrap();
    embed_resource::compile(&rc, embed_resource::NONE).manifest_optional().unwrap();
    println!("cargo:rerun-if-changed=resources/ui.rc");
    println!("cargo:rerun-if-changed=../../resources/app.ico");
    println!("cargo:rerun-if-changed=../../resources/version_rc.rs");
}
