//! The rules of `docs/cli.md`, for clap's derive macros.

use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::{Attribute, Expr, ExprLit, ItemEnum, ItemStruct, Lit, Meta, Path, Token};

use super::Scan;
use crate::conventions::Rule;

impl Scan<'_> {
    /// The rules for a struct that clap may read.
    pub(super) fn cli_struct(&mut self, item: &ItemStruct, name: &str) {
        let mut names = Names::default();
        names.visit_item_struct(item);
        self.cli_case(names, name);
    }

    /// The rules for an enum that clap may read.
    pub(super) fn cli_enum(&mut self, item: &ItemEnum, name: &str) {
        if item.attrs.iter().any(derives_parser) {
            self.push(Rule::CliEnum, name.to_owned());
        }
        let mut names = Names::default();
        names.visit_item_enum(item);
        self.cli_case(names, name);
    }

    fn cli_case(&mut self, names: Names, owner: &str) {
        for name in names.not_kebab {
            self.push(Rule::CliCase, format!("{owner}:{name}"));
        }
    }
}

/// The names that an item's clap attributes give to commands and arguments, where they are not in
/// kebab case. An `alias` is not read: it is how a renamed command keeps its old name.
#[derive(Default)]
struct Names {
    not_kebab: Vec<String>,
}

impl<'ast> Visit<'ast> for Names {
    fn visit_attribute(&mut self, i: &'ast Attribute) {
        let keys: &[&str] = if i.path().is_ident("command") {
            &["name", "rename_all"]
        } else if i.path().is_ident("arg") {
            &["long"]
        } else if i.path().is_ident("clap") {
            &["long", "rename_all"]
        } else {
            return;
        };
        let settings = i.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated);
        for setting in settings.into_iter().flatten() {
            let Some(key) = keys.iter().find(|key| setting.path().is_ident(key)) else {
                continue;
            };
            let Some(value) = string_value(setting) else {
                continue;
            };
            let is_kebab = if *key == "rename_all" {
                value == "kebab-case"
            } else {
                !value.contains(|c: char| c == '_' || c.is_uppercase())
            };
            if !is_kebab {
                self.not_kebab.push(value);
            }
        }
    }
}

/// The string in `key = "value"` or `key("value")`.
fn string_value(setting: Meta) -> Option<String> {
    let value = match setting {
        Meta::Path(_) => return None,
        Meta::List(list) => list.parse_args().ok()?,
        Meta::NameValue(pair) => pair.value,
    };
    match value {
        Expr::Lit(ExprLit {
            lit: Lit::Str(text),
            ..
        }) => Some(text.value()),
        _ => None,
    }
}

/// Whether `attr` is a `#[derive(...)]` with clap's `Parser`.
fn derives_parser(attr: &Attribute) -> bool {
    attr.path().is_ident("derive")
        && attr
            .parse_args_with(Punctuated::<Path, Token![,]>::parse_terminated)
            .is_ok_and(|traits| {
                let mut names = traits.iter().filter_map(|path| path.segments.last());
                names.any(|name| name.ident == "Parser")
            })
}
