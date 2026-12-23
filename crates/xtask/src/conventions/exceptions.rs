//! The reviewed exceptions to the rules.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

use super::{Error, Rule, Violation};

/// The exceptions file, under the workspace root. Each line is a rule, a file, an item and a
/// reason, separated by tabs; blank lines and lines starting with `#` are comments.
pub(super) const FILE: &str = "conventions-exceptions.tsv";

/// The violations the exceptions file lists; none when there is no file.
pub(super) fn read(root: &Path) -> Result<BTreeSet<Violation>, Error> {
    let text = match fs::read_to_string(root.join(FILE)) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(source) => {
            return Err(Error::Read {
                path: FILE.to_owned(),
                source,
            });
        }
    };
    text.lines()
        .zip(1_usize..)
        .filter(|(line, _)| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|(text, line)| {
            let fields: Vec<&str> = text.split('\t').map(str::trim).collect();
            let [rule, file, item, reason] = *fields.as_slice() else {
                return Err(Error::ExceptionFields { line });
            };
            if reason.is_empty() {
                return Err(Error::ExceptionFields { line });
            }
            Ok(Violation {
                rule: Rule::from_name(rule).ok_or_else(|| Error::ExceptionRule {
                    line,
                    rule: rule.to_owned(),
                })?,
                file: file.to_owned(),
                item: item.to_owned(),
            })
        })
        .collect()
}
