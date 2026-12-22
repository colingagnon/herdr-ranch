//! The plugin manifest and the crate must agree.

use std::path::Path;

fn read(name: &str) -> toml::Table {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(name)).unwrap();
    toml::from_str(&text).unwrap()
}

#[test]
fn manifest_version_matches_cargo() {
    let manifest = read("herdr-plugin.toml");
    assert_eq!(
        manifest["version"].as_str(),
        Some(env!("CARGO_PKG_VERSION")),
        "bump both versions together"
    );
}

#[test]
fn manifest_id_matches_the_code() {
    let manifest = read("herdr-plugin.toml");
    assert_eq!(manifest["id"].as_str(), Some(herdr_ranch::paths::PLUGIN_ID));
}

#[test]
fn hooks_call_the_release_binary() {
    let manifest = read("herdr-plugin.toml");
    let commands: Vec<&toml::Value> = ["startup", "events"]
        .iter()
        .flat_map(|k| manifest[*k].as_array().unwrap())
        .map(|entry| &entry["command"])
        .collect();
    assert_eq!(commands.len(), 2);
    for c in commands {
        assert_eq!(c[0].as_str(), Some("target/release/ranch"), "{c}");
    }
    assert_eq!(
        manifest["build"][0]["command"].as_array().unwrap().len(),
        4,
        "cargo build --release --locked"
    );
}
