use tauri_build::{AppManifest, Attributes};

fn main() {
    // Commands named here need a permission. See capabilities/main.json.
    let commands = AppManifest::new().commands(&[
        "start_source",
        "drives",
        "disc",
        "unfinished",
        "names",
        "album",
        "keep_album",
        "settings",
        "keep_settings",
        "cover",
        "take_cover",
        "keep_cover",
        "plan",
        "rip",
        "spot",
        "cancel",
        "finish",
    ]);
    tauri_build::try_build(Attributes::new().app_manifest(commands)).expect("build of the app");
}
