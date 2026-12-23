//! The rules for database migrations (`docs/migrations.md`): the `.sql` files in each crate's
//! `migrations/postgres/`, which Aurora DSQL runs, and `migrations/sqlite/`.
//!
//! PostgreSQL's own parser reads the files for DSQL, and [`Schema`] checks its syntax tree. DSQL
//! adds two things that the parser does not know: `ASYNC`, which is taken out first, and
//! `AWS IAM`. SQLite's files are only split into tokens, because their syntax is not PostgreSQL's.

mod schema;

use std::collections::BTreeSet;
use std::fs;
use std::ops::Range;
use std::path::Path;

use schema::{Mode, Schema, Statement};

use super::source::{crate_dirs, entries, relative};
use super::{Error, Rule, Violation};

/// Where a crate keeps the migrations that DSQL runs.
const DSQL: &str = "migrations/postgres";
const SQLITE: &str = "migrations/sqlite";

/// A rule that a file breaks, and the item in the file that breaks it.
type Broken = (Rule, String);

/// Adds every violation of the migrations under `root` to `found`.
pub(super) fn check(root: &Path, found: &mut BTreeSet<Violation>) -> Result<(), Error> {
    for krate in crate_dirs(root)? {
        // A later migration changes the tables of an earlier one, so a crate's files share this.
        let mut schema = Schema::default();
        for (file, sql) in read(root, &krate.join(DSQL))? {
            found.extend(violations(file, dsql(&sql, &mut schema)));
        }
        for (file, sql) in read(root, &krate.join(SQLITE))? {
            found.extend(violations(file, sqlite(&sql)));
        }
    }
    Ok(())
}

fn violations(file: String, broken: Vec<Broken>) -> impl Iterator<Item = Violation> {
    broken.into_iter().map(move |(rule, item)| Violation {
        rule,
        file: file.clone(),
        item,
    })
}

/// The path and text of each `.sql` file in `dir`, in order; none when there is no `dir`.
fn read(root: &Path, dir: &Path) -> Result<Vec<(String, String)>, Error> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    entries(dir)?
        .into_iter()
        .filter(|path| path.extension().is_some_and(|extension| extension == "sql"))
        .map(|path| {
            let file = relative(root, &path);
            match fs::read_to_string(&path) {
                Ok(sql) => Ok((file, sql)),
                Err(source) => Err(Error::Read { path: file, source }),
            }
        })
        .collect()
}

/// The rules a migration for DSQL breaks.
fn dsql(sql: &str, schema: &mut Schema) -> Vec<Broken> {
    parse(sql, schema).unwrap_or_else(|error| vec![syntax_error(&error)])
}

fn parse(sql: &str, schema: &mut Schema) -> Result<Vec<Broken>, pg_query::Error> {
    let tokens = Tokens::scan(sql)?;
    if tokens.start_with(&["AWS", "IAM"]) {
        return Ok(if tokens.are_one_statement() {
            Vec::new()
        } else {
            vec![(Rule::MigrationStatements, statement(1))]
        });
    }
    let asyncs = tokens.asyncs();
    let mut plain = sql.to_owned();
    for word in &asyncs {
        plain.replace_range(word.clone(), &" ".repeat(word.len()));
    }
    let tree = pg_query::parse(&plain, pg_query::ParserOptions::default())?.protobuf;

    let mut broken = Vec::new();
    let statements: Vec<Statement<'_>> = tree
        .stmts
        .iter()
        .filter_map(|raw| {
            let node = raw.stmt.as_ref()?.node.as_ref()?;
            let start = usize::try_from(raw.stmt_location).unwrap_or_default();
            // The length is 0 for a last statement that has no semicolon.
            let end = match usize::try_from(raw.stmt_len) {
                Ok(length) if length > 0 => start.saturating_add(length),
                _ => sql.len(),
            };
            let mode = if asyncs.iter().any(|word| (start..end).contains(&word.start)) {
                Mode::Async
            } else {
                Mode::Plain
            };
            Some(Statement { node, mode })
        })
        .collect();
    if statements.len() > 1 && !statements.iter().all(Statement::is_data) {
        broken.push((Rule::MigrationStatements, statement(1)));
    }
    for (index, found) in statements.iter().enumerate() {
        broken.extend(schema.apply(found, &statement(index)));
    }
    Ok(broken)
}

/// The rules a migration for SQLite breaks.
fn sqlite(sql: &str) -> Vec<Broken> {
    match Tokens::scan(sql) {
        Ok(tokens) => tokens
            .cascades()
            .map(|index| (Rule::Cascade, statement(index)))
            .collect(),
        Err(error) => vec![syntax_error(&error)],
    }
}

fn syntax_error(error: &pg_query::Error) -> Broken {
    // An exception is one line of a file with tabs.
    let error = error.to_string();
    let words: Vec<&str> = error.split_whitespace().collect();
    (Rule::SqlSyntax, format!("`{}`", words.join(" ")))
}

/// The item for the statement at `index`, which people count from 1.
fn statement(index: usize) -> String {
    format!("statement {}", index.saturating_add(1))
}

/// The tokens of a file, with where each is. Comments are left out.
struct Tokens<'a>(Vec<(&'a str, Range<usize>)>);

impl<'a> Tokens<'a> {
    fn scan(sql: &'a str) -> Result<Self, pg_query::Error> {
        let tokens = pg_query::scan(sql)?.tokens;
        Ok(Self(
            tokens
                .iter()
                .filter_map(|token| {
                    let range =
                        usize::try_from(token.start).ok()?..usize::try_from(token.end).ok()?;
                    Some((sql.get(range.clone())?, range))
                })
                .filter(|(text, _)| !text.starts_with("--") && !text.starts_with("/*"))
                .collect(),
        ))
    }

    /// Whether the tokens from the first on are `words`, in any case.
    fn start_with(&self, words: &[&str]) -> bool {
        self.0.len() >= words.len()
            && self
                .0
                .iter()
                .zip(words)
                .all(|((text, _), word)| text.eq_ignore_ascii_case(word))
    }

    fn are_one_statement(&self) -> bool {
        self.0
            .iter()
            .skip_while(|(text, _)| *text != ";")
            .all(|(text, _)| *text == ";")
    }

    /// Where the `ASYNC` of each `CREATE INDEX ASYNC` and `ALTER TABLE ASYNC` is.
    fn asyncs(&self) -> Vec<Range<usize>> {
        self.0
            .array_windows()
            .filter(|[(verb, _), (object, _), (word, _)]| {
                let is = |text: &str, word| text.eq_ignore_ascii_case(word);
                is(word, "ASYNC")
                    && ((is(object, "INDEX") && (is(verb, "CREATE") || is(verb, "UNIQUE")))
                        || (is(object, "TABLE") && is(verb, "ALTER")))
            })
            .map(|[_, _, (_, range)]| range.clone())
            .collect()
    }

    /// The index of each statement with `ON DELETE` or `ON UPDATE`, then `CASCADE` or `SET`. Only
    /// a foreign key has those three words. The semicolons in a trigger count as statements too.
    fn cascades(&self) -> impl Iterator<Item = usize> {
        self.0
            .split(|(text, _)| *text == ";")
            .enumerate()
            .filter(|(_, tokens)| {
                tokens
                    .array_windows()
                    .any(|[(on, _), (event, _), (action, _)]| {
                        let is = |text: &str, word| text.eq_ignore_ascii_case(word);
                        is(on, "ON")
                            && (is(event, "DELETE") || is(event, "UPDATE"))
                            && (is(action, "CASCADE") || is(action, "SET"))
                    })
            })
            .map(|(index, _)| index)
    }
}
