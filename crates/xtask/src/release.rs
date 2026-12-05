use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

use shipfitter::{
    Result, host_arch_suffix,
    package::{cargo_build_release, crate_version},
};

fn workspace_root() -> Result<PathBuf> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    // The folder the task was built in may not be where it is run from, so ask Cargo first.
    let manifest = env::var_os("CARGO_MANIFEST_DIR").map_or_else(|| manifest.to_path_buf(), PathBuf::from);
    Ok(manifest.ancestors().nth(2).ok_or("couldn't find the workspace")?.to_path_buf())
}

/// Keeps the builder's folder names, which usually include their user name, out of the program.
fn hide_build_paths(root: &Path) {
    let home = env::home_dir();
    let mut flags = vec![format!("--remap-path-prefix={}=shanty", root.display())];
    if let Some(home) = &home {
        flags.push(format!("--remap-path-prefix={}=home", home.display()));
    }
    // Setting the flags here replaces those in `.cargo/config.toml`, so they are repeated.
    if cfg!(all(windows, target_env = "msvc")) {
        flags.push("-Ccontrol-flow-guard=yes".into());
        flags.push("-Clink-arg=/DEPENDENTLOADFLAG:0x800".into());
    }
    let prefixes: Vec<String> = [Some(root.to_path_buf()), home]
        .into_iter()
        .flatten()
        .map(|path| {
            if cfg!(windows) {
                format!("/d1trimfile:{}\\", path.display())
            } else {
                format!("-ffile-prefix-map={}=shanty", path.display())
            }
        })
        .collect();
    let c_flags = prefixes.join(" ");
    // SAFETY: the task has only its main thread, so nothing reads the environment meanwhile.
    unsafe {
        env::set_var("CARGO_ENCODED_RUSTFLAGS", flags.join("\u{1f}"));
        env::set_var("CFLAGS", &c_flags);
        env::set_var("CXXFLAGS", &c_flags);
    }
}

pub fn release(options: &[String]) -> Result<()> {
    let installer = match options {
        [] => false,
        [only] if only == "--installer" => true,
        _ => return Err("the only option is --installer".into()),
    };
    let root = workspace_root()?;
    // A release uses exactly the dependency versions recorded in Cargo.lock.
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    if !Command::new(cargo).args(["fetch", "--locked"]).current_dir(&root).status()?.success() {
        return Err("Cargo.lock is out of date".into());
    }
    hide_build_paths(&root);
    cargo_build_release(&root, &["shanty"])?;

    let target = env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
    let built = target.join("release");
    let version = crate_version(&root, "shanty")?;
    let licence = built.join("LICENSE.txt");
    fs::copy(root.join("LICENSE"), &licence)?;
    let guide = built.join("guide.html");
    let credits = built.join("credits.html");
    let third_party = built.join("THIRD-PARTY-LICENSES.txt");
    crate::notices::write(&root, &built.join("wxWidgets"), &third_party)?;
    let documents = [guide.as_path(), credits.as_path(), licence.as_path(), third_party.as_path()];
    let name = format!("shanty-{version}-{}-{}", env::consts::OS, host_arch_suffix());
    package(&built, &name, &version, &documents)?;
    if installer {
        if !cfg!(windows) {
            return Err("an installer can only be made on Windows".into());
        }
        if !shipfitter::package::inno_setup(&built.join("shanty.iss"))? {
            return Err("the installer wasn't made".into());
        }
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn file_name(path: &Path) -> Result<String> {
    Ok(path.file_name().ok_or("a packaged file has no name")?.to_string_lossy().into_owned())
}

#[cfg(windows)]
fn package(built: &Path, name: &str, _version: &str, documents: &[&Path]) -> Result<()> {
    let output = built.join(format!("{name}.zip"));
    let mut zip = shipfitter::package::Zip::create(&output)?;
    zip.file(&built.join("shanty.exe"), "shanty.exe")?;
    for document in documents {
        zip.file(document, &file_name(document)?)?;
    }
    zip.finish()?;
    println!("Packaged {}", output.display());
    Ok(())
}

#[cfg(target_os = "macos")]
fn package(built: &Path, name: &str, version: &str, documents: &[&Path]) -> Result<()> {
    use shipfitter::{
        macos::{self, DeveloperId, MacApp},
        sign::CodeSigner,
    };

    /// A signature without a certificate, which is enough to run the app on this Mac.
    struct AdHoc;

    impl CodeSigner for AdHoc {
        fn sign(&self, path: &Path) -> Result<()> {
            let status =
                Command::new("codesign").args(["--force", "--options", "runtime", "--sign", "-"]).arg(path).status()?;
            status.success().then_some(()).ok_or_else(|| format!("couldn't sign {}", path.display()).into())
        }
    }

    let app = MacApp {
        name: "Shanty",
        identifier: "org.shanty.player",
        executable: "Shanty",
        version,
        icon: None,
        extra: "\t<key>LSMinimumSystemVersion</key>\n\t<string>11.0</string>\n\
                \t<key>LSApplicationCategoryType</key>\n\t<string>public.app-category.music</string>\n\
                \t<key>NSLocalNetworkUsageDescription</key>\n\t<string>Shanty connects to your music server.</string>\n",
    };
    let bundle = app.bundle(built, &built.join("shanty"), &[], documents)?;
    // `MACOS_SIGN_IDENTITY` names a certificate in the keychain, if there is one.
    match DeveloperId::from_env() {
        Some(signer) => macos::sign_bundle(&bundle, &[], &signer)?,
        None => macos::sign_bundle(&bundle, &[], &AdHoc)?,
    }
    let image = built.join(format!("{name}.dmg"));
    macos::dmg(&bundle, &image)?;
    println!("Packaged {} and {}", bundle.display(), image.display());
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn package(built: &Path, name: &str, _version: &str, documents: &[&Path]) -> Result<()> {
    let output = built.join(format!("{name}.tar.gz"));
    let mut tarball = shipfitter::package::TarGz::create(&output)?;
    tarball.file(&built.join("shanty"), "shanty/shanty")?;
    for document in documents {
        tarball.file(document, &format!("shanty/{}", file_name(document)?))?;
    }
    tarball.finish()?;
    println!("Packaged {}", output.display());
    Ok(())
}
