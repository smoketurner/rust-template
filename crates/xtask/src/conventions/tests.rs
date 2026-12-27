#![expect(
    clippy::unwrap_used,
    reason = "test code: a failed unwrap is a failed test"
)]

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use super::{Error, Problem, Rule, check, exceptions, migrations};

/// A root manifest that follows every rule.
const ROOT: &str = "[workspace.package]\nrust-version = \"1.99.0\"\n\
     [workspace.dependencies]\n\
     serde-json = { version = \"=1.0.0\", default-features = false }\n";

/// A member manifest that follows every rule.
const MEMBER: &str = "[package]\nname = \"x\"\nversion.workspace = true\n\
     edition.workspace = true\nrust-version.workspace = true\nlicense.workspace = true\n\
     repository.workspace = true\npublish.workspace = true\n[lints]\nworkspace = true\n\
     [dependencies]\nserde-json = { workspace = true, features = [\"std\"] }\n\
     sibling = { path = \"../sibling\" }\n";

/// A workspace in a temporary directory, removed when dropped.
struct Workspace {
    root: PathBuf,
}

impl Workspace {
    /// A workspace with one library crate, `lib`, whose `src/lib.rs` is `source`. `name` is the
    /// test's own, so tests running together do not share a directory.
    fn new(name: &str, source: &str) -> Self {
        let root = std::env::temp_dir().join(format!("xtask-{name}-{}", std::process::id()));
        let workspace = Self { root };
        workspace.write("crates/lib/Cargo.toml", MEMBER);
        workspace.write("crates/lib/src/lib.rs", source);
        workspace.write("Cargo.toml", ROOT);
        workspace.write("rust-toolchain.toml", "[toolchain]\nchannel = \"1.99.0\"\n");
        workspace.write(
            ".clippy.toml",
            "absolute-paths-allowed-crates = [\"serde_json\"]\n",
        );
        workspace.write("deny.toml", "");
        workspace
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// The items that break `rule`.
    fn items(&self, rule: Rule) -> Vec<String> {
        check(&self.root)
            .unwrap()
            .problems
            .into_iter()
            .filter_map(|problem| match problem {
                Problem::Violation(violation) if violation.rule == rule => Some(violation.item),
                _ => None,
            })
            .collect()
    }

    fn problems(&self) -> Vec<String> {
        let report = check(&self.root).unwrap();
        report.problems.iter().map(ToString::to_string).collect()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.root));
    }
}

const STRINGLY: &str = "pub fn load() -> Result<(), String> { Ok(()) }\n";

#[test]
fn string_errors_are_found_in_libraries_only() {
    let workspace = Workspace::new(
        "string-error",
        "pub fn stringly() -> Result<(), String> { Ok(()) }\n\
         pub fn typed() -> Result<String, std::io::Error> { todo!() }\n\
         pub fn text() -> Result<(), &'static str> { Ok(()) }\n\
         pub fn boxed() -> Result<(), Box<dyn std::error::Error + Send>> { Ok(()) }\n\
         pub fn concrete() -> Result<(), Box<LoadError>> { Ok(()) }\n\
         pub fn callback() -> Result<(), Box<dyn Fn()>> { Ok(()) }\n\
         pub struct Store; impl Store { fn save(&self) -> Result<u8, String> { Ok(0) } }\n\
         pub trait Load { fn load(&self) -> Result<(), String>; }\n\
         impl Load for Store { fn load(&self) -> Result<(), String> { Ok(()) } }\n\
         mod inner { fn deep() -> Result<(), std::string::String> { Ok(()) } }\n",
    );
    // The library's own binaries, and a crate that is only a binary.
    workspace.write("crates/lib/src/main.rs", STRINGLY);
    workspace.write("crates/lib/src/bin/tool.rs", STRINGLY);
    workspace.write("crates/app/Cargo.toml", MEMBER);
    workspace.write("crates/app/src/main.rs", STRINGLY);
    assert_eq!(
        workspace.items(Rule::StringError),
        [
            "Load::load",
            "Store::save",
            "boxed",
            "inner::deep",
            "stringly",
            "text"
        ]
    );
}

#[test]
fn free_functions_on_a_crate_type_are_found() {
    let workspace = Workspace::new(
        "free-fn",
        "pub struct Map; pub enum Kind { A } pub type Alias = Map;\n\
         mod inner { pub struct Deep; }\n\
         fn size(map: &Map) -> usize { 0 }\n\
         fn kind_name(kind: Kind) -> u8 { 0 }\n\
         fn grow(map: &mut &mut Map) {}\n\
         fn aliased(map: &Alias) {}\n\
         fn deep(d: &inner::Deep) {}\n\
         fn later(text: &str, map: &Map) {}\n\
         fn mode(text: &str, kind: Kind) {}\n\
         fn pathed(text: &str, map: &other::Map) {}\n\
         mod imported { use other::Map; fn shadowed(map: &Map) {} }\n\
         mod renamed { use other::Thing as Map; fn shadowed(map: &Map) {} }\n\
         mod grouped { use other::{ast::{self}}; fn moduled(m: &ast::Map) {}\n\
         fn own(m: &self::super::Map) {} }\n\
         mod child { use other::Map; mod inner { fn unseen(m: &crate::Map) {}\n\
         fn local(m: &super::super::Map) {} } }\n\
         fn none() {}\n\
         impl Map { fn method(&self) {} fn new(other: &Map) -> Self { Map } }\n",
    );
    assert_eq!(
        workspace.items(Rule::FreeFnOnType),
        [
            "child::inner::local",
            "child::inner::unseen",
            "deep",
            "grouped::own",
            "grow",
            "kind_name",
            "later",
            "size"
        ]
    );
}

#[test]
fn bare_ids_are_found() {
    let workspace = Workspace::new(
        "bare-id",
        "pub struct UserId(Uuid);\n\
         impl UserId { pub const fn new(id: Uuid) -> Self { Self(id) }\n\
           pub fn pair(id: Uuid, other: u8) -> Self { Self(id) } }\n\
         pub struct Note { pub id: uuid::Uuid, pub parent_id: Option<Uuid>, pub row_index: i64,\n\
           pub author_id: UserId, pub key: Uuid, pub count: u32, hidden_id: u32 }\n\
         impl Note { pub fn at(revision: u32) -> Self { todo!() } fn mine(&self, id: u8) {} }\n\
         pub(crate) fn select(user_id: Uuid, count: usize) {}\n\
         fn private(user_id: Uuid) {}\n\
         pub trait Store { fn get(&self, note_id: Uuid); }\n\
         impl Store for Note { fn get(&self, note_id: Uuid) {} }\n",
    );
    assert_eq!(
        workspace.items(Rule::BareId),
        [
            "Note.id",
            "Note.parent_id",
            "Note.row_index",
            "Note::at(revision)",
            "Store::get(note_id)",
            "UserId::pair(id)",
            "select(user_id)"
        ]
    );
}

#[test]
fn magic_numbers_are_found_once_per_function_and_value() {
    let workspace = Workspace::new(
        "magic-number",
        "const LIMIT: u32 = 4096;\n\
         pub fn scale(x: f32) -> f32 { let a: [u8; 16] = [0; 16]; x * 0.25 + 1.0 + 0.25 }\n\
         pub fn small(x: u32) -> u32 { x + 1 + 2 + 0 + LIMIT }\n\
         pub fn hex(x: u32) -> u32 { match x { 7 => 0x10, _ => 1_000u32 } }\n\
         pub fn macro_args() { let _ = format!(\"{}\", 99); }\n\
         pub fn nested() { const INNER: u8 = 77; fn helper() -> u8 { 5 } }\n\
         pub struct S; impl Clone for S { fn clone(&self) -> Self { f(33) } }\n\
         pub trait T { fn d(&self) -> u8 { 9 } }\n",
    );
    // The 16 in `[u8; 16]` is part of a type; the 16 in `[0; 16]` is an expression.
    assert_eq!(
        workspace.items(Rule::MagicNumber),
        [
            "S::clone:33",
            "T::d:9",
            "hex:1000",
            "hex:16",
            "scale:0.25",
            "scale:16"
        ]
    );
}

#[test]
fn code_under_test_is_left_out() {
    let workspace = Workspace::new(
        "test-code",
        "#[cfg(test)] mod helpers;\n\
         #[cfg(test)] mod inline { fn t() -> Result<(), String> { Ok(()) } }\n\
         #[cfg(any(test, feature = \"x\"))] pub fn gated() -> Result<(), String> { Ok(()) }\n\
         #[test] fn a_test() -> Result<(), String> { Ok(()) }\n\
         mod store;\n",
    );
    for path in [
        "src/helpers.rs",
        "src/helpers/deep.rs",
        "src/tests.rs",
        "src/fixtures.rs",
        "src/store_tests.rs",
        "src/tests/it.rs",
        "src/store/checks.rs",
        "tests/it.rs",
    ] {
        workspace.write(&format!("crates/lib/{path}"), STRINGLY);
    }
    workspace.write("crates/lib/src/store.rs", "#[cfg(test)] mod checks;\n");
    assert_eq!(workspace.problems(), Vec::<String>::new());
}

#[test]
fn an_exception_covers_its_violation_until_the_code_is_fixed() {
    let workspace = Workspace::new("exceptions", STRINGLY);
    assert_eq!(
        workspace.problems(),
        [
            "crates/lib/src/lib.rs: load returns a string or a boxed error; return an error enum \
             [string-error]"
        ]
    );
    workspace.write(
        exceptions::FILE,
        "# comment\n\nstring-error\tcrates/lib/src/lib.rs\tload\tthe plugin API fixes it\n",
    );
    assert_eq!(workspace.problems(), Vec::<String>::new());
    workspace.write("crates/lib/src/lib.rs", "pub fn load() {}\n");
    assert_eq!(
        workspace.problems(),
        [
            "conventions-exceptions.tsv: string-error crates/lib/src/lib.rs load no longer \
             matches the code; remove the line"
        ]
    );
}

#[test]
fn a_malformed_exception_is_an_error() {
    let workspace = Workspace::new("malformed", STRINGLY);
    for line in [
        "string-error\tcrates/lib/src/lib.rs\tload",
        "string-error\tcrates/lib/src/lib.rs\tload\t ",
    ] {
        workspace.write(exceptions::FILE, &format!("# comment\n{line}\n"));
        assert!(
            matches!(
                check(&workspace.root),
                Err(Error::ExceptionFields { line: 2 })
            ),
            "{line}"
        );
    }
    workspace.write(exceptions::FILE, "no-such-rule\ta\tb\tc\n");
    assert!(matches!(
        check(&workspace.root),
        Err(Error::ExceptionRule { line: 1, rule }) if rule == "no-such-rule"
    ));
}

#[test]
fn source_that_does_not_parse_or_is_missing_is_an_error() {
    let workspace = Workspace::new("unreadable", "fn {\n");
    assert!(matches!(
        check(&workspace.root),
        Err(Error::Parse { path, .. }) if path == "crates/lib/src/lib.rs"
    ));
    assert!(matches!(
        check(&workspace.root.join("nowhere")),
        Err(Error::Read { .. })
    ));
}

#[test]
fn workspace_dependencies_are_exact_and_without_default_features() {
    let workspace = Workspace::new("menu", "");
    workspace.write(
        ".clippy.toml",
        "absolute-paths-allowed-crates = [\"exact\", \"caret\", \"range\", \"defaults\",\n\
         \"bare\", \"pinned\", \"branch\"]\n",
    );
    workspace.write(
        "Cargo.toml",
        "[workspace.package]\nrust-version = \"1.99.0\"\n[workspace.dependencies]\n\
         exact = { version = \"=1.2.3\", default-features = false }\n\
         caret = { version = \"1.2.3\", default-features = false }\n\
         range = { version = \"=1.2, <2\", default-features = false }\n\
         defaults = { version = \"=1.2.3\" }\n\
         bare = \"=1.2.3\"\n\
         pinned = { git = \"https://example.com/x\", rev = \"abc\", default-features = false }\n\
         branch = { git = \"https://example.com/x\", default-features = false }\n\
         unlisted-crate = { version = \"=1.2.3\", default-features = false }\n\
         own = { path = \"crates/own\" }\n",
    );
    assert_eq!(
        workspace.problems(),
        [
            "Cargo.toml: workspace dependency `bare` does not set default-features = false",
            "Cargo.toml: workspace dependency `branch` is not pinned to a `rev`",
            "Cargo.toml: workspace dependency `caret` is not pinned to an exact version, \"=x.y.z\"",
            "Cargo.toml: workspace dependency `defaults` does not set default-features = false",
            "Cargo.toml: workspace dependency `range` is not pinned to an exact version, \"=x.y.z\"",
            ".clippy.toml: absolute-paths-allowed-crates is missing \"unlisted_crate\"",
        ]
    );
}

#[test]
fn the_dependency_anchor_mirrors_the_menu_while_it_exists() {
    let workspace = Workspace::new("anchor", "");
    let anchor = "crates/deps-lock/Cargo.toml";
    let section = "[target.'cfg(any())'.dependencies]\n";
    let manifest = MEMBER.replace("[dependencies]\n", section);
    workspace.write("crates/deps-lock/src/lib.rs", "");
    workspace.write(anchor, &manifest);
    assert_eq!(workspace.problems(), Vec::<String>::new());
    workspace.write(anchor, &manifest.replace("serde-json", "other"));
    assert_eq!(
        workspace.problems(),
        ["crates/deps-lock/Cargo.toml: workspace dependency `serde-json` is missing"]
    );
}

#[test]
fn the_toolchain_is_exact_and_matches_the_rust_version() {
    let workspace = Workspace::new("toolchain", "");
    let inexact = "rust-toolchain.toml: channel is not an exact x.y.z release";
    let differs = "rust-toolchain.toml: channel differs from Cargo.toml's rust-version";
    for (channel, problems) in [
        ("1.98.0", vec![differs]),
        ("stable", vec![inexact, differs]),
        ("1.99", vec![inexact, differs]),
    ] {
        workspace.write(
            "rust-toolchain.toml",
            &format!("[toolchain]\nchannel = \"{channel}\"\n"),
        );
        assert_eq!(workspace.problems(), problems, "{channel}");
    }
}

#[test]
fn members_inherit_from_the_workspace() {
    let workspace = Workspace::new("member", "");
    workspace.write(
        "crates/lib/Cargo.toml",
        &format!(
            "{}[target.'cfg(unix)'.dev-dependencies]\ninline = \"1\"\n\
             versioned = {{ path = \"../x\", version = \"1\" }}\n",
            MEMBER
                .replace("edition.workspace = true", "edition = \"2024\"")
                .replace(
                    "[lints]\nworkspace = true",
                    "[lints.clippy]\npanic = \"allow\""
                )
        ),
    );
    assert_eq!(
        workspace.problems(),
        [
            "crates/lib/Cargo.toml: package.edition does not inherit from the workspace",
            "crates/lib/Cargo.toml: [lints] does not inherit from the workspace",
            "crates/lib/Cargo.toml: dependency `inline` does not inherit from the workspace",
            "crates/lib/Cargo.toml: dependency `versioned` does not inherit from the workspace",
        ]
    );
}

#[test]
fn cargo_deny_exceptions_have_a_reason() {
    let workspace = Workspace::new("deny", "");
    workspace.write(
        "deny.toml",
        "[advisories]\nignore = [\"RUSTSEC-0000-0001\", { id = \"RUSTSEC-0000-0002\", reason = \"why\" }]\n\
         [bans]\nskip = [{ crate = \"a\", reason = \"why\" }, { crate = \"b\" }]\n\
         skip-tree = [{ crate = \"c\", reason = \" \" }]\n",
    );
    assert_eq!(
        workspace.problems(),
        [
            "deny.toml: an entry of advisories.ignore has no reason",
            "deny.toml: an entry of bans.skip has no reason",
            "deny.toml: an entry of bans.skip-tree has no reason",
        ]
    );
}

#[test]
fn a_crate_without_source_is_checked() {
    let workspace = Workspace::new("no-src", "");
    workspace.write("crates/it/Cargo.toml", MEMBER);
    workspace.write("crates/it/tests/it/main.rs", STRINGLY);
    assert_eq!(workspace.problems(), Vec::<String>::new());
}

#[test]
fn a_dockerfile_builds_with_the_toolchain() {
    let workspace = Workspace::new("dockerfile", "");
    workspace.write(
        "Dockerfile",
        "# FROM rust:1.0.0\nFROM --platform=linux/amd64 rust:1.99.0-alpine AS a\n\
         FROM docker.io/library/rust:1.99.0@sha256:00\nFROM alpine:3 AS rust\n",
    );
    workspace.write("Dockerfile.build.dockerignore", "FROM rust:1.0.0\n");
    assert_eq!(workspace.problems(), Vec::<String>::new());
    workspace.write(
        "Dockerfile.build",
        "from rust:1.99.1-alpine\nFROM rust:1.99\n",
    );
    assert_eq!(
        workspace.problems(),
        [
            "Dockerfile.build: image `rust:1.99.1-alpine` is not of rust-toolchain.toml's release",
            "Dockerfile.build: image `rust:1.99` is not of rust-toolchain.toml's release",
        ]
    );
}

/// The rule and item of each problem in a crate's DSQL migrations, which are `files` in order.
fn broken(name: &str, files: &[&str]) -> Vec<String> {
    let workspace = Workspace::new(name, "");
    for (sql, number) in files.iter().zip(1_usize..) {
        workspace.write(
            &format!("crates/lib/migrations/postgres/{number:04}_x.sql"),
            sql,
        );
    }
    let mut found = BTreeSet::new();
    migrations::check(&workspace.root, &mut found).unwrap();
    found
        .into_iter()
        .map(|violation| format!("{}: {}", violation.rule.name(), violation.item))
        .collect()
}

/// `sql` after a table for it to use.
fn broken_after_table(name: &str, sql: &str) -> Vec<String> {
    let table = "CREATE TABLE s.a (id uuid PRIMARY KEY, b text, d jsonb, n bigint);";
    broken(name, &[table, sql])
}

#[test]
fn migrations_that_dsql_accepts_pass() {
    for sql in [
        "",
        "-- CREATE INDEX i ON a (b);\nCREATE TABLE c (b TEXT PRIMARY KEY DEFAULT 'it''s; TRUNCATE');;\n",
        "/* one; /* nested; */ two; */ CREATE UNIQUE INDEX ASYNC i ON a (b)",
        "create index async if not exists i on a (lower(b) nulls first) include (d) where n > 1;",
        "CREATE INDEX ASYNC ON a (b);",
        "INSERT INTO a VALUES (1); UPDATE a SET b = 1; WITH c AS (SELECT 1) DELETE FROM a;",
        "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN x := 1; RETURN NEW; \
         END; $$;",
        "CREATE FUNCTION f(a int) RETURNS int LANGUAGE sql BEGIN ATOMIC \
         SELECT CASE WHEN a > 1 THEN 1 END; SELECT 2; END;",
        "CREATE TABLE c (b uuid PRIMARY KEY REFERENCES a, d uuid REFERENCES e ON DELETE RESTRICT \
         ON UPDATE NO ACTION, UNIQUE NULLS NOT DISTINCT (d) INCLUDE (b));",
        "CREATE TABLE c (a smallint, b int, c real, d double precision, e decimal(10, 2), \
         f char(3), g varchar(9), h date, i time, j timetz, k timestamp, l timestamptz, \
         m interval, n inet, o cidr, p macaddr, q macaddr8, r boolean, s bytea, t json, \
         u jsonb STORAGE PLAIN, v text GENERATED ALWAYS AS (lower(g)) STORED, PRIMARY KEY (a, b));",
        "CREATE TABLE c (b bigint GENERATED ALWAYS AS IDENTITY (CACHE 65536) PRIMARY KEY);",
        "CREATE TABLE c (LIKE a INCLUDING ALL);",
        "CREATE SEQUENCE q AS bigint START 101 CACHE 3000000000;",
        "ALTER SEQUENCE q RESTART WITH 5;",
        "CREATE VIEW v AS SELECT string_to_array(b, ',') FROM a;",
        "CREATE STATISTICS t (dependencies) ON b, n FROM a;",
        "AWS IAM GRANT r TO 'arn:aws:iam::1:role/x';",
        "ANALYZE a;",
    ] {
        assert_eq!(
            broken_after_table("dsql-ok", sql),
            Vec::<String>::new(),
            "{sql}"
        );
    }
    let domain = [
        "CREATE DOMAIN d AS text;",
        "CREATE TABLE c (b d PRIMARY KEY);",
    ];
    assert_eq!(broken("dsql-domain", &domain), Vec::<String>::new());
}

/// Every form in the syntax AWS documents for `ALTER TABLE`.
#[test]
fn alter_table_forms_that_dsql_has_pass() {
    for change in [
        "ADD c text",
        "ADD COLUMN IF NOT EXISTS c numeric(10, 2) STORAGE DEFAULT, ADD e double precision",
        "DROP COLUMN IF EXISTS b CASCADE, DROP CONSTRAINT c",
        "ALTER COLUMN b SET DEFAULT coalesce('a', 'b'), ALTER n DROP DEFAULT",
        "ALTER b DROP NOT NULL",
        "ALTER b DROP EXPRESSION IF EXISTS",
        "ALTER n ADD GENERATED ALWAYS AS IDENTITY (CACHE 1)",
        "ALTER n SET GENERATED BY DEFAULT SET INCREMENT BY 2 RESTART WITH 5",
        "ALTER n RESTART",
        "ALTER n DROP IDENTITY",
        "ALTER b SET STORAGE PLAIN",
        "ALTER CONSTRAINT c DEFERRABLE INITIALLY DEFERRED",
        "ADD CHECK (n IN (1, 2)) NOT VALID",
        "ADD CONSTRAINT c FOREIGN KEY (b) REFERENCES e NOT VALID",
        "ADD CONSTRAINT c UNIQUE USING INDEX i",
        "DISABLE TRIGGER ALL",
        "ENABLE TRIGGER t",
        "OWNER TO CURRENT_USER",
        "RENAME b TO c",
        "RENAME CONSTRAINT b TO c",
        "RENAME TO c",
        "SET SCHEMA s",
    ] {
        let sql = format!("ALTER TABLE IF EXISTS s.a {change};");
        assert_eq!(
            broken_after_table("alter-ok", &sql),
            Vec::<String>::new(),
            "{sql}"
        );
    }
    let validate = "ALTER TABLE ASYNC IF EXISTS s.a VALIDATE CONSTRAINT c;";
    assert_eq!(
        broken_after_table("alter-ok", validate),
        Vec::<String>::new()
    );
}

#[test]
fn alter_table_forms_that_dsql_lacks_are_found() {
    for change in [
        "a ADD COLUMN c text NOT NULL",
        "a ADD c text DEFAULT 'x'",
        "a ADD c uuid REFERENCES e",
        "a ADD c text UNIQUE",
        "a ADD c text, ADD e int DEFAULT 1",
        "a ADD CONSTRAINT c CHECK (n > 0)",
        "a ADD FOREIGN KEY (b) REFERENCES e",
        "a ADD UNIQUE (b)",
        "a ADD PRIMARY KEY (b)",
        "a ADD CONSTRAINT c PRIMARY KEY USING INDEX i",
        "a ALTER COLUMN b TYPE bigint",
        "a ALTER b SET DATA TYPE bigint",
        "s.a ALTER b SET NOT NULL",
        "a ALTER b SET STATISTICS 100",
        "a SET (fillfactor = 70)",
        "a ENABLE ROW LEVEL SECURITY",
        "a VALIDATE CONSTRAINT c",
        "ASYNC a DROP COLUMN b",
    ] {
        let sql = format!("ALTER TABLE {change};");
        assert_eq!(
            broken_after_table("alter-broken", &sql),
            ["alter-table: statement 1"],
            "{sql}"
        );
    }
}

/// One migration for each thing DSQL lacks or does differently, and the rule and item it breaks.
const BROKEN: &[(&str, &str)] = &[
    (
        "CREATE TABLE c (b text PRIMARY KEY); INSERT INTO c VALUES ('c');",
        "migration-statements: statement 2",
    ),
    (
        "INSERT INTO a VALUES (1); DROP TABLE b;",
        "migration-statements: statement 2",
    ),
    (
        "AWS IAM GRANT r TO 'x'; DROP TABLE b;",
        "migration-statements: statement 2",
    ),
    ("CREATE INDEX i ON a (b);", "sync-index: statement 1"),
    ("CREATE UNIQUE INDEX i ON a (b);", "sync-index: statement 1"),
    (
        "ALTER TABLE a ADD FOREIGN KEY (b) REFERENCES c on update set null NOT VALID;",
        "cascade: statement 1",
    ),
    (
        "CREATE TABLE c (b uuid PRIMARY KEY REFERENCES a ON DELETE CASCADE);",
        "cascade: statement 1",
    ),
    (
        "CREATE TABLE c (b uuid PRIMARY KEY, FOREIGN KEY (b) REFERENCES a ON DELETE SET DEFAULT);",
        "cascade: statement 1",
    ),
    ("TRUNCATE a;", "unsupported-statement: statement 1"),
    ("VACUUM a;", "unsupported-statement: statement 1"),
    (
        "CREATE EXTENSION pgcrypto;",
        "unsupported-statement: statement 1",
    ),
    (
        "CREATE TYPE t AS ENUM ('a');",
        "unsupported-statement: statement 1",
    ),
    (
        "CREATE TYPE t AS (b int);",
        "unsupported-statement: statement 1",
    ),
    (
        "CREATE TYPE t AS RANGE (subtype = int4);",
        "unsupported-statement: statement 1",
    ),
    ("CREATE TYPE t;", "unsupported-statement: statement 1"),
    (
        "CREATE TEMP TABLE c (b int);",
        "unsupported-statement: statement 1",
    ),
    (
        "CREATE TEMP TABLE c AS SELECT 1;",
        "unsupported-statement: statement 1",
    ),
    (
        "CREATE TEMP VIEW c AS SELECT 1;",
        "unsupported-statement: statement 1",
    ),
    (
        "CREATE TEMP SEQUENCE c CACHE 1;",
        "unsupported-statement: statement 1",
    ),
    (
        "CREATE MATERIALIZED VIEW c AS SELECT 1;",
        "unsupported-statement: statement 1",
    ),
    (
        "REFRESH MATERIALIZED VIEW c;",
        "unsupported-statement: statement 1",
    ),
    (
        "CREATE EVENT TRIGGER t ON ddl_command_end EXECUTE FUNCTION f();",
        "unsupported-statement: statement 1",
    ),
    (
        "CREATE UNLOGGED TABLE c (b int PRIMARY KEY);",
        "table-option: statement 1",
    ),
    (
        "CREATE TABLE c (b int PRIMARY KEY) PARTITION BY RANGE (b);",
        "table-option: statement 1",
    ),
    (
        "CREATE TABLE c (b int PRIMARY KEY) INHERITS (a);",
        "table-option: statement 1",
    ),
    (
        "CREATE TABLE c (b int PRIMARY KEY) WITH (fillfactor = 70);",
        "table-option: statement 1",
    ),
    (
        "CREATE TABLE c (b int PRIMARY KEY) TABLESPACE t;",
        "table-option: statement 1",
    ),
    (
        "CREATE TABLE c (b text COLLATE \"de_DE\" PRIMARY KEY);",
        "table-option: statement 1",
    ),
    (
        "CREATE TABLE c (b int PRIMARY KEY, EXCLUDE USING gist (b WITH =));",
        "table-option: statement 1",
    ),
    (
        "CREATE INDEX ASYNC i ON a USING gin (b);",
        "table-option: statement 1",
    ),
    (
        "CREATE INDEX ASYNC i ON a (b text_pattern_ops);",
        "table-option: statement 1",
    ),
    (
        "CREATE INDEX ASYNC i ON a (b COLLATE \"C\");",
        "table-option: statement 1",
    ),
    (
        "CREATE INDEX ASYNC i ON a (b) WITH (fillfactor = 70);",
        "table-option: statement 1",
    ),
    ("CREATE TABLE c (b int);", "primary-key: statement 1"),
    (
        "CREATE TABLE c (b text[], PRIMARY KEY (id));",
        "column-type: c.b",
    ),
    (
        "CREATE TABLE c (id int PRIMARY KEY, b money);",
        "column-type: c.b",
    ),
    (
        "CREATE TABLE c (id int PRIMARY KEY, b int4range);",
        "column-type: c.b",
    ),
    ("ALTER TABLE a ADD c tsvector;", "column-type: a.c"),
    ("CREATE TABLE c (b jsonb PRIMARY KEY);", "index-type: c.b"),
    (
        "CREATE TABLE c (id int PRIMARY KEY, b bytea, UNIQUE (b));",
        "index-type: c.b",
    ),
    ("CREATE INDEX ASYNC i ON s.a (b, d);", "index-type: a.d"),
    (
        "CREATE TABLE c (id int PRIMARY KEY, b numeric);",
        "numeric-size: c.b",
    ),
    ("ALTER TABLE a ADD c decimal;", "numeric-size: a.c"),
    ("CREATE DOMAIN d AS numeric;", "numeric-size: d"),
    (
        "CREATE TABLE c (id bigserial PRIMARY KEY);",
        "sequence: c.id",
    ),
    (
        "CREATE TABLE c (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY);",
        "sequence: c.id",
    ),
    (
        "CREATE TABLE c (id int GENERATED ALWAYS AS IDENTITY (CACHE 1) PRIMARY KEY);",
        "sequence: c.id",
    ),
    (
        "ALTER TABLE a ALTER n ADD GENERATED ALWAYS AS IDENTITY;",
        "sequence: a.n",
    ),
    ("ALTER TABLE a ALTER n SET CACHE 5;", "sequence: a.n"),
    ("CREATE SEQUENCE q;", "sequence: statement 1"),
    ("CREATE SEQUENCE q CACHE 65535;", "sequence: statement 1"),
    ("CREATE SEQUENCE q AS int CACHE 1;", "sequence: statement 1"),
    ("ALTER SEQUENCE q CACHE 2;", "sequence: statement 1"),
    (
        "CREATE TABEL c (b int);",
        "sql-syntax: `Invalid statement: syntax error at or near \"TABEL\"`",
    ),
    (
        "SELECT 'a;",
        "sql-syntax: `Error scanning: unterminated quoted string at or near \"'a;\"`",
    ),
];

#[test]
fn what_dsql_lacks_or_does_differently_is_found() {
    for &(sql, expected) in BROKEN {
        assert_eq!(broken_after_table("dsql-broken", sql), [expected], "{sql}");
    }
    assert_eq!(
        broken_after_table("dsql-concurrently", "CREATE INDEX CONCURRENTLY i ON a (b);"),
        ["table-option: statement 1", "sync-index: statement 1"]
    );
}

#[test]
fn a_later_migration_sees_the_columns_as_they_are_by_then() {
    let table = "CREATE TABLE a (id uuid PRIMARY KEY, b jsonb);";
    let index = "CREATE INDEX ASYNC i ON c (e);";
    let rename = ["ALTER TABLE a RENAME TO c;", "ALTER TABLE c RENAME b TO e;"];
    let [first, second] = rename;
    assert_eq!(
        broken("schema-rename", &[table, first, second, index]),
        ["index-type: c.e"]
    );
    let replace = ["ALTER TABLE c DROP b;", "ALTER TABLE c ADD e text;"];
    let [drop, add] = replace;
    assert_eq!(
        broken("schema-replace", &[table, first, drop, add, index]),
        Vec::<String>::new()
    );
    let recreate = "CREATE TABLE a (id uuid PRIMARY KEY, b text);";
    assert_eq!(
        broken(
            "schema-drop",
            &[
                table,
                "DROP TABLE a;",
                recreate,
                "CREATE INDEX ASYNC i ON a (b);"
            ]
        ),
        Vec::<String>::new()
    );
}

#[test]
fn sqlite_migrations_are_checked_only_for_cascades() {
    let workspace = Workspace::new("sqlite-cascade", "");
    workspace.write(
        "crates/lib/migrations/sqlite/0001_x.sql",
        "CREATE TABLE a (b INTEGER PRIMARY KEY AUTOINCREMENT, t TEXT DEFAULT (datetime('now'))) \
         STRICT; -- ON DELETE CASCADE\n\
         CREATE TABLE c (d TEXT REFERENCES a ON DELETE SET DEFAULT) WITHOUT ROWID;\n\
         CREATE INDEX i ON a (t);",
    );
    assert_eq!(
        workspace.problems(),
        [
            "crates/lib/migrations/sqlite/0001_x.sql: statement 2 has a foreign key that changes \
             other rows; use NO ACTION or RESTRICT, and change them in code [cascade] \
             https://docs.aws.amazon.com/aurora-dsql/latest/userguide/create-table-syntax-support.html"
        ]
    );
}

#[test]
fn code_that_asks_dsql_for_a_lock_or_isolation_level_it_lacks_is_found() {
    let workspace = Workspace::new(
        "dsql-code",
        "fn f() {
            query.lock(LockType::KeyShare).lock(LockType::Update);
            query.lock(sea_query::LockType::Share);
            query.lock_with_behavior(LockType::NoKeyUpdate, LockBehavior::SkipLocked);
            begin(\"BEGIN ISOLATION LEVEL REPEATABLE READ\");
            begin(\"begin  isolation level\\n serializable\");
        }",
    );
    assert_eq!(
        workspace.items(Rule::RowLock),
        [
            "f:LockBehavior::SkipLocked",
            "f:LockType::NoKeyUpdate",
            "f:LockType::Share"
        ]
    );
    assert_eq!(workspace.items(Rule::IsolationLevel), ["f:SERIALIZABLE"]);
}

#[test]
fn getters_with_a_get_prefix_are_found() {
    let workspace = Workspace::new(
        "getter",
        "pub struct S; impl S {\n\
         pub fn get_name(&self) -> &str { \"\" } fn get_name_mut(&mut self) -> &mut str { f() }\n\
         pub fn get(&self) -> u8 { 0 } pub fn get_ref(&self) -> &u8 { f() }\n\
         pub fn get_mut(&mut self) -> &mut u8 { f() } pub fn get_unchecked(&self) -> u8 { 0 }\n\
         pub fn get_user(&self, name: &str) -> u8 { 0 } pub async fn get_page(&self) -> u8 { 0 }\n\
         pub fn get_ready(&self) {} pub fn get_parts(self) -> u8 { 0 }\n\
         pub fn get_default() -> u8 { 0 } pub fn getaway(&self) -> u8 { 0 } }\n\
         impl Foreign for S { fn get_fixed(&self) -> u8 { 0 } }\n",
    );
    assert_eq!(
        workspace.items(Rule::GetterPrefix),
        ["S::get_name", "S::get_name_mut"]
    );
}

#[test]
fn predicates_that_do_not_answer_with_a_bool_are_found() {
    let workspace = Workspace::new(
        "predicate",
        "pub fn is_open() -> bool { true } pub fn is_valid() -> Result<(), E> { Ok(()) }\n\
         pub fn has_row() -> io::Result<bool> { Ok(true) } fn has_ids() -> usize { 0 }\n\
         pub fn is_later() -> impl Future<Output = bool> { f() } pub fn island() -> u8 { 0 }\n\
         pub struct S; impl S { fn is_set(&self) {} }\n\
         pub trait T { fn has_it(&self) -> Option<bool>; }\n\
         impl T for S { fn has_it(&self) -> Option<bool> { None } }\n",
    );
    assert_eq!(
        workspace.items(Rule::PredicateType),
        ["S::is_set", "T::has_it", "has_ids", "is_valid"]
    );
}

#[test]
fn deref_impls_are_found() {
    let workspace = Workspace::new(
        "deref",
        "pub struct S(String); mod inner { impl std::ops::Deref for S { type Target = str; } }\n\
         impl<T> DerefMut for Guard<T> {} impl AsRef<str> for S {} impl S { fn deref(&self) {} }\n",
    );
    assert_eq!(
        workspace.items(Rule::DerefImpl),
        ["Guard::DerefMut", "inner::S::Deref"]
    );
}

#[test]
fn derivable_bounds_on_types_are_found() {
    let workspace = Workspace::new(
        "bounds",
        "pub struct Bad<T: Clone + Send + fmt::Debug>(T);\n\
         enum Worse<T> where T: serde::Serialize { A(T) }\n\
         pub struct Good<T: ?Sized + Read, U>(U, Box<T>) where U: Iterator;\n\
         #[cfg(test)] struct Fixture<T: Clone>(T); #[cfg(test)] enum Case<T: Clone> { A(T) }\n\
         impl<T: Clone> Good<T, T> {} pub fn copy<T: Clone>(t: &T) {}\n",
    );
    assert_eq!(
        workspace.items(Rule::StructBounds),
        ["Bad(T: Clone)", "Bad(T: Debug)", "Worse(T: Serialize)"]
    );
}

#[test]
fn readers_and_writers_by_reference_are_found() {
    let workspace = Workspace::new(
        "io",
        "pub fn a<R: Read>(from: &mut R) {} pub fn b<W>(n: u8, to: &mut W) where W: io::Write {}\n\
         pub fn c(to: &mut impl Write) {} pub fn d(to: &mut (impl Write + Send)) {}\n\
         pub fn by_value<R: Read>(from: R, to: impl Write) {} fn private(to: &mut impl Write) {}\n\
         pub fn dynamic(to: &mut dyn Write) {} pub fn other<T: Clone>(to: &mut T) {}\n\
         pub fn shared(to: &impl Write) {}\n\
         pub struct S; impl S { pub fn save(&self, to: &mut impl Write) {} }\n\
         impl T for S { fn load(&self, to: &mut impl Write) {} }\n\
         pub trait T { fn load(&self, to: &mut impl Write); }\n",
    );
    assert_eq!(
        workspace.items(Rule::IoByReference),
        [
            "S::save(to)",
            "T::load(to)",
            "a(from)",
            "b(to)",
            "c(to)",
            "d(to)"
        ]
    );
}

#[test]
fn documentation_examples_that_unwrap_are_found() {
    let workspace = Workspace::new(
        "doc-unwrap",
        "//! ```\n//! open().unwrap();\n//! ```\n\
         /// ```rust,no_run\n/// try!(open());\n/// ```\npub fn tagged() {}\n\
         /// Prose may say `.unwrap()`.\n///\n/// ```\n/// # open().unwrap();\n/// open()?;\n\
         /// ```\n/// After it, .unwrap() is prose.\npub fn hidden() {}\n\
         /// ```text\n/// x.unwrap()\n/// ```\n/// ```should_panic\n/// x.unwrap()\n/// ```\n\
         pub fn not_an_example() {}\n\
         pub struct S; impl S {\n/// ```\n/// x.unwrap()\n/// ```\npub fn method(&self) {} }\n\
         pub trait T {\n/// ```\n/// x.unwrap()\n/// ```\nfn required(&self); }\n",
    );
    assert_eq!(
        workspace.items(Rule::DocUnwrap),
        ["S::method", "T::required", "tagged", "the file"]
    );
}

#[test]
fn the_documentation_of_every_kind_of_item_is_read() {
    let mut source =
        String::from("#[deprecated = \"```\\nx.unwrap()\"] fn not_documentation() {}\n");
    for item in [
        "const A: u8 = 0;",
        "enum B {}",
        "fn c() {}",
        "macro_rules! d { () => {} }",
        "mod e {}",
        "static F: u8 = 0;",
        "struct G;",
        "trait H {}",
        "type I = u8;",
        "union J { a: u8 }",
        "#[cfg(test)] fn left_out() {}",
    ] {
        source.push_str("/// ```\n/// x.unwrap()\n/// ```\n");
        source.push_str(item);
        source.push('\n');
    }
    let workspace = Workspace::new("doc-items", &source);
    assert_eq!(
        workspace.items(Rule::DocUnwrap),
        ["A", "B", "F", "G", "H", "I", "J", "c", "d", "e"]
    );
}

#[test]
fn an_enum_that_parses_the_command_line_is_found() {
    let workspace = Workspace::new(
        "cli-enum",
        "#[derive(Debug, clap::Parser)] enum Cli { Read }\n\
         #[derive(Parser)] struct Good; #[derive(Debug, Subcommand)] enum Command { Read }\n",
    );
    assert_eq!(workspace.items(Rule::CliEnum), ["Cli"]);
}

#[test]
fn command_line_names_that_are_not_kebab_case_are_found() {
    let workspace = Workspace::new(
        "cli-case",
        "#[command(name = \"cargo my-tool\", rename_all = \"kebab-case\")] struct Cli {\n\
         #[arg(long = \"dry_run\", value_delimiter = ',')] a: bool,\n\
         #[arg(short, long(\"outDir\"), value_name = \"OUT_DIR\")] b: bool,\n\
         #[arg(long = \"new-name\", alias = \"old_name\")] c: bool,\n\
         #[arg(long, env = \"APP_LIMIT\")] d: bool,\n\
         #[serde(rename = \"E_E\", long = \"E\")] e: bool }\n\
         #[command(rename_all = \"snake_case\")] enum Command {\n\
         #[command(name = \"Read\")] Read { #[clap(long = \"in_file\")] file: bool } }\n",
    );
    assert_eq!(
        workspace.items(Rule::CliCase),
        [
            "Cli:dry_run",
            "Cli:outDir",
            "Command:Read",
            "Command:in_file",
            "Command:snake_case"
        ]
    );
}

#[test]
fn a_reference_quotes_the_page_behind_each_rule() {
    let dsql = include_str!("../../../../docs/dsql.md");
    let api = include_str!("../../../../docs/api-design.md");
    let cli = include_str!("../../../../docs/cli.md");
    for rule in Rule::ALL {
        if let Some(page) = rule.source() {
            let (file, reference) = if page.starts_with(super::DSQL_GUIDE) {
                ("dsql.md", dsql)
            } else if page.starts_with(super::CLI_GUIDE) {
                ("cli.md", cli)
            } else {
                ("api-design.md", api)
            };
            let row = reference
                .lines()
                .find(|line| line.starts_with(&format!("| `{}` |", rule.name())));
            assert!(
                row.is_some_and(|row| row.contains(&page)),
                "docs/{file} has no row for `{}` with {page}",
                rule.name()
            );
        }
    }
}
