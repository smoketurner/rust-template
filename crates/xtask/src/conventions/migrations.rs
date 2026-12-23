//! The rules for database migrations (`docs/migrations.md`): the `.sql` files in each crate's
//! `migrations/postgres/`, which Aurora DSQL runs, and `migrations/sqlite/`.
//!
//! The files are split into statements and words, not parsed. Comments, strings and quoted names
//! are skipped, and so is the body of a function, whose semicolons do not end the statement.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::source::{crate_dirs, entries, relative};
use super::{Error, Rule, Violation};

/// Where a crate keeps its migrations, and the rules for them. SQLite's migrator runs a whole file
/// in one transaction and builds indexes at once, so only the rule about the schema applies.
const DIRS: [(&str, &[Rule]); 2] = [
    (
        "migrations/postgres",
        &[Rule::MigrationStatements, Rule::SyncIndex, Rule::Cascade],
    ),
    ("migrations/sqlite", &[Rule::Cascade]),
];

/// The first words of the statements that may share a transaction. DSQL runs DDL one statement at
/// a time, and never together with these.
const DATA_STATEMENTS: [&str; 5] = ["INSERT", "UPDATE", "DELETE", "SELECT", "WITH"];

/// The length of the start of a foreign key's action, such as `ON DELETE CASCADE`.
const ACTION_WORDS: usize = 3;

/// Adds every violation of the migrations under `root` to `found`.
pub(super) fn check(root: &Path, found: &mut BTreeSet<Violation>) -> Result<(), Error> {
    let dirs = crate_dirs(root)?
        .into_iter()
        .flat_map(|krate| DIRS.map(|(dir, rules)| (krate.join(dir), rules)))
        .filter(|(dir, _)| dir.is_dir());
    for (dir, rules) in dirs {
        for path in entries(&dir)? {
            if path.extension().is_none_or(|extension| extension != "sql") {
                continue;
            }
            let file = relative(root, &path);
            let sql = fs::read_to_string(&path).map_err(|source| Error::Read {
                path: file.clone(),
                source,
            })?;
            let broken = violations(&sql)
                .into_iter()
                .filter(|(rule, _)| rules.contains(rule));
            found.extend(broken.map(|(rule, number)| Violation {
                rule,
                file: file.clone(),
                item: format!("statement {number}"),
            }));
        }
    }
    Ok(())
}

/// The rules `sql` breaks, each with the number of the statement that breaks it.
fn violations(sql: &str) -> Vec<(Rule, usize)> {
    let statements = Statement::split(sql);
    let mut broken = Vec::new();
    if statements.len() > 1 && !statements.iter().all(Statement::is_data) {
        broken.push((Rule::MigrationStatements, 2));
    }
    for (statement, number) in statements.iter().zip(1_usize..) {
        if statement.is_synchronous_index() {
            broken.push((Rule::SyncIndex, number));
        }
        if statement.cascades() {
            broken.push((Rule::Cascade, number));
        }
    }
    broken
}

/// One SQL statement: its unquoted words, in upper case.
#[derive(Debug, Default, PartialEq, Eq)]
struct Statement {
    words: Vec<String>,
}

impl Statement {
    /// The statements of `sql`, empty ones left out.
    fn split(sql: &str) -> Vec<Self> {
        let mut statements = Vec::new();
        let mut current = Self::default();
        // How many `BEGIN ATOMIC` and `CASE` blocks of an SQL function's body are open.
        let mut depth = 0_usize;
        for token in Tokens(sql) {
            match token {
                Token::Word(word) => {
                    let word = word.to_uppercase();
                    let after_begin = current.words.last().is_some_and(|last| last == "BEGIN");
                    match word.as_str() {
                        "ATOMIC" if after_begin => depth = depth.saturating_add(1),
                        "CASE" if depth > 0 => depth = depth.saturating_add(1),
                        "END" => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                    current.words.push(word);
                }
                Token::End if depth == 0 => statements.push(std::mem::take(&mut current)),
                Token::End => {}
            }
        }
        statements.push(current);
        statements.retain(|statement| !statement.words.is_empty());
        statements
    }

    /// Whether the statement starts with `words`.
    fn starts_with(&self, words: &[&str]) -> bool {
        self.words.len() >= words.len() && self.words.iter().zip(words).all(|(a, b)| a == b)
    }

    fn is_data(&self) -> bool {
        DATA_STATEMENTS.iter().any(|word| self.starts_with(&[word]))
    }

    /// Whether it is a `CREATE INDEX` without `ASYNC`.
    fn is_synchronous_index(&self) -> bool {
        [&["CREATE", "INDEX"][..], &["CREATE", "UNIQUE", "INDEX"]]
            .iter()
            .any(|index| {
                self.starts_with(index) && !self.starts_with(&[index, &["ASYNC"][..]].concat())
            })
    }

    /// Whether it gives a table a foreign key whose `ON DELETE` or `ON UPDATE` is `CASCADE`,
    /// `SET NULL` or `SET DEFAULT`. No other clause of these statements has those three words.
    fn cascades(&self) -> bool {
        (self.starts_with(&["CREATE", "TABLE"]) || self.starts_with(&["ALTER", "TABLE"]))
            && self.words.windows(ACTION_WORDS).any(|words| {
                matches!(words, [on, event, action]
                    if on == "ON"
                        && matches!(event.as_str(), "DELETE" | "UPDATE")
                        && matches!(action.as_str(), "CASCADE" | "SET"))
            })
    }
}

/// What the rules read of SQL.
#[derive(Debug)]
enum Token<'a> {
    /// A keyword, a number or an unquoted name.
    Word(&'a str),
    /// The `;` after a statement.
    End,
}

/// The tokens of the SQL that is left to read.
struct Tokens<'a>(&'a str);

impl<'a> Tokens<'a> {
    /// Takes the text up to and including `end`, or all of it when `end` is missing.
    fn skip_past(&mut self, end: &str) {
        self.0 = self.0.split_once(end).map_or("", |(_, rest)| rest);
    }

    /// Takes a block comment after its `/*`. PostgreSQL nests them.
    fn skip_comment(&mut self) {
        let mut depth = 1_usize;
        while depth > 0 && !self.0.is_empty() {
            if let Some(rest) = self.0.strip_prefix("/*") {
                depth = depth.saturating_add(1);
                self.0 = rest;
            } else if let Some(rest) = self.0.strip_prefix("*/") {
                depth = depth.saturating_sub(1);
                self.0 = rest;
            } else {
                self.skip_char();
            }
        }
    }

    /// Takes an `E'...'` string after its opening quote. A backslash escapes the next character.
    fn skip_escape_string(&mut self) {
        while let Some(c) = self.skip_char() {
            match c {
                '\\' => {
                    self.skip_char();
                }
                '\'' => break,
                _ => {}
            }
        }
    }

    fn skip_char(&mut self) -> Option<char> {
        let mut chars = self.0.chars();
        let c = chars.next();
        self.0 = chars.as_str();
        c
    }

    /// Takes the word at the start of the text, which may be empty.
    fn take_word(&mut self) -> &'a str {
        let end = self
            .0
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .unwrap_or(self.0.len());
        let (word, rest) = self.0.split_at_checked(end).unwrap_or((self.0, ""));
        self.0 = rest;
        word
    }

    /// The `$tag$` at the start of the text, which opens a string that the same tag closes. A
    /// parameter such as `$1` is not one.
    fn dollar_quote(&self) -> Option<&'a str> {
        let (tag, _) = self.0.strip_prefix('$')?.split_once('$')?;
        let is_tag = tag.chars().all(|c| c.is_alphanumeric() || c == '_')
            && !tag.starts_with(|c: char| c.is_ascii_digit());
        // The tag and the `$` on each side of it.
        is_tag.then(|| self.0.get(..tag.len().saturating_add(2)))?
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            if let Some(quote) = self.dollar_quote() {
                self.0 = self.0.strip_prefix(quote).unwrap_or_default();
                self.skip_past(quote);
            } else if let Some(rest) = self.0.strip_prefix("--") {
                self.0 = rest;
                self.skip_past("\n");
            } else if let Some(rest) = self.0.strip_prefix("/*") {
                self.0 = rest;
                self.skip_comment();
            } else if let Some(rest) = self
                .0
                .strip_prefix("E'")
                .or_else(|| self.0.strip_prefix("e'"))
            {
                self.0 = rest;
                self.skip_escape_string();
            } else if self
                .0
                .starts_with(|c: char| c.is_alphanumeric() || c == '_')
            {
                return Some(Token::Word(self.take_word()));
            } else {
                // A doubled quote inside a string reads as two strings, which skips the same text.
                match self.skip_char()? {
                    '\'' => self.skip_past("'"),
                    '"' => self.skip_past("\""),
                    ';' => return Some(Token::End),
                    _ => {}
                }
            }
        }
    }
}
