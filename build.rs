//! Compiles `ui/main.slint`. `@koon` is the shared Material You 3 library
//! shipped inside the `koon-m3` crate.
//!
//! Where that library is: `KOON_M3_UI` if set (a `…/crates/koon-m3/ui` folder
//! of any checkout); otherwise wherever Cargo resolved the `koon-m3`
//! dependency (a git checkout, or a `[patch]` path), asked with
//! `cargo metadata`; if that fails, the git checkout that `Cargo.lock` pins
//! under `CARGO_HOME`. Every failure is reported in the panic message.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A koon-m3 `ui` folder has `koon.slint` in it.
fn is_ui_dir(dir: &Path) -> bool {
    dir.join("koon.slint").is_file()
}

/// Asks `cargo metadata` where Cargo resolved the `koon-m3` dependency.
///
/// `--filter-platform` is required: `cargo build` only downloads the crates the
/// host needs, and without the filter `cargo metadata --offline` also wants
/// the other platforms' crates (windows, macOS, …), so on a fresh machine it
/// fails with "attempting to make an HTTP request, but --offline was
/// specified". Any failure is returned, never swallowed.
fn from_cargo_metadata(manifest: &Path) -> Result<PathBuf, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(&cargo);
    command.args(["metadata", "--format-version=1", "--offline"]);
    // Both the build script's own platform (HOST) and the one being built for.
    for var in ["HOST", "TARGET"] {
        if let Ok(triple) = std::env::var(var) {
            command.args(["--filter-platform", &triple]);
        }
    }
    let output = command
        .arg("--manifest-path")
        .arg(manifest)
        .output()
        .map_err(|e| format!("cannot run `{} metadata`: {e}", Path::new(&cargo).display()))?;
    if !output.status.success() {
        return Err(format!(
            "`cargo metadata` failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("cannot parse the output of `cargo metadata`: {e}"))?;
    let package = metadata["packages"]
        .as_array()
        .and_then(|packages| packages.iter().find(|p| p["name"] == "koon-m3"))
        .ok_or("`cargo metadata` does not list a koon-m3 package")?;
    let manifest_path = package["manifest_path"].as_str().ok_or("koon-m3 has no manifest_path in `cargo metadata`")?;
    let dir = Path::new(manifest_path).parent().ok_or("koon-m3's manifest_path has no parent")?.join("ui");
    if is_ui_dir(&dir) {
        Ok(dir)
    } else {
        Err(format!("`cargo metadata` reported {}, which has no koon.slint", dir.display()))
    }
}

/// Looks for koon-m3 in Cargo's git checkouts: `<CARGO_HOME>/git/checkouts/<repo>-<hash>/<rev>/…`,
/// where `<rev>` is the (abbreviated) commit that `Cargo.lock` pins.
fn from_git_checkouts(manifest_dir: &Path) -> Result<PathBuf, String> {
    let lock =
        std::fs::read_to_string(manifest_dir.join("Cargo.lock")).map_err(|e| format!("cannot read Cargo.lock: {e}"))?;
    let rev = lock
        .split("[[package]]")
        .find(|block| block.lines().any(|l| l.trim() == "name = \"koon-m3\""))
        .and_then(|block| block.lines().find_map(|l| l.trim().strip_prefix("source = \"git+")))
        .and_then(|source| source.split_once('#'))
        .map(|(_, rev)| rev.trim_end_matches('"').to_owned())
        .ok_or("Cargo.lock has no git source for koon-m3")?;
    let home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cargo")))
        .ok_or("neither CARGO_HOME nor HOME is set")?;
    let checkouts = home.join("git").join("checkouts");
    let repos = std::fs::read_dir(&checkouts).map_err(|e| format!("cannot read {}: {e}", checkouts.display()))?;
    for repo in repos.flatten() {
        let Ok(revs) = std::fs::read_dir(repo.path()) else { continue };
        for entry in revs.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.len() >= 7 && rev.starts_with(name.as_ref()) {
                let dir = entry.path().join("crates").join("koon-m3").join("ui");
                if is_ui_dir(&dir) {
                    return Ok(dir);
                }
            }
        }
    }
    Err(format!("no checkout of koon-m3 rev {rev} with a koon.slint under {}", checkouts.display()))
}

fn koon_m3_ui() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("KOON_M3_UI") {
        let dir = PathBuf::from(dir);
        return if is_ui_dir(&dir) {
            Ok(dir)
        } else {
            Err(format!("KOON_M3_UI={} has no koon.slint: it must be a koon-m3 `ui` folder", dir.display()))
        };
    }
    let manifest_dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").ok_or("CARGO_MANIFEST_DIR is not set")?);
    let metadata_error = match from_cargo_metadata(&manifest_dir.join("Cargo.toml")) {
        Ok(dir) => return Ok(dir),
        Err(e) => e,
    };
    match from_git_checkouts(&manifest_dir) {
        Ok(dir) => Ok(dir),
        Err(checkout_error) => Err(format!(
            "cannot find the `ui` folder of the koon-m3 dependency.\n  \
             - {metadata_error}\n  \
             - git checkouts: {checkout_error}\n  \
             Set KOON_M3_UI to a koon-m3 `ui` folder (…/crates/koon-m3/ui) to name it yourself."
        )),
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=KOON_M3_UI");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=Cargo.lock");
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
