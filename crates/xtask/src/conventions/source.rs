//! Finding and parsing the workspace's shipped source.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use syn::{Attribute, Fields, Item};

use super::{Error, Rule, Violation};

/// Which code a file is part of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    /// A library, whose errors callers match on.
    Library,
    /// A binary, which may turn an error into text for a person to read.
    Binary,
}

/// One parsed source file.
pub(super) struct SourceFile {
    /// Its path under the workspace root, with `/` separators.
    pub(super) path: String,
    pub(super) target: Target,
    pub(super) items: Vec<Item>,
}

/// One crate's shipped source, and the names it defines.
#[derive(Default)]
pub(super) struct Crate {
    pub(super) files: Vec<SourceFile>,
    /// Its structs, enums and unions. An alias is not one: it may name a foreign type, which
    /// takes no method.
    pub(super) types: BTreeSet<String>,
    /// Which of [`Crate::types`] are one-field tuple structs.
    pub(super) newtypes: BTreeSet<String>,
    /// Its modules, which a path to one of its types may start from.
    pub(super) modules: BTreeSet<String>,
}

impl Crate {
    /// Reads the crate in `dir`. One that holds only `tests/` has no source to read.
    fn read(root: &Path, dir: &Path) -> Result<Self, Error> {
        let src = dir.join("src");
        if !src.is_dir() {
            return Ok(Self::default());
        }
        let has_library = src.join("lib.rs").is_file();
        let mut parsed = Vec::new();
        let mut test_modules = Vec::new();
        for file in rust_files(&src)? {
            let path = relative(root, &file);
            let text = fs::read_to_string(&file).map_err(|source| Error::Read {
                path: path.clone(),
                source,
            })?;
            let items = syn::parse_file(&text)
                .map_err(|source| Error::Parse {
                    path: path.clone(),
                    source,
                })?
                .items;
            test_modules.extend(test_module_paths(&file, &items));
            let binary = file == src.join("main.rs") || file.starts_with(src.join("bin"));
            let target = if has_library && !binary {
                Target::Library
            } else {
                Target::Binary
            };
            parsed.push((
                file,
                SourceFile {
                    path,
                    target,
                    items,
                },
            ));
        }
        let mut krate = Self::default();
        for (file, source) in parsed {
            if !test_modules.iter().any(|module| file.starts_with(module)) {
                krate.define(&source.items);
                krate.files.push(source);
            }
        }
        Ok(krate)
    }

    /// Records the types and modules `items` define, nested ones included.
    fn define(&mut self, items: &[Item]) {
        for item in items {
            match item {
                Item::Struct(s) if !is_test(&s.attrs) => {
                    self.types.insert(s.ident.to_string());
                    if matches!(&s.fields, Fields::Unnamed(fields) if fields.unnamed.len() == 1) {
                        self.newtypes.insert(s.ident.to_string());
                    }
                }
                Item::Enum(e) if !is_test(&e.attrs) => {
                    self.types.insert(e.ident.to_string());
                }
                Item::Union(u) if !is_test(&u.attrs) => {
                    self.types.insert(u.ident.to_string());
                }
                Item::Mod(m) if !is_test(&m.attrs) => {
                    self.modules.insert(m.ident.to_string());
                    if let Some((_, inner)) = &m.content {
                        self.define(inner);
                    }
                }
                _ => {}
            }
        }
    }
}

/// The directory of every crate under `root`'s `crates/`, sorted.
pub(super) fn crate_dirs(root: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut dirs = entries(&root.join("crates"))?;
    dirs.retain(|dir| dir.join("Cargo.toml").is_file());
    Ok(dirs)
}

/// Every crate under `root`'s `crates/`, in order of path.
pub(super) fn crates(root: &Path) -> Result<Vec<Crate>, Error> {
    crate_dirs(root)?
        .iter()
        .map(|dir| Crate::read(root, dir))
        .collect()
}

/// Adds every crate under `root` that builds more than one test binary to `found`. Cargo makes a
/// binary of each `tests/*.rs` and each `tests/*/main.rs`.
pub(super) fn check_tests(root: &Path, found: &mut BTreeSet<Violation>) -> Result<(), Error> {
    for dir in crate_dirs(root)? {
        let tests = dir.join("tests");
        if !tests.is_dir() {
            continue;
        }
        let binaries = entries(&tests)?
            .into_iter()
            .filter(|path| {
                path.join("main.rs").is_file()
                    || (path.is_file()
                        && path.extension().is_some_and(|extension| extension == "rs"))
            })
            .count();
        if binaries > 1 {
            found.insert(Violation {
                rule: Rule::TestBinaries,
                file: relative(root, &dir),
                item: "tests".to_owned(),
            });
        }
    }
    Ok(())
}

/// Whether the attributes mark test code: `#[test]`, or a `#[cfg(...)]` that names `test`, such
/// as `cfg(test)` or `cfg(any(test, feature = "x"))`. The workspace denies `cfg(not(test))`
/// (`clippy::cfg_not_test`), so it is not told apart.
pub(super) fn is_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("test")
            || (attr.path().is_ident("cfg")
                && attr.parse_args::<syn::Meta>().is_ok_and(|meta| match meta {
                    syn::Meta::Path(path) => path.is_ident("test"),
                    syn::Meta::List(list) => list
                        .tokens
                        .to_string()
                        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .any(|word| word == "test"),
                    syn::Meta::NameValue(_) => false,
                }))
    })
}

/// The paths in `dir`, sorted.
pub(super) fn entries(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let read = || -> std::io::Result<Vec<PathBuf>> {
        fs::read_dir(dir)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect()
    };
    let mut paths = read().map_err(|source| Error::Read {
        path: dir.display().to_string(),
        source,
    })?;
    paths.sort();
    Ok(paths)
}

/// The `.rs` files under `src` that are not test code by their name.
fn rust_files(src: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut files = Vec::new();
    let mut pending = vec![src.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for path in entries(&dir)? {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let is_rust = path.extension().is_some_and(|extension| extension == "rs");
            if path.is_dir() {
                if stem != "tests" {
                    pending.push(path);
                }
            } else if is_rust
                && !matches!(&*stem, "tests" | "fixtures")
                && !stem.ends_with("_tests")
            {
                files.push(path);
            }
        }
    }
    Ok(files)
}

/// `file` under `root`, with `/` separators.
pub(super) fn relative(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Where the modules `file` declares as `#[cfg(test)] mod name;` live: `name.rs`, and the
/// directory `name` with everything in it.
fn test_module_paths(file: &Path, items: &[Item]) -> Vec<PathBuf> {
    let dir = file.parent().unwrap_or(file);
    let stem = file.file_stem().unwrap_or_default();
    let is_root = ["lib", "main", "mod"].iter().any(|root| stem == *root);
    let own = if is_root {
        dir.to_path_buf()
    } else {
        dir.join(stem)
    };
    items
        .iter()
        .filter_map(|item| match item {
            Item::Mod(m) if m.content.is_none() && is_test(&m.attrs) => Some(m.ident.to_string()),
            _ => None,
        })
        .flat_map(|name| [own.join(format!("{name}.rs")), own.join(name)])
        .collect()
}
