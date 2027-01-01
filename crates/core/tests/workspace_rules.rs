//! Rules from docs/spec.md, section 2, that the compiler alone does not enforce.

use std::{collections::BTreeSet, fs, path::PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn manifests() -> Vec<(String, String)> {
    let mut found: Vec<_> = fs::read_dir(root().join("crates"))
        .expect("crates directory")
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.join("Cargo.toml").is_file())
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let text = fs::read_to_string(path.join("Cargo.toml"))
                .expect("manifest")
                .replace("\r\n", "\n");
            (name, text)
        })
        .collect();
    found.sort();
    found
}

/// Names of the workspace crates in one dependency table.
fn internal_dependencies(manifest: &str, table: &str) -> BTreeSet<String> {
    manifest
        .lines()
        .skip_while(|line| line.trim() != table)
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter_map(|line| line.strip_prefix("copycraft-"))
        .map(|line| {
            line.split(['.', ' ', '='])
                .next()
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}

#[test]
fn unsafe_is_possible_only_in_scsi_win() {
    let workspace = fs::read_to_string(root().join("Cargo.toml")).unwrap();
    assert!(workspace.contains("unsafe_code = \"forbid\""));
    for (name, manifest) in manifests() {
        let inherits = manifest.contains("[lints]\nworkspace = true");
        assert_eq!(inherits, name != "scsi-win", "lints of crate {name}");
        if name == "scsi-win" {
            assert!(manifest.contains("undocumented_unsafe_blocks = \"deny\""));
        }
    }
}

/// The window can call what is listed here and nothing else. Files, programs and the network are
/// for Rust alone.
#[test]
fn the_window_has_only_the_permissions_it_needs() {
    let app = root().join("apps/desktop/src-tauri");
    let files = fs::read_dir(app.join("capabilities")).unwrap();
    assert_eq!(files.count(), 1);
    let text = fs::read_to_string(app.join("capabilities/main.json")).unwrap();
    let list = text.split("\"permissions\"").nth(1).unwrap();
    let permissions: Vec<_> = list
        .split('"')
        .skip(1)
        .step_by(2)
        .filter(|name| !name.starts_with("allow-"))
        .collect();
    assert_eq!(permissions, ["dialog:allow-open"]);
    let manifest = fs::read_to_string(app.join("Cargo.toml")).unwrap();
    let manifest = manifest.replace("\r\n", "\n");
    assert!(manifest.contains("[lints]\nworkspace = true"));
}

#[test]
fn rip_depends_only_on_core_and_drive() {
    let manifests = manifests();
    let (_, rip) = manifests.iter().find(|(name, _)| name == "rip").unwrap();
    let expected: BTreeSet<_> = ["core", "drive"].map(String::from).into();
    assert_eq!(internal_dependencies(rip, "[dependencies]"), expected);
}

#[test]
fn core_depends_on_no_other_crate_of_the_workspace() {
    let manifests = manifests();
    let (_, core) = manifests.iter().find(|(name, _)| name == "core").unwrap();
    assert!(internal_dependencies(core, "[dependencies]").is_empty());
}
