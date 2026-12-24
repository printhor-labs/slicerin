//! Checks that the modules of the kernel only depend on those below them.

#![cfg(not(target_arch = "wasm32"))] // It reads the source files.

use std::path::Path;
use std::{fs, io};

/// Each module with the modules it may use.
const LAYERS: &[(&str, &[&str])] = &[
    ("numeric", &[]),
    ("topology", &[]),
    ("primitives", &["numeric"]),
    ("spatial", &["primitives"]),
    (
        "geometry",
        &["primitives", "numeric", "topology", "spatial"],
    ),
    (
        "distance",
        &["geometry", "spatial", "primitives", "numeric", "topology"],
    ),
    (
        "boolean",
        &["geometry", "spatial", "primitives", "numeric", "topology"],
    ),
    (
        "morphology",
        &[
            "boolean",
            "distance",
            "geometry",
            "spatial",
            "primitives",
            "numeric",
            "topology",
        ],
    ),
    ("kinematics", &["geometry", "primitives", "numeric"]),
];

#[test]
fn modules_only_use_modules_below_them() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut errors = Vec::new();
    for entry in fs::read_dir(&source).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            let module = path.file_name().unwrap().to_str().unwrap();
            match LAYERS.iter().find(|(name, _)| *name == module) {
                Some((_, allowed)) => check(&path, module, allowed, &mut errors).unwrap(),
                None => errors.push(format!("add the module `{module}` to LAYERS")),
            }
        }
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// Names after `crate::` must be modules, because an item exported by the root of
/// the crate would hide where it comes from. Unit tests may use everything.
fn check(path: &Path, module: &str, allowed: &[&str], errors: &mut Vec<String>) -> io::Result<()> {
    if path.is_dir() {
        for entry in fs::read_dir(path)? {
            check(&entry?.path(), module, allowed, errors)?;
        }
        return Ok(());
    }
    let text = fs::read_to_string(path)?;
    let code = text
        .split("#[cfg(test)]\nmod tests")
        .next()
        .unwrap_or_default();
    for (index, line) in code.lines().enumerate() {
        if line.trim_start().starts_with("//") {
            continue;
        }
        for rest in line.split("crate::").skip(1) {
            let end = rest.find(|c: char| !c.is_alphanumeric() && c != '_');
            let used = &rest[..end.unwrap_or(rest.len())];
            if used != module && !allowed.contains(&used) {
                let place = format!("{}:{}", path.display(), index + 1);
                errors.push(format!("{place}: `{module}` must not use `crate::{used}`"));
            }
        }
    }
    Ok(())
}
