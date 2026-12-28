//! The designs in a directory such as `tests/designs`: `NAME.lca`, as
//! XACT routed it, and `NAME.bit`.
#![allow(dead_code, reason = "no one test uses all of it")]

use std::fs;
use std::path::{Path, PathBuf};

use xc3000_tools::part::{Package, Part};

pub(crate) struct Routed {
    pub(crate) name: String,
    pub(crate) lca: String,
    pub(crate) bitstream: Vec<u8>,
    pub(crate) part: Part,
    pub(crate) package: Package,
}

pub(crate) fn directory() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/designs")
}

pub(crate) fn read(path: &Path) -> Routed {
    let lca = fs::read(path.with_extension("lca")).expect("the routed design");
    let lca = String::from_utf8_lossy(&lca).into_owned();
    let mut words = lca.lines().map(str::split_whitespace);
    let target = words.find_map(|mut words| (words.next()? == "Design").then(|| words.next())?);
    let (part, package) = match target {
        Some("3042PC84") => (Part::Xc3042, Package::Pc84),
        Some("3042PQ100") => (Part::Xc3042, Package::Pq100),
        Some("3042APC84") => (Part::Xc3042A, Package::Pc84),
        Some("3042APQ100") => (Part::Xc3042A, Package::Pq100),
        other => panic!("no such part: {other:?}"),
    };
    Routed {
        name: path.file_stem().expect("a name").display().to_string(),
        bitstream: fs::read(path.with_extension("bit")).expect("the bitstream"),
        lca,
        part,
        package,
    }
}

/// Every design in a directory, by name.
pub(crate) fn all(directory: &Path) -> Vec<Routed> {
    let mut paths: Vec<PathBuf> = fs::read_dir(directory)
        .expect("the designs")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "bit"))
        .collect();
    paths.sort();
    paths.iter().map(|path| read(path)).collect()
}
