//! `cargo xtask conventions`: the workspace's rules that neither the compiler nor Clippy checks.
//!
//! [`config`] checks the manifests and tool configuration, [`migrations`] the database
//! migrations, and [`source`] how a crate lays out its tests. [`scan`] checks the type-design
//! rules of `docs/type-design.md` that a parser can. For those, only the `src/` of each crate
//! under `crates/` is read, and test code in it is left out:
//! `tests.rs`, `*_tests.rs` and `fixtures.rs` files, `tests` directories, and items and modules
//! under `#[test]` or `#[cfg(test)]`.
//!
//! The rules read syntax, not types, so they match names: a type alias or a macro can hide a
//! violation. A justified violation is listed in [`exceptions::FILE`] with its reason.

mod config;
mod exceptions;
mod migrations;
mod scan;
mod source;

use std::collections::BTreeSet;
use std::fmt;
use std::io;
use std::path::Path;

use thiserror::Error;

/// Why the check could not run.
#[derive(Debug, Error)]
pub(crate) enum Error {
    #[error("cannot read {path}")]
    Read { path: String, source: io::Error },
    #[error("cannot parse {path}")]
    Parse { path: String, source: syn::Error },
    #[error("cannot parse {path}")]
    ParseToml {
        path: String,
        source: toml::de::Error,
    },
    #[error("{file}:{line}: want four tab-separated fields: rule, file, item and reason", file = exceptions::FILE)]
    ExceptionFields { line: usize },
    #[error("{file}:{line}: unknown rule `{rule}`", file = exceptions::FILE)]
    ExceptionRule { line: usize, rule: String },
}

/// A rule that an exception can be made to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rule {
    /// A function of a library that returns `Result<_, String>`.
    StringError,
    /// A free function that reads a type its own crate defines.
    FreeFnOnType,
    /// A visible field or parameter that is named as an ID and typed as a raw integer or `Uuid`.
    BareId,
    /// A numeric literal other than 0, 1 and 2 in a function body.
    MagicNumber,
    /// A crate whose `tests/` builds more than one binary.
    TestBinaries,
    /// A DSQL migration with DDL and another statement.
    MigrationStatements,
    /// A DSQL migration's `CREATE INDEX` without `ASYNC`.
    SyncIndex,
    /// A migration whose foreign key changes other rows: `CASCADE`, `SET NULL` or `SET DEFAULT`.
    Cascade,
}

impl Rule {
    const ALL: [Self; 8] = [
        Self::StringError,
        Self::FreeFnOnType,
        Self::BareId,
        Self::MagicNumber,
        Self::TestBinaries,
        Self::MigrationStatements,
        Self::SyncIndex,
        Self::Cascade,
    ];

    /// The name an exception lists the rule by.
    const fn name(self) -> &'static str {
        match self {
            Self::StringError => "string-error",
            Self::FreeFnOnType => "free-fn-on-type",
            Self::BareId => "bare-id",
            Self::MagicNumber => "magic-number",
            Self::TestBinaries => "test-binaries",
            Self::MigrationStatements => "migration-statements",
            Self::SyncIndex => "sync-index",
            Self::Cascade => "cascade",
        }
    }

    /// What is wrong and what to do, to follow the item's name.
    const fn advice(self) -> &'static str {
        match self {
            Self::StringError => "returns Result<_, String>; return an error enum",
            Self::FreeFnOnType => "is a free function on a type of its crate; make it a method",
            Self::BareId => "is an ID as a raw integer or Uuid; give it a newtype",
            Self::MagicNumber => "is a magic number; name it as a constant",
            Self::TestBinaries => {
                "builds several binaries, and each one links the crate; make them modules of one, \
                 tests/it/main.rs"
            }
            Self::MigrationStatements => {
                "shares its file with DDL, which DSQL runs alone; give it its own migration"
            }
            Self::SyncIndex => "creates an index without ASYNC, which DSQL requires",
            Self::Cascade => {
                "has a foreign key that changes other rows; use NO ACTION or RESTRICT, and change them \
                 in code"
            }
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|rule| rule.name() == name)
    }
}

/// One violation. It names the item, not the line, so editing a file does not move it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Violation {
    rule: Rule,
    /// The file, relative to the workspace root, with `/` separators.
    file: String,
    /// The item's qualified name in the file, such as `Store::insert(user_id)`.
    item: String,
}

/// Something that fails the check.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    /// A violation with no exception.
    Violation(Violation),
    /// An exception whose violation no longer exists.
    StaleException(Violation),
    /// A configuration file that breaks a rule: the file, and what is wrong.
    Config { file: String, what: String },
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Violation(Violation { rule, file, item }) => {
                write!(f, "{file}: {item} {} [{}]", rule.advice(), rule.name())
            }
            Self::StaleException(Violation { rule, file, item }) => write!(
                f,
                "{}: {} {file} {item} no longer matches the code; remove the line",
                exceptions::FILE,
                rule.name()
            ),
            Self::Config { file, what } => write!(f, "{file}: {what}"),
        }
    }
}

/// What the check found.
#[derive(Debug)]
pub(crate) struct Report {
    /// How many source files were read.
    files: usize,
    /// How many exceptions are listed.
    exceptions: usize,
    pub(crate) problems: Vec<Problem>,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for problem in &self.problems {
            writeln!(f, "{problem}")?;
        }
        write!(
            f,
            "conventions: {} files read, {} exceptions, {} problems",
            self.files,
            self.exceptions,
            self.problems.len()
        )
    }
}

/// Checks the configuration of the workspace at `root`, and every crate in it against the
/// [`Rule`]s and the listed exceptions.
pub(crate) fn check(root: &Path) -> Result<Report, Error> {
    let mut files = 0_usize;
    let mut found = BTreeSet::new();
    for krate in source::crates(root)? {
        files = files.saturating_add(krate.files.len());
        scan::Scan::run(&krate, &mut found);
    }
    source::check_tests(root, &mut found)?;
    migrations::check(root, &mut found)?;
    let exceptions = exceptions::read(root)?;
    let new = found.difference(&exceptions).cloned();
    let stale = exceptions.difference(&found).cloned();
    Ok(Report {
        files,
        exceptions: exceptions.len(),
        problems: config::check(root)?
            .into_iter()
            .chain(new.map(Problem::Violation))
            .chain(stale.map(Problem::StaleException))
            .collect(),
    })
}

#[cfg(test)]
mod tests;
