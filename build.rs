use embed_manifest::manifest::DpiAwareness;
use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_manifest(new_manifest("GDockR").dpi_awareness(DpiAwareness::PerMonitorV2))
            .expect("unable to embed manifest file");
        // Icon as resource #1 (see `win::tray::app_icon`): Explorer, taskbar, tray, frame.
        embed_resource::compile("assets/gdockr.rc", embed_resource::NONE)
            .manifest_required()
            .expect("unable to embed icon resource");
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/gdockr.rc");
    println!("cargo:rerun-if-changed=assets/gdockr.ico");
}
