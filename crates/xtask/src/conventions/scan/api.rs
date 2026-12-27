//! The rules of `docs/api-design.md`.

use syn::{
    Attribute, Expr, ExprLit, FnArg, Generics, Item, ItemImpl, Lit, Meta, ReceiverKind, ReturnType,
    Signature, Type, TypeParamBound, WherePredicate,
};

use super::{Scan, bound_name, is_test, type_arguments, type_name};
use crate::conventions::Rule;

/// The traits that C-STRUCT-BOUNDS says "should never be used in bounds on data structures".
const DERIVABLE: [&str; 10] = [
    "Clone",
    "PartialEq",
    "PartialOrd",
    "Debug",
    "Display",
    "Default",
    "Error",
    "Serialize",
    "Deserialize",
    "DeserializeOwned",
];

/// The tags a code block of Rust may have. One that is meant to panic is left out.
const RUST_TAGS: [&str; 6] = [
    "rust",
    "no_run",
    "ignore",
    "compile_fail",
    "standalone_crate",
    "test_harness",
];

impl Scan<'_> {
    /// [`Rule::GetterPrefix`]: `get_x(&self)` that returns something. With an argument it is a
    /// lookup, and with `async` it does work, so neither is a getter.
    pub(super) fn getter(&mut self, sig: &Signature, name: &str) {
        let method = sig.ident.to_string();
        let is_conventional =
            matches!(method.as_str(), "get_ref" | "get_mut") || method.starts_with("get_unchecked");
        let borrows_self = matches!(sig.inputs.first(), Some(FnArg::Receiver(receiver))
            if matches!(receiver.kind, ReceiverKind::Reference(..)));
        if method.starts_with("get_")
            && !is_conventional
            && borrows_self
            && sig.inputs.len() == 1
            && sig.asyncness.is_none()
            && matches!(sig.output, ReturnType::Type(..))
        {
            self.push(Rule::GetterPrefix, name.to_owned());
        }
    }

    /// [`Rule::PredicateType`]. An `impl Future` is not read.
    pub(super) fn predicate(&mut self, sig: &Signature, name: &str) {
        let function = sig.ident.to_string();
        if !(function.starts_with("is_") || function.starts_with("has_")) {
            return;
        }
        let answers = match &sig.output {
            ReturnType::Default => false,
            ReturnType::Type(_, ty) => match &**ty {
                Type::ImplTrait(_) => true,
                ty if type_name(ty) == "Result" => type_arguments(ty)
                    .first()
                    .is_some_and(|ok| type_name(ok) == "bool"),
                ty => type_name(ty) == "bool",
            },
        };
        if !answers {
            self.push(Rule::PredicateType, name.to_owned());
        }
    }

    /// [`Rule::DerefImpl`]. Only a crate's own type can have the impl, so `owner` is one.
    pub(super) fn deref(&mut self, block: &ItemImpl, owner: &str) {
        let implemented = block.trait_.as_ref().and_then(|(path, _)| {
            let name = path.segments.last()?.ident.to_string();
            matches!(name.as_str(), "Deref" | "DerefMut").then_some(name)
        });
        if let Some(name) = implemented {
            self.push(Rule::DerefImpl, format!("{owner}::{name}"));
        }
    }

    /// [`Rule::StructBounds`], for the generics of the struct or enum `name`.
    pub(super) fn bounds(&mut self, generics: &Generics, name: &str) {
        for (parameter, bound) in trait_bounds(generics) {
            let bound = bound_name(bound);
            if DERIVABLE.contains(&bound.as_str()) {
                self.push(Rule::StructBounds, format!("{name}({parameter}: {bound})"));
            }
        }
    }

    /// [`Rule::IoByReference`].
    pub(super) fn io_parameters(&mut self, sig: &Signature, name: &str) {
        let is_io = |bound: &TypeParamBound| matches!(&*bound_name(bound), "Read" | "Write");
        let generic: Vec<String> = trait_bounds(&sig.generics)
            .into_iter()
            .filter(|(_, bound)| is_io(bound))
            .map(|(parameter, _)| parameter)
            .collect();
        for input in &sig.inputs {
            let FnArg::Typed(parameter) = input else {
                continue;
            };
            let Type::Reference(reference) = &*parameter.ty else {
                continue;
            };
            let target = match &*reference.elem {
                Type::Paren(inner) => &*inner.elem,
                ty => ty,
            };
            let takes_io = match target {
                Type::ImplTrait(ty) => ty.bounds.iter().any(is_io),
                Type::Path(_) => generic.contains(&type_name(target)),
                _ => false,
            };
            if reference.mutability.is_some() && takes_io {
                let place = match &*parameter.pat {
                    syn::Pat::Ident(pattern) => pattern.ident.to_string(),
                    _ => "_".to_owned(),
                };
                self.push(Rule::IoByReference, format!("{name}({place})"));
            }
        }
    }

    /// [`Rule::DocUnwrap`] for an item of a module. A method's documentation is read with it.
    pub(super) fn item_docs(&mut self, item: &Item, prefix: &str) {
        let (attrs, ident) = match item {
            Item::Const(item) => (&item.attrs, &item.ident),
            Item::Enum(item) => (&item.attrs, &item.ident),
            Item::Fn(item) => (&item.attrs, &item.sig.ident),
            Item::Macro(item) => match &item.ident {
                Some(ident) => (&item.attrs, ident),
                None => return,
            },
            Item::Mod(item) => (&item.attrs, &item.ident),
            Item::Static(item) => (&item.attrs, &item.ident),
            Item::Struct(item) => (&item.attrs, &item.ident),
            Item::Trait(item) => (&item.attrs, &item.ident),
            Item::Type(item) => (&item.attrs, &item.ident),
            Item::Union(item) => (&item.attrs, &item.ident),
            _ => return,
        };
        if !is_test(attrs) {
            self.docs(attrs, &format!("{prefix}{ident}"));
        }
    }

    /// [`Rule::DocUnwrap`] for the documentation in `attrs`.
    pub(super) fn docs(&mut self, attrs: &[Attribute], name: &str) {
        let text: Vec<String> = attrs.iter().filter_map(doc_text).collect();
        if has_unwrapping_example(&text.join("\n")) {
            self.push(Rule::DocUnwrap, name.to_owned());
        }
    }
}

/// Each bound of `generics` with the name of the type it is on, inline and in the `where` clause.
fn trait_bounds(generics: &Generics) -> Vec<(String, &TypeParamBound)> {
    let mut found = Vec::new();
    for parameter in generics.type_params() {
        let name = parameter.ident.to_string();
        found.extend(parameter.bounds.iter().map(|bound| (name.clone(), bound)));
    }
    let clauses = generics.where_clause.iter();
    for predicate in clauses.flat_map(|clause| &clause.predicates) {
        if let WherePredicate::Type(predicate) = predicate {
            let name = type_name(&predicate.bounded_ty);
            found.extend(predicate.bounds.iter().map(|bound| (name.clone(), bound)));
        }
    }
    found
}

/// The text of a `#[doc = "..."]`, which is what a documentation comment is.
fn doc_text(attr: &Attribute) -> Option<String> {
    match &attr.meta {
        Meta::NameValue(meta) if meta.path.is_ident("doc") => match &meta.value {
            Expr::Lit(ExprLit {
                lit: Lit::Str(text),
                ..
            }) => Some(text.value()),
            _ => None,
        },
        Meta::Path(_) | Meta::List(_) | Meta::NameValue(_) => None,
    }
}

/// Whether a line that rustdoc shows, in a Rust code block of `docs`, unwraps.
fn has_unwrapping_example(docs: &str) -> bool {
    let mut in_block = false;
    let mut is_rust = false;
    for line in docs.lines().map(str::trim) {
        if let Some(info) = line.strip_prefix("```") {
            in_block = !in_block;
            is_rust = in_block && is_rust_block(info);
        } else if is_rust {
            let is_hidden = line == "#" || line.starts_with("# ");
            if !is_hidden && (line.contains(".unwrap()") || line.contains("try!(")) {
                return true;
            }
        }
    }
    false
}

/// Whether the text after a code block's opening fence marks it as Rust, as no text does.
fn is_rust_block(info: &str) -> bool {
    info.split([',', ' '])
        .filter(|tag| !tag.is_empty())
        .all(|tag| RUST_TAGS.contains(&tag) || tag.starts_with("edition"))
}
