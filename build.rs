//! Compiles `ui/main.slint`. `@koon` is the shared Material You 3 library
//! shipped inside the `koon-m3` crate.
//!
//! Where that library is: `KOON_M3_UI` if set (a `…/crates/koon-m3/ui` folder
//! of any checkout); otherwise wherever Cargo resolved the `koon-m3`
//! dependency (a git checkout, or a `[patch]` path), asked with
//! `cargo metadata`. Nothing is assumed about where a checkout lies on disk.

use std::path::{Path, PathBuf};
use std::process::Command;

fn koon_m3_ui() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("KOON_M3_UI") {
        let dir = PathBuf::from(dir);
        return if dir.join("koon.slint").is_file() {
            Ok(dir)
        } else {
            Err(format!("KOON_M3_UI={} has no koon.slint: it must be a koon-m3 `ui` folder", dir.display()))
        };
    }
    let from_cargo = (|| {
        let cargo = std::env::var_os("CARGO")?;
        let manifest = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR")?).join("Cargo.toml");
        // Offline: the dependency is already fetched, or this build would not be running.
        let output = Command::new(cargo)
            .args(["metadata", "--format-version=1", "--offline", "--manifest-path"])
            .arg(manifest)
            .output()
            .ok()?;
        let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
        let package = metadata["packages"].as_array()?.iter().find(|p| p["name"] == "koon-m3")?;
        let manifest = PathBuf::from(package["manifest_path"].as_str()?);
        Some(manifest.parent()?.join("ui"))
    })();
    if let Some(dir) = from_cargo.filter(|d| d.join("koon.slint").is_file()) {
        return Ok(dir);
    }
    Err("cannot find the `ui` folder of the koon-m3 dependency: `cargo metadata` did not report it. \
         Set KOON_M3_UI to a koon-m3 `ui` folder (…/crates/koon-m3/ui) to name it yourself."
        .into())
}

fn main() {
    println!("cargo:rerun-if-env-changed=KOON_M3_UI");
    println!("cargo:rerun-if-changed=Cargo.toml");
    let koon = koon_m3_ui().unwrap_or_else(|e| panic!("{e}"));
    let config = slint_build::CompilerConfiguration::new()
        .with_library_paths([("koon".to_owned(), koon)].into())
        // The software renderer is the fallback of koon-m3's runtime, and the
        // Fluent style is the one koon-apps builds against.
        .with_style("fluent".into())
        // The UI tests find elements by their accessible labels.
        .with_debug_info(std::env::var("PROFILE").is_ok_and(|p| p == "debug"));
    slint_build::compile_with_config("ui/main.slint", config).expect("the Slint UI compiles");
}
