//! Reading a crate's items for violations.

mod api;
mod cli;

use std::collections::BTreeSet;
use std::mem;

use syn::visit::Visit;
use syn::{
    Block, ExprLit, ExprPath, Fields, FnArg, GenericArgument, Ident, ImplItem, Item, ItemImpl,
    ItemStruct, Lit, Pat, PathArguments, ReturnType, Signature, TraitItem, Type, TypeParamBound,
    TypePath, UseTree, Visibility,
};

use super::source::{Crate, Target, is_test};
use super::{Rule, Violation};

/// Who can see an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    /// `pub`, `pub(crate)` or `pub(super)`: seen outside its module.
    Shared,
    /// No visibility: its module's own.
    Private,
}

impl From<&Visibility> for Reach {
    fn from(visibility: &Visibility) -> Self {
        match visibility {
            Visibility::Inherited => Self::Private,
            Visibility::Public(_) | Visibility::Restricted(_) => Self::Shared,
        }
    }
}

/// A walk over one file's items.
pub(super) struct Scan<'a> {
    krate: &'a Crate,
    file: &'a str,
    target: Target,
    /// The names the module being read imports from other crates. They shadow a type of this
    /// crate with the same name.
    foreign: BTreeSet<String>,
    out: &'a mut BTreeSet<Violation>,
}

impl<'a> Scan<'a> {
    /// Adds every violation in `krate` to `out`.
    pub(super) fn run(krate: &'a Crate, out: &'a mut BTreeSet<Violation>) {
        for file in &krate.files {
            let mut scan = Scan {
                krate,
                file: &file.path,
                target: file.target,
                foreign: foreign_imports(&file.items),
                out: &mut *out,
            };
            scan.docs(&file.attrs, "the file");
            scan.items(&file.items, "");
        }
    }

    /// Reads `items`, whose names start with `prefix`.
    fn items(&mut self, items: &[Item], prefix: &str) {
        for item in items {
            self.item_docs(item, prefix);
            match item {
                Item::Fn(f) if !is_test(&f.attrs) => {
                    let name = format!("{prefix}{}", f.sig.ident);
                    if Reach::from(&f.vis) == Reach::Shared {
                        self.id_parameters(&f.sig, &name);
                        self.io_parameters(&f.sig, &name);
                    }
                    self.string_error(&f.sig, &name);
                    self.predicate(&f.sig, &name);
                    self.free_function(&f.sig, &name);
                    self.body(&f.block, &name);
                }
                Item::Struct(s) if !is_test(&s.attrs) => {
                    let name = format!("{prefix}{}", s.ident);
                    self.id_fields(s, prefix);
                    self.bounds(&s.generics, &name);
                    self.cli_struct(s, &name);
                }
                Item::Enum(e) if !is_test(&e.attrs) => {
                    let name = format!("{prefix}{}", e.ident);
                    self.bounds(&e.generics, &name);
                    self.cli_enum(e, &name);
                }
                Item::Mod(m) if !is_test(&m.attrs) => {
                    if let Some((_, inner)) = &m.content {
                        // A module sees its own imports, not its parent's.
                        let outer = mem::replace(&mut self.foreign, foreign_imports(inner));
                        self.items(inner, &format!("{prefix}{}::", m.ident));
                        self.foreign = outer;
                    }
                }
                Item::Impl(i) if !is_test(&i.attrs) => self.implementation(i, prefix),
                Item::Trait(t) if !is_test(&t.attrs) => {
                    for inner in &t.items {
                        if let TraitItem::Fn(f) = inner {
                            let name = format!("{prefix}{}::{}", t.ident, f.sig.ident);
                            if Reach::from(&t.vis) == Reach::Shared {
                                self.id_parameters(&f.sig, &name);
                                self.io_parameters(&f.sig, &name);
                            }
                            self.docs(&f.attrs, &name);
                            self.string_error(&f.sig, &name);
                            self.predicate(&f.sig, &name);
                            if let Some(block) = &f.default {
                                self.body(block, &name);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Reads an `impl` block. A trait impl's signatures are the trait's, checked where the trait
    /// is declared, so only its bodies are read.
    fn implementation(&mut self, block: &ItemImpl, prefix: &str) {
        let owner = type_name(&block.self_ty);
        self.deref(block, &format!("{prefix}{owner}"));
        let is_newtype = self.krate.newtypes.contains(&owner);
        for item in &block.items {
            let ImplItem::Fn(f) = item else { continue };
            if is_test(&f.attrs) {
                continue;
            }
            let name = format!("{prefix}{owner}::{}", f.sig.ident);
            self.docs(&f.attrs, &name);
            if block.trait_.is_none() {
                // A newtype's constructor is where the raw value comes in.
                let constructs = is_newtype && f.sig.inputs.len() == 1 && returns_self(&f.sig);
                if Reach::from(&f.vis) == Reach::Shared {
                    if !constructs {
                        self.id_parameters(&f.sig, &name);
                    }
                    self.io_parameters(&f.sig, &name);
                }
                self.string_error(&f.sig, &name);
                self.getter(&f.sig, &name);
                self.predicate(&f.sig, &name);
            }
            self.body(&f.block, &name);
        }
    }

    /// [`Rule::BareId`] for a struct's fields.
    fn id_fields(&mut self, item: &ItemStruct, prefix: &str) {
        let Fields::Named(fields) = &item.fields else {
            return;
        };
        for field in &fields.named {
            if let Some(name) = &field.ident
                && Reach::from(&field.vis) == Reach::Shared
                && names_an_id(&name.to_string())
                && is_raw_id(&field.ty)
            {
                self.push(Rule::BareId, format!("{prefix}{}.{name}", item.ident));
            }
        }
    }

    /// [`Rule::BareId`] for a function's parameters.
    fn id_parameters(&mut self, sig: &Signature, name: &str) {
        for input in &sig.inputs {
            if let FnArg::Typed(typed) = input
                && let Pat::Ident(parameter) = &*typed.pat
                && names_an_id(&parameter.ident.to_string())
                && is_raw_id(&typed.ty)
            {
                self.push(Rule::BareId, format!("{name}({})", parameter.ident));
            }
        }
    }

    /// [`Rule::StringError`].
    fn string_error(&mut self, sig: &Signature, name: &str) {
        if self.target == Target::Library
            && let ReturnType::Type(_, ty) = &sig.output
            && has_untyped_error(ty)
        {
            self.push(Rule::StringError, name.to_owned());
        }
    }

    /// [`Rule::FreeFnOnType`]: the function's first parameter is one of the crate's types, by
    /// value or by reference, or a later one is a reference to one. A later one by value is a
    /// mode, such as an enum's variant, and does not make the function the type's.
    fn free_function(&mut self, sig: &Signature, name: &str) {
        let on_type = sig.inputs.iter().enumerate().any(|(place, input)| {
            let FnArg::Typed(parameter) = input else {
                return false;
            };
            match &*parameter.ty {
                Type::Reference(reference) => self.is_local(&reference.elem),
                ty => place == 0 && self.is_local(ty),
            }
        });
        if on_type {
            self.push(Rule::FreeFnOnType, name.to_owned());
        }
    }

    /// Whether `ty`, behind any references, is a type this crate defines.
    fn is_local(&self, ty: &Type) -> bool {
        let path = match ty {
            Type::Reference(reference) => return self.is_local(&reference.elem),
            Type::Path(TypePath {
                qself: None, path, ..
            }) => path,
            _ => return false,
        };
        let (Some(first), Some(last)) = (path.segments.first(), path.segments.last()) else {
            return false;
        };
        let start = first.ident.to_string();
        let from_another_crate = self.foreign.contains(&start)
            || (path.segments.len() > 1
                && !self.krate.modules.contains(&start)
                && !matches!(start.as_str(), "crate" | "self" | "super"));
        !from_another_crate && self.krate.types.contains(&last.ident.to_string())
    }

    /// The rules for what is in the body of `name`, once for each value.
    fn body(&mut self, block: &Block, name: &str) {
        let mut body = Body::default();
        body.visit_block(block);
        for (rule, value) in body.found {
            self.push(rule, format!("{name}:{value}"));
        }
    }

    fn push(&mut self, rule: Rule, item: String) {
        self.out.insert(Violation {
            rule,
            file: self.file.to_owned(),
            item,
        });
    }
}

/// The names of `sea-query`'s row locks that Aurora DSQL does not have. It has `Update` and
/// `KeyShare`, and never waits for a lock.
const UNSUPPORTED_LOCKS: [(&str, &str); 4] = [
    ("LockType", "Share"),
    ("LockType", "NoKeyUpdate"),
    ("LockBehavior", "Nowait"),
    ("LockBehavior", "SkipLocked"),
];

/// What the rules find in a body: a magic number in base 10 with no suffix, or a row lock or
/// isolation level by name. Types, patterns, nested items (so constants too) and macro arguments
/// are not read.
#[derive(Default)]
struct Body {
    found: BTreeSet<(Rule, String)>,
}

impl<'ast> Visit<'ast> for Body {
    fn visit_expr_lit(&mut self, i: &'ast ExprLit) {
        let value = match &i.lit {
            Lit::Int(int) => int.base10_digits(),
            Lit::Float(float) => float.base10_digits(),
            Lit::Str(sql) => {
                let level = other_isolation_level(&sql.value());
                self.found
                    .extend(level.map(|level| (Rule::IsolationLevel, level)));
                return;
            }
            _ => return,
        };
        if !matches!(value, "0" | "1" | "2" | "0.0" | "1.0" | "2.0") {
            self.found.insert((Rule::MagicNumber, value.to_owned()));
        }
    }

    fn visit_expr_path(&mut self, i: &'ast ExprPath) {
        let mut names = i.path.segments.iter().rev().map(|segment| &segment.ident);
        if let (Some(variant), Some(owner)) = (names.next(), names.next())
            && UNSUPPORTED_LOCKS
                .iter()
                .any(|(lock, name)| owner == lock && variant == name)
        {
            self.found
                .insert((Rule::RowLock, format!("{owner}::{variant}")));
        }
    }

    fn visit_type(&mut self, _: &'ast Type) {}

    fn visit_item(&mut self, _: &'ast Item) {}

    fn visit_pat(&mut self, _: &'ast Pat) {}
}

/// The first isolation level in `sql` that is not `REPEATABLE READ`.
fn other_isolation_level(sql: &str) -> Option<String> {
    ["SERIALIZABLE", "READ COMMITTED", "READ UNCOMMITTED"]
        .into_iter()
        .find(|level| {
            let words: Vec<String> = sql.split_whitespace().map(str::to_uppercase).collect();
            words
                .join(" ")
                .contains(&format!("ISOLATION LEVEL {level}"))
        })
        .map(str::to_owned)
}

/// The names a module's `use` items bring in from other crates: those whose path does not start
/// at `crate`, `self` or `super`.
fn foreign_imports(items: &[Item]) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for item in items {
        if let Item::Use(item) = item {
            let own = matches!(&item.tree, UseTree::Path(path)
                if matches!(path.ident.to_string().as_str(), "crate" | "self" | "super"));
            if !own {
                imported_names(&item.tree, None, &mut names);
            }
        }
    }
    names
}

/// Adds the names `tree` brings into scope to `names`. `parent` is the module it is under, which
/// is what a `self` in a group names.
fn imported_names(tree: &UseTree, parent: Option<&Ident>, names: &mut BTreeSet<String>) {
    match tree {
        UseTree::Path(path) => imported_names(&path.tree, Some(&path.ident), names),
        UseTree::Name(name) if name.ident == "self" => names.extend(parent.map(Ident::to_string)),
        UseTree::Name(name) => {
            names.insert(name.ident.to_string());
        }
        UseTree::Rename(rename) => {
            names.insert(rename.rename.to_string());
        }
        UseTree::Group(group) => {
            for tree in &group.items {
                imported_names(tree, parent, names);
            }
        }
        UseTree::Glob(_) => {}
    }
}

/// Whether `name` names an ID or a counted place.
fn names_an_id(name: &str) -> bool {
    matches!(name, "id" | "index" | "slot" | "revision")
        || ["_id", "_index", "_slot"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
}

/// Whether `ty` is a raw integer or a `Uuid`, or an `Option` of one.
fn is_raw_id(ty: &Type) -> bool {
    const RAW: [&str; 13] = [
        "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize",
        "Uuid",
    ];
    let name = type_name(ty);
    if name == "Option" {
        return type_arguments(ty).first().is_some_and(|ty| is_raw_id(ty));
    }
    matches!(ty, Type::Path(_)) && RAW.contains(&name.as_str())
}

/// Whether `ty` is a `Result` whose error is a `String`, a `&str` or a `Box<dyn Error>`.
fn has_untyped_error(ty: &Type) -> bool {
    type_name(ty) == "Result"
        && type_arguments(ty).get(1).is_some_and(|error| match error {
            Type::Reference(reference) => type_name(&reference.elem) == "str",
            Type::Path(_) if type_name(error) == "Box" => {
                matches!(type_arguments(error).first(), Some(Type::TraitObject(object))
                    if object.bounds.iter().any(|bound| bound_name(bound) == "Error"))
            }
            Type::Path(_) => type_name(error) == "String",
            _ => false,
        })
}

/// The last name of a trait bound's path; empty for a bound that is not a trait.
fn bound_name(bound: &TypeParamBound) -> String {
    let TypeParamBound::Trait(bound) = bound else {
        return String::new();
    };
    let last = bound.path.segments.last();
    last.map_or_else(String::new, |segment| segment.ident.to_string())
}

/// Whether a function returns `Self`.
fn returns_self(sig: &Signature) -> bool {
    matches!(&sig.output, ReturnType::Type(_, ty)
        if matches!(&**ty, Type::Path(path) if path.path.is_ident("Self")))
}

/// The last name of a type's path, behind any references; `_` for a type with no path.
fn type_name(ty: &Type) -> String {
    match ty {
        Type::Reference(reference) => type_name(&reference.elem),
        Type::Path(path) => path
            .path
            .segments
            .last()
            .map_or_else(String::new, |segment| segment.ident.to_string()),
        _ => "_".to_owned(),
    }
}

/// The type arguments of a type's path.
fn type_arguments(ty: &Type) -> Vec<&Type> {
    let Type::Path(path) = ty else {
        return Vec::new();
    };
    let Some(PathArguments::AngleBracketed(arguments)) =
        path.path.segments.last().map(|segment| &segment.arguments)
    else {
        return Vec::new();
    };
    arguments
        .args
        .iter()
        .filter_map(|argument| match argument {
            GenericArgument::Type(ty) => Some(ty),
            _ => None,
        })
        .collect()
}
