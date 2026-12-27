# Type design

Rules for how types carry meaning. [`api-design.md`](api-design.md) has the rules for the rest of a
crate's API, and [`cli.md`](cli.md) those for command lines.

A value's type should say what the value is, so that the compiler rejects a mix-up. The rules apply
to shipped code; test code may bend them where a test reads better for it.

## What checks each rule

| Rule | Checked by |
|---|---|
| [Enums, not `bool` parameters](#enums-not-bool-parameters) | Clippy: `fn_params_excessive_bools` |
| [One `impl` per type in a module](#one-impl-per-type-in-a-module) | Clippy: `multiple_inherent_impl` |
| [Newtypes for IDs](#newtypes-for-ids) | `cargo xtask conventions`: `bare-id` |
| [Methods, not free functions on a type](#methods-not-free-functions-on-a-type) | `cargo xtask conventions`: `free-fn-on-type` |
| [Error enums in libraries](#error-enums-in-libraries) | `cargo xtask conventions`: `string-error` |
| [Named constants](#named-constants) | `cargo xtask conventions`: `magic-number` |
| [Rules for review](#rules-for-review) | The reviewer |

`make lint` runs Clippy and `make conventions` runs the xtask. CI runs both.

The xtask reads the `src/` of every crate under `crates/`. It leaves out test code: `tests.rs`,
`*_tests.rs` and `fixtures.rs` files, `tests` directories, and items under `#[test]` or
`#[cfg(test)]`. It reads syntax and matches names, so a type alias or a macro can hide a
violation.

## Enums, not `bool` parameters

A `bool` argument says nothing at the call site. An enum names each choice, and `match` finds
every place that has to handle a new one.

```rust
// Before: dsql_token(&host, &region, true)
async fn dsql_token(host: &str, region: &str, admin: bool) -> anyhow::Result<String>

// After: dsql_token(&host, &region, DsqlRole::Admin)
async fn dsql_token(host: &str, region: &str, role: DsqlRole) -> anyhow::Result<String>
```

`max-fn-params-bools = 0` in `.clippy.toml` sets the limit.

## One `impl` per type in a module

A type's methods are in one inherent `impl` in each module, so a reader finds them together.
Trait impls, and impls with different generic arguments or bounds, are separate.

Clippy also reports a second block under `#[cfg(...)]`. Where the split is on purpose, say so:

```rust
#[cfg(unix)]
#[expect(clippy::multiple_inherent_impl, reason = "the Unix-only methods")]
impl Listener { /* ... */ }
```

## Newtypes for IDs

An ID is a newtype with a private field, so a note's ID cannot be passed where a user's is
wanted.

```rust
// Before: the arguments can be swapped, and it still compiles.
pub async fn share(&self, note_id: Uuid, user_id: Uuid) -> Result<(), StoreError>

// After
pub async fn share(&self, note: NoteId, user: UserId) -> Result<(), StoreError>

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NoteId(Uuid);

impl NoteId {
    /// A new, time-ordered ID.
    pub fn generate() -> Self { Self(Uuid::now_v7()) }

    /// The ID a stored value holds.
    pub const fn from_uuid(id: Uuid) -> Self { Self(id) }
}
```

`bare-id` reports a visible struct field, or a parameter of a visible function, when both of
these hold:

- Its name is `id`, `index`, `slot` or `revision`, or ends in `_id`, `_index` or `_slot`.
- Its type is a raw integer or `Uuid`, or an `Option` of one.

A one-parameter function returning `Self` on a one-field tuple struct is the newtype's
constructor, and may take the raw value.

## Methods, not free functions on a type

A function whose work is reading one type's data is a method on that type. It is then documented
beside the type, and every crate that has the type can use it.

```rust
// Before
fn is_expired(session: &Session, now: Timestamp) -> bool

// After
impl Session {
    fn is_expired(&self, now: Timestamp) -> bool
}
```

`free-fn-on-type` reports a free function when either of these holds for a struct, enum or union
its own crate defines:

- The first parameter is that type, by value or by reference.
- A later parameter is a reference to that type. A later one by value is a mode, and is allowed.

A type from another crate takes no method, so it is not reported.

## Error enums in libraries

A library returns an error enum (`thiserror`), not a `String`. A caller cannot match on a
sentence, and the variants list what can go wrong.

```rust
// Before
pub fn parse(text: &str) -> Result<Config, String>

// After
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0} is not set")]
    Missing(&'static str),
    #[error("{0} is not a valid port")]
    Port(String),
}

pub fn parse(text: &str) -> Result<Config, ConfigError>
```

`string-error` reports a function whose error is a `String`, a `&str` or a `Box<dyn Error>`. A
binary may turn an error into
text for a person to read, so `src/main.rs`, `src/bin/` and crates with no `src/lib.rs` are not
checked.

## Named constants

A number in a function body, other than 0, 1 and 2, is a named `const`. The name says what the
value means, and every use changes with it.

```rust
// Before
.layer(TimeoutLayer::new(Duration::from_secs(30)))

// After
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

.layer(TimeoutLayer::new(REQUEST_TIMEOUT))
```

`magic-number` reports each value once per function. It does not read constants, statics, types
(`[u8; 16]`), patterns or macro arguments. An index (`x[3]`) and an array's repeat length
(`[0; 16]`) are expressions, so it does read those.

Name the constant for its meaning, not its value: `MAX_CONNECTIONS`, not `TEN`.

## Rules for review

No tool checks these. They are on the review checklist in
[`code-standards.md`](../.claude/rules/code-standards.md):

- **No single-use one-line helpers.** Inline a one-line function with one caller, unless its name
  says something the expression does not.
- **Generics and traits, not duplicated code.** Code that differs only in a type is written once.
- **What the checks miss.** Examples are several `bool` fields that encode one state, and an ID
  held as a `String`.

## Exceptions

Fix a finding in the change that introduces it. Where the code is right as it is, there are two
ways to say so:

- **Clippy:** `#[expect(clippy::..., reason = "...")]` on the item.
- **`cargo xtask conventions`:** a line in `conventions-exceptions.tsv` at the workspace root.

A line in that file has four fields separated by tabs: the rule, the file, the item as the check
prints it, and the reason. Lines starting with `#` are comments. For example:

```text
magic-number	crates/app-server/src/hash.rs	fnv1a:16777619	the FNV prime, named by its function
```

The rules for migrations (`migrations.md`) take exceptions the same way. The item is what the
failure names: a statement of the file, such as `statement 1`, or a column, such as `notes.body`.

The check fails on a line with no reason, and on a line whose violation is gone. The template
ships no such file, because it has no exceptions.
