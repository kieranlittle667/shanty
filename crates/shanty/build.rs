use std::{env, path::PathBuf};

use shipfitter::{
    build::{configure_file, embed_commit_info, target_profile_dir},
    docs::{Page, convert},
    windows::VersionInfo,
};

fn main() -> shipfitter::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    // Sets SHANTY_SHORT_HASH and SHANTY_IS_DEV, which the About box shows.
    let commit = embed_commit_info("SHANTY");

    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?).join("../..");
    let guide = root.join("docs/guide.md");
    println!("cargo:rerun-if-changed={}", guide.display());
    let page = Page { title: "Shanty user guide", ..Page::default() };
    // One copy is built into the program for Help, and one sits beside it for the packages.
    convert(&guide, &PathBuf::from(env::var("OUT_DIR")?).join("guide.html"), &page)?;
    let credits = root.join("docs/credits.md");
    println!("cargo:rerun-if-changed={}", credits.display());
    let credits_page = Page { title: "Shanty credits", ..Page::default() };
    convert(&credits, &PathBuf::from(env::var("OUT_DIR")?).join("credits.html"), &credits_page)?;
    let windows = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    if let Some(target) = target_profile_dir() {
        convert(&guide, &target.join("guide.html"), &page)?;
        convert(&credits, &target.join("credits.html"), &credits_page)?;
        if windows {
            configure_file(&root.join("shanty.iss.in"), &target.join("shanty.iss"), &[])?;
        }
    }

    if windows {
        shipfitter::windows::embed_manifest("Shanty")?;
        let version = env::var("CARGO_PKG_VERSION")?;
        // Without a repository there is no commit to name.
        let product =
            (commit.is_dev && commit.short_hash != "unknown").then(|| format!("{version} ({})", commit.short_hash));
        VersionInfo {
            product_name: "Shanty",
            company: "The Shanty contributors",
            copyright: "Copyright © 2026 The Shanty contributors",
            original_filename: "shanty.exe",
            product_version: product.as_deref(),
            ..VersionInfo::default()
        }
        .embed()?;
    }
    Ok(())
}
