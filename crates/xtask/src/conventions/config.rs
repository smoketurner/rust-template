//! The rules for the manifests and tool configuration (`crates/README.md`):
//!
//! - Every external `[workspace.dependencies]` entry is pinned to an exact version (or a git
//!   `rev`), sets `default-features = false`, is in `.clippy.toml`'s
//!   `absolute-paths-allowed-crates`, and is mirrored in `crates/deps-lock` while that exists.
//! - The toolchain is an exact release, the same as the workspace's `rust-version` and the `rust`
//!   image of each Dockerfile at the root.
//! - Every crate inherits its package fields, lints and dependencies from the workspace.
//! - Every cargo-deny exception has a reason.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use toml::{Table, Value};

use super::source::{crate_dirs, entries, relative};
use super::{Error, Problem};

const MANIFEST: &str = "Cargo.toml";
const TOOLCHAIN: &str = "rust-toolchain.toml";
const CLIPPY: &str = ".clippy.toml";
const DENY: &str = "deny.toml";
const ANCHOR: &str = "crates/deps-lock/Cargo.toml";

const INHERITED_FIELDS: [&str; 6] = [
    "version",
    "edition",
    "rust-version",
    "license",
    "repository",
    "publish",
];
const DEPENDENCY_TABLES: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];
/// The lists of cargo-deny exceptions, by table and key.
const DENY_EXCEPTIONS: [(&str, &str); 3] = [
    ("advisories", "ignore"),
    ("bans", "skip"),
    ("bans", "skip-tree"),
];

/// Every configuration problem of the workspace at `root`.
pub(super) fn check(root: &Path) -> Result<Vec<Problem>, Error> {
    let mut problems = Problems::default();
    let manifest = read(root, MANIFEST)?;
    problems.menu(&manifest, &read(root, CLIPPY)?);
    if root.join(ANCHOR).is_file() {
        problems.anchor(&manifest, &read(root, ANCHOR)?);
    }
    let toolchain = read(root, TOOLCHAIN)?;
    problems.toolchain(&manifest, &toolchain);
    for path in entries(root)? {
        let file = relative(root, &path);
        if file.starts_with("Dockerfile") && !file.ends_with(".dockerignore") {
            problems.dockerfile(&file, &read_text(root, &file)?, &toolchain);
        }
    }
    for dir in crate_dirs(root)? {
        let file = relative(root, &dir.join(MANIFEST));
        problems.member(&file, &read(root, &file)?);
    }
    problems.deny(&read(root, DENY)?);
    Ok(problems.found)
}

fn read_text(root: &Path, file: &str) -> Result<String, Error> {
    fs::read_to_string(root.join(file)).map_err(|source| Error::Read {
        path: file.to_owned(),
        source,
    })
}

fn read(root: &Path, file: &str) -> Result<Table, Error> {
    read_text(root, file)?
        .parse()
        .map_err(|source| Error::ParseToml {
            path: file.to_owned(),
            source,
        })
}

#[derive(Default)]
struct Problems {
    found: Vec<Problem>,
}

impl Problems {
    fn push(&mut self, file: &str, what: String) {
        self.found.push(Problem::Config {
            file: file.to_owned(),
            what,
        });
    }

    /// The pins of `[workspace.dependencies]`, and Clippy's list of external crates.
    fn menu(&mut self, manifest: &Table, clippy: &Table) {
        let allowed: BTreeSet<&str> = clippy
            .get("absolute-paths-allowed-crates")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        for (name, spec) in external_dependencies(manifest) {
            if spec.get("git").is_some() {
                if spec.get("rev").is_none() {
                    self.push(
                        MANIFEST,
                        format!("workspace dependency `{name}` is not pinned to a `rev`"),
                    );
                }
            } else {
                let version = spec.get("version").unwrap_or(spec).as_str();
                let exact = version
                    .and_then(|version| version.strip_prefix('='))
                    .is_some_and(|version| !version.contains([',', '*']));
                if !exact {
                    self.push(
                        MANIFEST,
                        format!(
                            "workspace dependency `{name}` is not pinned to an exact version, \
                             \"=x.y.z\""
                        ),
                    );
                }
            }
            if spec.get("default-features").and_then(Value::as_bool) != Some(false) {
                self.push(
                    MANIFEST,
                    format!("workspace dependency `{name}` does not set default-features = false"),
                );
            }
            let ident = name.replace('-', "_");
            if !allowed.contains(ident.as_str()) {
                self.push(
                    CLIPPY,
                    format!("absolute-paths-allowed-crates is missing \"{ident}\""),
                );
            }
        }
    }

    /// `crates/deps-lock` names every workspace dependency.
    fn anchor(&mut self, manifest: &Table, anchor: &Table) {
        let anchored: BTreeSet<&str> = member_dependencies(anchor)
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        for (name, _) in external_dependencies(manifest) {
            if !anchored.contains(name) {
                self.push(ANCHOR, format!("workspace dependency `{name}` is missing"));
            }
        }
    }

    fn toolchain(&mut self, manifest: &Table, toolchain: &Table) {
        let channel = channel(toolchain);
        let is_exact = channel.is_some_and(|channel| {
            matches!(*channel.split('.').collect::<Vec<_>>(), [major, minor, patch]
                if [major, minor, patch].iter().all(|part| part.parse::<u32>().is_ok()))
        });
        if !is_exact {
            self.push(
                TOOLCHAIN,
                "channel is not an exact x.y.z release".to_owned(),
            );
        }
        let version = nested(manifest, &["workspace", "package", "rust-version"]);
        if channel != version.and_then(Value::as_str) {
            self.push(
                TOOLCHAIN,
                "channel differs from Cargo.toml's rust-version".to_owned(),
            );
        }
    }

    /// The tag of every `rust` image that `text` builds from starts with the toolchain's release.
    fn dockerfile(&mut self, file: &str, text: &str, toolchain: &Table) {
        let images = text.lines().filter_map(|line| {
            let mut words = line.split_whitespace();
            let is_from = words.next()?.eq_ignore_ascii_case("FROM");
            let image = words.find(|word| !word.starts_with("--"))?;
            is_from.then_some(image)
        });
        for image in images {
            let name = image.rsplit('/').next().unwrap_or(image);
            let Some(tag) = name.strip_prefix("rust:") else {
                continue;
            };
            if tag.split(['-', '@']).next() != channel(toolchain) {
                self.push(
                    file,
                    format!("image `{image}` is not of {TOOLCHAIN}'s release"),
                );
            }
        }
    }

    fn member(&mut self, file: &str, manifest: &Table) {
        for field in INHERITED_FIELDS {
            if !nested(manifest, &["package", field]).is_some_and(inherits) {
                self.push(
                    file,
                    format!("package.{field} does not inherit from the workspace"),
                );
            }
        }
        if !manifest.get("lints").is_some_and(inherits) {
            self.push(
                file,
                "[lints] does not inherit from the workspace".to_owned(),
            );
        }
        for (name, spec) in member_dependencies(manifest) {
            // A sibling crate may be named by its path alone.
            let is_sibling = spec.get("path").is_some() && spec.get("version").is_none();
            if !inherits(spec) && !is_sibling {
                self.push(
                    file,
                    format!("dependency `{name}` does not inherit from the workspace"),
                );
            }
        }
    }

    fn deny(&mut self, deny: &Table) {
        for (table, key) in DENY_EXCEPTIONS {
            let entries = nested(deny, &[table, key]).and_then(Value::as_array);
            for entry in entries.into_iter().flatten() {
                let reason = entry.get("reason").and_then(Value::as_str);
                if reason.is_none_or(|reason| reason.trim().is_empty()) {
                    self.push(DENY, format!("an entry of {table}.{key} has no reason"));
                }
            }
        }
    }
}

/// The release `rust-toolchain.toml` names.
fn channel(toolchain: &Table) -> Option<&str> {
    nested(toolchain, &["toolchain", "channel"]).and_then(Value::as_str)
}

/// The value at `path`, a key in each table on the way.
fn nested<'a>(table: &'a Table, path: &[&str]) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    rest.iter()
        .try_fold(table.get(*first)?, |value, key| value.get(key))
}

/// Whether a manifest value is `{ workspace = true }`.
fn inherits(value: &Value) -> bool {
    value.get("workspace").and_then(Value::as_bool) == Some(true)
}

/// The `[workspace.dependencies]` of the root manifest that are not crates of this workspace.
fn external_dependencies(manifest: &Table) -> Vec<(&str, &Value)> {
    nested(manifest, &["workspace", "dependencies"])
        .and_then(Value::as_table)
        .into_iter()
        .flatten()
        .filter(|(_, spec)| spec.get("path").is_none())
        .map(|(name, spec)| (name.as_str(), spec))
        .collect()
}

/// Every dependency of a member's manifest, those for one target included.
fn member_dependencies(manifest: &Table) -> Vec<(&str, &Value)> {
    let targets = manifest
        .get("target")
        .and_then(Value::as_table)
        .into_iter()
        .flatten()
        .filter_map(|(_, target)| target.as_table());
    std::iter::once(manifest)
        .chain(targets)
        .flat_map(|table| DEPENDENCY_TABLES.iter().filter_map(|key| table.get(*key)))
        .filter_map(Value::as_table)
        .flatten()
        .map(|(name, spec)| (name.as_str(), spec))
        .collect()
}
