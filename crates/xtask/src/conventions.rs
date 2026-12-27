//! `cargo xtask conventions`: the workspace's rules that neither the compiler nor Clippy checks.
//!
//! [`config`] checks the manifests and tool configuration, [`migrations`] the database
//! migrations, and [`source`] how a crate lays out its tests. [`scan`] checks the type-design
//! rules of `docs/type-design.md`, and the API and command-line rules of `docs/api-design.md` and
//! `docs/cli.md`, that a parser can. For those, only the `src/` of each crate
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

/// The guides that [`Rule::source`] names pages of.
const DSQL_GUIDE: &str = "https://docs.aws.amazon.com/aurora-dsql/latest/userguide/";
const API_GUIDELINES: &str = "https://rust-lang.github.io/api-guidelines/";
const ELEGANT_APIS: &str = "https://deterministic.space/elegant-apis-in-rust.html";
const CLI_GUIDE: &str = "https://rust-cli-recommendations.sunshowers.io/";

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
    /// A function of a library whose error is a `String`, a `&str` or a `Box<dyn Error>`.
    StringError,
    /// A free function that reads a type its own crate defines.
    FreeFnOnType,
    /// A visible field or parameter that is named as an ID and typed as a raw integer or `Uuid`.
    BareId,
    /// A numeric literal other than 0, 1 and 2 in a function body.
    MagicNumber,
    /// A method `get_x(&self)`, which Rust names `x`.
    GetterPrefix,
    /// A function `is_x` or `has_x` that does not return a `bool`.
    PredicateType,
    /// An impl of `Deref` or `DerefMut`.
    DerefImpl,
    /// A struct or enum with a bound that a derive would add, such as `T: Clone`.
    StructBounds,
    /// A visible function that takes a generic reader or writer as `&mut R`.
    IoByReference,
    /// A documentation example that unwraps.
    DocUnwrap,
    /// An enum that derives clap's `Parser`.
    CliEnum,
    /// A command or argument whose given name is not in kebab case.
    CliCase,
    /// A `sea-query` row lock that DSQL does not have.
    RowLock,
    /// SQL in a string that asks for an isolation level other than `REPEATABLE READ`.
    IsolationLevel,
    /// A migration that PostgreSQL's parser does not read.
    SqlSyntax,
    /// A DSQL migration with DDL and another statement.
    MigrationStatements,
    /// A statement that DSQL does not have, such as `TRUNCATE`.
    UnsupportedStatement,
    /// A form of `ALTER TABLE` that DSQL does not have.
    AlterTable,
    /// An option of a table or index that DSQL does not have, such as `PARTITION BY`.
    TableOption,
    /// A `CREATE TABLE` without a primary key.
    PrimaryKey,
    /// A column whose type DSQL does not store.
    ColumnType,
    /// A key or index on a column whose type DSQL does not index.
    IndexType,
    /// A `numeric` column with no precision.
    NumericSize,
    /// A sequence without the type or cache that DSQL requires.
    Sequence,
    /// A DSQL migration's `CREATE INDEX` without `ASYNC`.
    SyncIndex,
    /// A migration whose foreign key changes other rows: `CASCADE`, `SET NULL` or `SET DEFAULT`.
    Cascade,
}

impl Rule {
    const ALL: [Self; 26] = [
        Self::StringError,
        Self::FreeFnOnType,
        Self::BareId,
        Self::MagicNumber,
        Self::GetterPrefix,
        Self::PredicateType,
        Self::DerefImpl,
        Self::StructBounds,
        Self::IoByReference,
        Self::DocUnwrap,
        Self::CliEnum,
        Self::CliCase,
        Self::RowLock,
        Self::IsolationLevel,
        Self::SqlSyntax,
        Self::MigrationStatements,
        Self::UnsupportedStatement,
        Self::AlterTable,
        Self::TableOption,
        Self::PrimaryKey,
        Self::ColumnType,
        Self::IndexType,
        Self::NumericSize,
        Self::Sequence,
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
            Self::GetterPrefix => "getter-prefix",
            Self::PredicateType => "predicate-type",
            Self::DerefImpl => "deref-impl",
            Self::StructBounds => "struct-bounds",
            Self::IoByReference => "io-by-reference",
            Self::DocUnwrap => "doc-unwrap",
            Self::CliEnum => "cli-enum",
            Self::CliCase => "cli-case",
            Self::RowLock => "row-lock",
            Self::IsolationLevel => "isolation-level",
            Self::SqlSyntax => "sql-syntax",
            Self::MigrationStatements => "migration-statements",
            Self::UnsupportedStatement => "unsupported-statement",
            Self::AlterTable => "alter-table",
            Self::TableOption => "table-option",
            Self::PrimaryKey => "primary-key",
            Self::ColumnType => "column-type",
            Self::IndexType => "index-type",
            Self::NumericSize => "numeric-size",
            Self::Sequence => "sequence",
            Self::SyncIndex => "sync-index",
            Self::Cascade => "cascade",
        }
    }

    /// What is wrong and what to do, to follow the item's name.
    const fn advice(self) -> &'static str {
        match self {
            Self::StringError => "returns a string or a boxed error; return an error enum",
            Self::FreeFnOnType => "is a free function on a type of its crate; make it a method",
            Self::BareId => "is an ID as a raw integer or Uuid; give it a newtype",
            Self::MagicNumber => "is a magic number; name it as a constant",
            Self::GetterPrefix => "is a getter; drop the get_ prefix",
            Self::PredicateType => "is named as a question; return a bool or rename it",
            Self::DerefImpl => "is for smart pointers only; give the type methods or AsRef",
            Self::StructBounds => {
                "is a bound the type does not need; put it on the impl that uses it"
            }
            Self::IoByReference => {
                "is a generic reader or writer by reference; take it by value, and callers can \
                 pass &mut"
            }
            Self::DocUnwrap => "has a documentation example that unwraps; use ?",
            Self::CliEnum => {
                "derives Parser on an enum, which has no place for global options; use a struct \
                 with a subcommand field"
            }
            Self::CliCase => "is not kebab-case, as commands and arguments are",
            Self::RowLock => {
                "is a row lock that DSQL does not have; use Update or KeyShare, and wait \
                 for neither"
            }
            Self::IsolationLevel => {
                "asks for an isolation level other than REPEATABLE READ, the only one \
                 DSQL has"
            }
            Self::SqlSyntax => "stops PostgreSQL's parser",
            Self::UnsupportedStatement => {
                "is a kind of statement that DSQL does not have; docs/dsql.md says what \
                 to do instead"
            }
            Self::AlterTable => {
                "uses a form of ALTER TABLE that DSQL does not have; docs/dsql.md says \
                 what to do instead"
            }
            Self::TableOption => {
                "uses a table or index option that DSQL does not have; docs/dsql.md says \
                 what to do instead"
            }
            Self::PrimaryKey => {
                "creates a table without a primary key, which DSQL cannot add later"
            }
            Self::ColumnType => {
                "has a type that DSQL does not store; docs/dsql.md says what to use \
                 instead"
            }
            Self::IndexType => "is in a key or index, and DSQL cannot index its type",
            Self::NumericSize => {
                "is a numeric with no precision, which DSQL makes numeric(18,6); give it \
                 one"
            }
            Self::Sequence => {
                "has a sequence that DSQL rejects; it needs bigint and an explicit CACHE \
                 of 1 or at least 65536"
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

    /// The page that the rule comes from. `docs/dsql.md`, `docs/api-design.md` or `docs/cli.md`
    /// quotes it.
    fn source(self) -> Option<String> {
        let page = match self {
            Self::RowLock | Self::UnsupportedStatement => {
                "working-with-postgresql-compatibility-supported-sql-features"
            }
            Self::IsolationLevel => "working-with-postgresql-compatibility-migration-guide",
            Self::MigrationStatements => "working-with-ddl",
            Self::AlterTable => "alter-table-syntax-support",
            Self::TableOption | Self::Cascade => "create-table-syntax-support",
            Self::PrimaryKey => "working-with-primary-keys",
            Self::ColumnType | Self::IndexType | Self::NumericSize => {
                "working-with-postgresql-compatibility-supported-data-types"
            }
            Self::Sequence => "create-sequence-syntax-support",
            Self::SyncIndex => "create-index-syntax-support",
            Self::GetterPrefix => return Some(format!("{API_GUIDELINES}naming.html#c-getter")),
            Self::PredicateType => {
                return Some(format!("{ELEGANT_APIS}#more-method-name-conventions"));
            }
            Self::DerefImpl => {
                return Some(format!("{API_GUIDELINES}predictability.html#c-deref"));
            }
            Self::StructBounds => {
                return Some(format!(
                    "{API_GUIDELINES}future-proofing.html#c-struct-bounds"
                ));
            }
            Self::IoByReference => {
                return Some(format!("{API_GUIDELINES}interoperability.html#c-rw-value"));
            }
            Self::DocUnwrap => {
                return Some(format!(
                    "{API_GUIDELINES}documentation.html#c-question-mark"
                ));
            }
            Self::CliEnum => return Some(format!("{CLI_GUIDE}handling-arguments.html")),
            Self::CliCase => {
                return Some(format!(
                    "{CLI_GUIDE}cli-parser.html#command-and-argument-case"
                ));
            }
            Self::StringError
            | Self::FreeFnOnType
            | Self::BareId
            | Self::MagicNumber
            | Self::SqlSyntax => return None,
        };
        Some(format!("{DSQL_GUIDE}{page}.html"))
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
                write!(f, "{file}: {item} {} [{}]", rule.advice(), rule.name())?;
                rule.source().map_or(Ok(()), |page| write!(f, " {page}"))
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
