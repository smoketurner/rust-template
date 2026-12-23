#![expect(
    clippy::unwrap_used,
    reason = "test code: a failed unwrap is a failed test"
)]

use std::fs;
use std::path::PathBuf;

use super::{Error, Problem, Rule, check, exceptions};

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
        ["Load::load", "Store::save", "inner::deep", "stringly"]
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
            "crates/lib/src/lib.rs: load returns Result<_, String>; return an error enum \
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
