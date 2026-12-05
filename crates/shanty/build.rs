use std::{
    env, fs,
    path::{Path, PathBuf},
};

use shipfitter::{
    build::{configure_file, embed_commit_info, target_profile_dir},
    docs::{Page, convert},
    windows::VersionInfo,
};

/// The one line of a file in `update/` that isn't a comment, or nothing.
fn update_setting(root: &Path, name: &str) -> shipfitter::Result<String> {
    let path = root.join("update").join(name);
    println!("cargo:rerun-if-changed={}", path.display());
    let text = fs::read_to_string(&path)?;
    let mut lines = text
        .lines()
        .map(str::trim)
        // `untrusted comment:` is the first line of a minisign public key file.
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with("untrusted comment:"));
    let value = lines.next().unwrap_or_default().to_owned();
    if lines.next().is_some() {
        return Err(format!("{} holds more than one value", path.display()).into());
    }
    Ok(value)
}

fn is_repository(value: &str) -> bool {
    let part = |text: &str| {
        !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    value.split_once('/').is_some_and(|(owner, name)| part(owner) && part(name))
}

fn main() -> shipfitter::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    // Sets SHANTY_SHORT_HASH and SHANTY_IS_DEV, which the About box shows.
    let commit = embed_commit_info("SHANTY");

    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?).join("../..");
    let guide = root.join("docs/guide.md");
    println!("cargo:rerun-if-changed={}", guide.display());
    // The guide has its own list of contents, so none is generated.
    let page = Page { title: "Shanty user guide", toc_depth: 0, ..Page::default() };
    // One copy is built into the program for Help, and one sits beside it for the packages.
    convert(&guide, &PathBuf::from(env::var("OUT_DIR")?).join("guide.html"), &page)?;
    let credits = root.join("docs/credits.md");
    println!("cargo:rerun-if-changed={}", credits.display());
    let credits_page = Page { title: "Shanty credits", ..Page::default() };
    convert(&credits, &PathBuf::from(env::var("OUT_DIR")?).join("credits.html"), &credits_page)?;
    let repository = update_setting(&root, "repository")?;
    if !repository.is_empty() && !is_repository(&repository) {
        return Err("update/repository must be owner/name".into());
    }
    println!("cargo:rustc-env=SHANTY_UPDATE_REPOSITORY={repository}");
    println!("cargo:rustc-env=SHANTY_UPDATE_KEY={}", update_setting(&root, "minisign.pub")?);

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
