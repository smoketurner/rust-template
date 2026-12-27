# API design

Rules for what a crate offers its callers, from the
[Rust API Guidelines](https://rust-lang.github.io/api-guidelines/checklist.html) and
[Elegant Library APIs in Rust](https://deterministic.space/elegant-apis-in-rust.html). The article
is from 2016 and says that the guidelines include its advice; the rules here follow the guidelines
where the two differ. [`type-design.md`](type-design.md) has the rules for types, and
[`cli.md`](cli.md) those for command lines.

A lint checks a guideline where one exists, `cargo xtask conventions` where syntax is enough to
tell, and the reviewer the rest.

## Rules `cargo xtask conventions` checks

Each failure prints the page behind it. Last checked against these pages on **2026-12-26**.

| Rule | Rejects | Page | What the page says |
|---|---|---|---|
| `getter-prefix` | A method `get_x(&self)` that returns something. `get`, `get_ref`, `get_mut`, `get_unchecked…`, a method with another parameter and an `async` one are allowed | [C-GETTER](https://rust-lang.github.io/api-guidelines/naming.html#c-getter) | "With a few exceptions, the `get_` prefix is not used for getters in Rust code." |
| `predicate-type` | A function `is_x` or `has_x` that returns neither `bool` nor `Result<bool, _>` | [method names](https://deterministic.space/elegant-apis-in-rust.html#more-method-name-conventions) | "Should probably return a `bool`" |
| `deref-impl` | An impl of `Deref` or `DerefMut` | [C-DEREF](https://rust-lang.github.io/api-guidelines/predictability.html#c-deref) | "the traits should be used only for that purpose", which is smart pointers |
| `struct-bounds` | A bound on a struct or enum that is `Clone`, `PartialEq`, `PartialOrd`, `Debug`, `Display`, `Default`, `Error`, `Serialize`, `Deserialize` or `DeserializeOwned` | [C-STRUCT-BOUNDS](https://rust-lang.github.io/api-guidelines/future-proofing.html#c-struct-bounds) | "The following traits should never be used in bounds on data structures" |
| `io-by-reference` | A visible function that takes `&mut R` or `&mut impl …`, where the type is `Read` or `Write` | [C-RW-VALUE](https://rust-lang.github.io/api-guidelines/interoperability.html#c-rw-value) | "any function that accepts `R: Read` or `W: Write` generic parameters by value can be called with a mut reference if necessary" |
| `doc-unwrap` | A documentation example with `.unwrap()` or `try!` on a line that rustdoc shows. `should_panic` examples are allowed | [C-QUESTION-MARK](https://rust-lang.github.io/api-guidelines/documentation.html#c-question-mark) | "Unwrapping an error should be a conscious decision that the user needs to make." |

```rust
// Before
pub struct Cache<T: Clone> { /* ... */ }

impl<T: Clone> Cache<T> {
    pub fn get_limit(&self) -> usize
    pub fn is_fresh(&self) -> Result<(), CacheError>
    pub fn save<W: Write>(&self, to: &mut W) -> io::Result<()>
}

// After
pub struct Cache<T> { /* ... */ }

impl<T: Clone> Cache<T> {
    pub fn limit(&self) -> usize
    pub fn check_fresh(&self) -> Result<(), CacheError>
    /// Writes every entry. Pass `&mut writer` to keep the writer.
    pub fn save<W: Write>(&self, to: W) -> io::Result<()>
}
```

Where the code is right as it is, list it in `conventions-exceptions.tsv`
([Exceptions](type-design.md#exceptions)). Two cases to expect:

- A smart pointer of your own needs `Deref`.
- A type whose `Drop` impl, or a field through an associated type, needs a bound that
  `struct-bounds` reports. The guideline has the same exceptions.

`doc-unwrap` reads the documentation of files, items and methods. It does not read that of fields,
enum variants or `impl` blocks.

## Every guideline, and what checks it

"Clippy" is a lint that is on by default or in `pedantic`, unless `Cargo.toml` is named.

| Guideline | Checked by |
|---|---|
| C-CASE | rustc: `non_camel_case_types`, `non_snake_case`, `non_upper_case_globals`; Clippy: `upper_case_acronyms` |
| C-CONV | Clippy: `wrong_self_convention`. The reviewer: whether the cost fits the prefix |
| C-GETTER | xtask: `getter-prefix` |
| C-ITER | Clippy: `iter_not_returning_iterator`, `iter_without_into_iter`, `into_iter_without_iter` |
| C-ITER-TY, C-WORD-ORDER | The reviewer |
| C-FEATURE | Clippy: `redundant_feature_names`, `negative_feature_names` (`Cargo.toml`) |
| C-COMMON-TRAITS | rustc: `missing_debug_implementations` (`Cargo.toml`); Clippy: `new_without_default`, `derive_partial_eq_without_eq` (`Cargo.toml`). The reviewer: the others |
| C-CONV-TRAITS | Clippy: `from_over_into`, `should_implement_trait`. The reviewer: a missing impl |
| C-COLLECT, C-SERDE, C-SEND-SYNC, C-NUM-FMT | The reviewer |
| C-GOOD-ERR | xtask: `string-error`; Clippy: `result_unit_err`. The reviewer: the message's wording |
| C-RW-VALUE | xtask: `io-by-reference` |
| C-EVOCATIVE, C-MACRO-ATTR, C-ANYWHERE, C-MACRO-VIS, C-MACRO-TY | The reviewer |
| C-CRATE-DOC | rustc: `missing_docs` (`Cargo.toml`). The reviewer: whether they are thorough |
| C-EXAMPLE | The reviewer. The guideline "should be applied within reason" |
| C-QUESTION-MARK | xtask: `doc-unwrap` |
| C-FAILURE | Clippy: `missing_errors_doc`, `missing_panics_doc`, `missing_safety_doc` |
| C-LINK | rustdoc: `all` (`Cargo.toml`), for links that do not resolve. The reviewer: missing links |
| C-HIDDEN | rustc: `unreachable_pub` (`Cargo.toml`). The reviewer: impls to hide |
| C-SMART-PTR, C-CONV-SPECIFIC, C-OVERLOAD | The reviewer |
| C-METHOD | xtask: `free-fn-on-type` |
| C-NO-OUT | The reviewer |
| C-DEREF | xtask: `deref-impl` |
| C-CTOR | Clippy: `new_ret_no_self`, `new_without_default` |
| C-INTERMEDIATE, C-OBJECT | The reviewer |
| C-CALLER-CONTROL | Clippy: `needless_pass_by_value`, for a value taken and not used up. The reviewer: a borrow that is then cloned |
| C-GENERIC | Clippy: `ptr_arg`, `ref_option`. The reviewer: `AsRef`, `Into` and `IntoIterator` parameters |
| C-NEWTYPE | xtask: `bare-id`. The reviewer: values that are not IDs |
| C-CUSTOM-TYPE | Clippy: `fn_params_excessive_bools`, `struct_excessive_bools`. The reviewer: an `Option` parameter whose `None` does not say what it means |
| C-BITFLAG | The reviewer |
| C-BUILDER | Clippy: `too_many_arguments`. The reviewer: whether a builder is clearer |
| C-VALIDATE | The reviewer |
| C-DTOR-FAIL, C-DTOR-BLOCK | Clippy: the panic lints of `Cargo.toml`. The reviewer: errors and blocking |
| C-DEBUG, C-DEBUG-NONEMPTY | rustc: `missing_debug_implementations` (`Cargo.toml`); Clippy: `missing_fields_in_debug` |
| C-SEALED, C-STRUCT-PRIVATE, C-NEWTYPE-HIDE | The reviewer |
| C-STRUCT-BOUNDS | xtask: `struct-bounds` |
| C-PERMISSIVE | `cargo deny check` |
| C-METADATA, C-RELNOTES, C-STABLE | Nothing. They are for published crates, and `publish = false` here |

`missing_docs` and `missing_debug_implementations` read only what a crate exports, so application
code that is `pub(crate)` or private is not affected. Each file in `tests/` is a
crate of its own, so `missing_docs` wants a `//!` line at its top and documentation on any `pub`
item in it. A type that holds a secret implements
`Debug` by hand and leaves the secret out.

## From the article

The article's other advice, where the guidelines do not already cover it:

- **No strings for a closed set of values.** Take an enum, and implement `FromStr` for input that
  arrives as text.
- **Alias a type you repeat**, such as `Result<T>` with the crate's error, and export the alias
  where the type is in the public API.
- **Take `impl IntoIterator`** where a slice would make the caller allocate, and a closure where a
  value is costly and may not be used.
- **Encode states as types** where a call in the wrong state is a bug: a method consumes one state
  and returns the next.
- **Keep generic functions thin.** One that is large and much used calls a private function that is
  not generic, so the compiler builds the body once.

These are for review; no tool checks them.

## From the RFCs

What the RFCs behind the guidelines add, for review. Last checked on **2026-12-27**. Parts that
later practice replaced, such as the `_move` suffix and links to `.html` pages, are left out.

- **`_mut` is a suffix, and the last one**: `get_unchecked_mut`. It moves only where it is part of
  a type's name, as in `as_mut_slice`.
  ([RFC 199](https://github.com/rust-lang/rfcs/blob/master/text/0199-ownership-variants.md),
  [RFC 344](https://github.com/rust-lang/rfcs/blob/master/text/0344-conventions-galore.md))
- **`iter` is for the one obvious sequence** in a container. Name any other for what it yields, such
  as `keys` or `bytes`. (RFC 344)
- **The setter of `foo` is `set_foo`.** Builder methods are not setters. (RFC 344)
- **Name a trait with a verb or a noun**, not a suffix such as `able`: `Encode`, not `Encodable`.
  Give an associated type a word (`Item`), not a letter. (RFC 344)
- **An `into_` method does not panic.**
  ([RFC 430](https://github.com/rust-lang/rfcs/blob/master/text/0430-finalizing-naming-conventions.md))
- **An extension trait is `FooExt`**, where `Foo` is the type or trait it extends. Prefer a default
  method on a trait you own.
  ([RFC 445](https://github.com/rust-lang/rfcs/blob/master/text/0445-extension-trait-conventions.md))
- **Documentation starts with one short sentence in the third person**: "Returns", not "Return". The
  heading is `# Examples`, even for one. A type documents itself fully; its module gives the
  overview.
  ([RFC 1574](https://github.com/rust-lang/rfcs/blob/master/text/1574-more-api-documentation-conventions.md))
- **A crate's front page** says what the crate is for, shows a first example, then describes each
  main capability. This is from a proposal that was closed without being accepted, which the
  guidelines still link to. ([RFC 1687](https://github.com/rust-lang/rfcs/pull/1687))
