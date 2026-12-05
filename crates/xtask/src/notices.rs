//! Gathers the licence texts of everything built into the program, for the packages to carry.

use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::Path,
    process::Command,
};

use serde_json::Value;
use shipfitter::Result;

/// The licences of wxWidgets and the libraries inside it, as paths in its source. Copies are kept in
/// `licences/wxwidgets`, because a cached build may no longer have the source.
const WX_FILES: &[&str] = &[
    "docs/licence.txt",
    "docs/lgpl.txt",
    "3rdparty/libwebp/COPYING",
    "3rdparty/lunasvg/LICENSE",
    "3rdparty/lunasvg/plutovg/LICENSE",
    "3rdparty/nanosvg/LICENSE.txt",
    "3rdparty/pcre/LICENCE.md",
    "src/expat/expat/COPYING",
    "src/jpeg/README",
    "src/png/LICENSE",
    "src/tiff/LICENSE.md",
    "src/zlib/LICENSE",
];

/// For the few crates that name the MIT licence but don't include its text.
const MIT: &str = "Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the \"Software\"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.";

fn text_of(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn output_of(command: &mut Command) -> Result<String> {
    let output = command.output()?;
    if !output.status.success() {
        return Err(format!("{command:?} failed: {}", String::from_utf8_lossy(&output.stderr)).into());
    }
    Ok(String::from_utf8(output.stdout)?)
}

/// The system being built for, which decides which dependencies go in.
fn host() -> Result<String> {
    let rustc = env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let version = output_of(Command::new(rustc).arg("-vV"))?;
    let host = version.lines().find_map(|line| line.strip_prefix("host: "));
    Ok(host.ok_or("rustc didn't name its system")?.to_owned())
}

/// The packages built into the `shanty` program: everything it depends on, directly or not.
fn linked_packages(metadata: &Value) -> Result<Vec<&Value>> {
    let packages: BTreeMap<&str, &Value> =
        metadata["packages"].as_array().into_iter().flatten().map(|p| (text_of(&p["id"]), p)).collect();
    let nodes: BTreeMap<&str, &Value> =
        metadata["resolve"]["nodes"].as_array().into_iter().flatten().map(|n| (text_of(&n["id"]), n)).collect();
    let root = packages.values().find(|p| p["name"] == "shanty").ok_or("couldn't find the shanty package")?;

    let mut seen = BTreeSet::new();
    let mut pending = vec![text_of(&root["id"])];
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        for dependency in nodes.get(id).and_then(|n| n["deps"].as_array()).into_iter().flatten() {
            // A kind of null is an ordinary dependency; build and test dependencies stay behind.
            let ordinary = dependency["dep_kinds"].as_array().into_iter().flatten().any(|k| k["kind"].is_null());
            if ordinary {
                pending.push(text_of(&dependency["pkg"]));
            }
        }
    }
    // Our own crates have no source, and are covered by LICENSE.txt.
    let mut linked: Vec<&Value> =
        seen.iter().filter_map(|id| packages.get(id).copied()).filter(|p| !p["source"].is_null()).collect();
    linked.sort_by_key(|p| (text_of(&p["name"]), text_of(&p["version"])));
    Ok(linked)
}

fn is_licence_file(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    ["LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE"].iter().any(|start| name.starts_with(start))
}

fn normalised(text: &str) -> String {
    text.replace("\r\n", "\n").trim().to_owned()
}

/// The licence texts a crate ships with.
fn licence_texts(package: &Value) -> Result<Vec<String>> {
    let folder = Path::new(text_of(&package["manifest_path"])).parent().ok_or("a manifest has no folder")?;
    let mut files = BTreeSet::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && is_licence_file(&entry.file_name().to_string_lossy()) {
            files.insert(entry.path());
        }
    }
    if let Some(named) = package["license_file"].as_str() {
        files.insert(folder.join(named));
    }
    files.iter().map(|file| Ok(normalised(&String::from_utf8_lossy(&fs::read(file)?)))).collect()
}

fn rule(title: &str) -> String {
    format!("\n\n{}\n{title}\n{}\n\n", "=".repeat(78), "=".repeat(78))
}

/// Writes the notices for the program to `output`. `wx` is where the build keeps the wxWidgets source.
pub fn write(root: &Path, wx: &Path, output: &Path) -> Result<()> {
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let metadata = output_of(
        Command::new(cargo)
            .args(["metadata", "--format-version", "1", "--locked", "--filter-platform", &host()?])
            .current_dir(root),
    )?;
    let metadata: Value = serde_json::from_str(&metadata)?;
    let packages = linked_packages(&metadata)?;

    let mut text = String::from(
        "Third-party licences for Shanty\n\n\
         Shanty itself is under the MIT licence (LICENSE.txt). The program also contains the\n\
         work listed here, each part under its own licence.\n\n\
         This software is based in part on the work of the Independent JPEG Group.\n\n\
         The Rust standard library is included, under the MIT licence or the Apache Licence 2.0:\n\
         https://github.com/rust-lang/rust\n\n\
         Crates under the Mozilla Public License 2.0 are used unmodified; their source is at\n\
         the address given beside each.\n\nCrates included:\n\n",
    );
    // Identical texts are printed once, under every crate that uses them.
    let mut texts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for package in packages {
        let (name, version) = (text_of(&package["name"]), text_of(&package["version"]));
        let licence = package["license"].as_str().unwrap_or("see its licence file");
        text.push_str(&format!("{name} {version}: {licence}\n    https://crates.io/crates/{name}/{version}\n"));
        let mut found = licence_texts(package)?;
        if found.is_empty() {
            if !licence.contains("MIT") {
                return Err(format!("{name} has no licence text and isn't under the MIT licence").into());
            }
            found.push(format!("MIT License\n\nCopyright (c) the {name} authors\n\n{MIT}"));
        }
        for licence_text in found {
            texts.entry(licence_text).or_default().push(format!("{name} {version}"));
        }
    }
    for (licence_text, users) in texts {
        text.push_str(&rule(&format!("Used by: {}", users.join(", "))));
        text.push_str(&licence_text);
    }

    for file in WX_FILES {
        let read = |path: &Path| -> Result<String> { Ok(normalised(&String::from_utf8_lossy(&fs::read(path)?))) };
        let kept = read(&root.join("licences/wxwidgets").join(file))?;
        // Catches a copy left behind by a newer wxWidgets.
        let used = wx.join(file);
        if used.is_file() && read(&used)? != kept {
            return Err(format!("licences/wxwidgets/{file} no longer matches {}", used.display()).into());
        }
        text.push_str(&rule(&format!("wxWidgets: {file}")));
        text.push_str(&kept);
    }
    text.push('\n');
    fs::write(output, text)?;
    Ok(())
}
