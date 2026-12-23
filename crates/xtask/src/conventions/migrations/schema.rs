//! What Aurora DSQL does not have, or does differently from PostgreSQL, in the syntax tree of a
//! migration. `Rule::source` has the AWS page behind each rule, and `docs/dsql.md` quotes it.

use std::collections::{BTreeMap, BTreeSet};

use pg_query::protobuf::{
    AlterTableCmd, AlterTableStmt, AlterTableType, ColumnDef, ConstrType, Constraint, CreateStmt,
    DefElem, IndexStmt, ObjectType, RangeVar, RenameStmt, TypeName,
};
use pg_query::{Node, NodeEnum};

use super::Broken;
use crate::conventions::Rule;

/// The types that can be in a key or an index, by the parser's names:
/// <https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-postgresql-compatibility-supported-data-types.html>.
const INDEXED_TYPES: [&str; 19] = [
    "int2",
    "int4",
    "int8",
    "float4",
    "float8",
    "numeric",
    "bpchar",
    "varchar",
    "text",
    "date",
    "time",
    "timestamp",
    "timestamptz",
    "inet",
    "cidr",
    "macaddr",
    "macaddr8",
    "bool",
    "uuid",
];
/// The other types a column can have.
const UNINDEXED_TYPES: [&str; 5] = ["json", "jsonb", "bytea", "interval", "timetz"];
/// PostgreSQL's names for a column with a sequence of its own.
const SERIAL_TYPES: [&str; 6] = [
    "smallserial",
    "serial",
    "bigserial",
    "serial2",
    "serial4",
    "serial8",
];
/// The cache a sequence has when it does not use 1:
/// <https://docs.aws.amazon.com/aurora-dsql/latest/userguide/create-sequence-syntax-support.html>.
const MIN_SEQUENCE_CACHE: i64 = 65_536;
/// What the parser calls the persistence of `TEMPORARY` and `UNLOGGED` relations.
const TEMPORARY: &str = "t";
const UNLOGGED: &str = "u";
/// What the parser calls `ON DELETE` actions that change no other row: none given, `NO ACTION`
/// and `RESTRICT`.
const PASSIVE_ACTIONS: [&str; 3] = ["", "a", "r"];
/// The access method the parser gives an index that names none.
const DEFAULT_ACCESS_METHOD: &str = "btree";

/// Whether a statement has DSQL's `ASYNC`, which runs it as a job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Async,
    Plain,
}

/// One statement of a migration.
pub(super) struct Statement<'a> {
    pub(super) node: &'a NodeEnum,
    pub(super) mode: Mode,
}

impl Statement<'_> {
    /// Whether it reads or changes rows. DSQL runs several of these in one transaction.
    pub(super) const fn is_data(&self) -> bool {
        matches!(
            self.node,
            NodeEnum::InsertStmt(_)
                | NodeEnum::UpdateStmt(_)
                | NodeEnum::DeleteStmt(_)
                | NodeEnum::SelectStmt(_)
        )
    }

    /// Whether DSQL has no such statement:
    /// <https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-postgresql-compatibility-supported-sql-features.html>.
    fn is_unsupported(&self) -> bool {
        match self.node {
            NodeEnum::TruncateStmt(_)
            | NodeEnum::CompositeTypeStmt(_)
            | NodeEnum::CreateEnumStmt(_)
            | NodeEnum::CreateRangeStmt(_)
            | NodeEnum::CreateExtensionStmt(_)
            | NodeEnum::CreateEventTrigStmt(_)
            | NodeEnum::RefreshMatViewStmt(_) => true,
            NodeEnum::DefineStmt(define) => define.kind() == ObjectType::ObjectType,
            NodeEnum::VacuumStmt(vacuum) => vacuum.is_vacuumcmd,
            NodeEnum::CreateTableAsStmt(create) => {
                create.objtype() == ObjectType::ObjectMatview
                    || create
                        .into
                        .as_ref()
                        .is_some_and(|into| is_temporary(into.rel.as_ref()))
            }
            NodeEnum::CreateStmt(create) => is_temporary(create.relation.as_ref()),
            NodeEnum::ViewStmt(view) => is_temporary(view.view.as_ref()),
            NodeEnum::CreateSeqStmt(create) => is_temporary(create.sequence.as_ref()),
            _ => false,
        }
    }
}

/// The types of the columns that the migrations read so far have made.
#[derive(Default)]
pub(super) struct Schema {
    /// By table, then column.
    tables: BTreeMap<String, BTreeMap<String, String>>,
    /// The types that `CREATE DOMAIN` made.
    domains: BTreeSet<String>,
}

impl Schema {
    /// Makes the changes of `statement`, which `item` names, and gives the rules it breaks.
    pub(super) fn apply(&mut self, statement: &Statement<'_>, item: &str) -> Vec<Broken> {
        let mut broken = Vec::new();
        if statement.is_unsupported() {
            return vec![(Rule::UnsupportedStatement, item.to_owned())];
        }
        match statement.node {
            NodeEnum::CreateStmt(create) => self.create_table(create, item, &mut broken),
            NodeEnum::AlterTableStmt(alter) if alter.objtype() == ObjectType::ObjectTable => {
                self.alter_table(alter, statement.mode, item, &mut broken);
            }
            NodeEnum::IndexStmt(index) => {
                if statement.mode == Mode::Plain {
                    broken.push((Rule::SyncIndex, item.to_owned()));
                }
                self.create_index(index, item, &mut broken);
            }
            NodeEnum::RenameStmt(rename) => self.rename(rename),
            NodeEnum::CreateDomainStmt(create) => {
                let name = create.domainname.last().and_then(text).unwrap_or_default();
                if let Some(ty) = &create.type_name {
                    self.check_type(ty, name, &mut broken);
                }
                if create.coll_clause.is_some() {
                    broken.push((Rule::TableOption, item.to_owned()));
                }
                self.domains.insert(name.to_owned());
            }
            NodeEnum::CreateSeqStmt(create) if !is_sequence(&create.options, Cache::Required) => {
                broken.push((Rule::Sequence, item.to_owned()));
            }
            NodeEnum::AlterSeqStmt(alter) if !is_sequence(&alter.options, Cache::Kept) => {
                broken.push((Rule::Sequence, item.to_owned()));
            }
            _ => {}
        }
        broken
    }

    fn create_table(&mut self, create: &CreateStmt, item: &str, broken: &mut Vec<Broken>) {
        let table = table_name(create.relation.as_ref());
        let is_unlogged = create
            .relation
            .as_ref()
            .is_some_and(|relation| relation.relpersistence == UNLOGGED);
        if is_unlogged
            || !create.inh_relations.is_empty()
            || create.partbound.is_some()
            || create.partspec.is_some()
            || !create.options.is_empty()
            || !create.tablespacename.is_empty()
            || !create.access_method.is_empty()
        {
            broken.push((Rule::TableOption, item.to_owned()));
        }
        let mut columns = Vec::new();
        let mut constraints = Vec::new();
        // `LIKE` can copy the primary key.
        let mut has_key = false;
        for element in &create.table_elts {
            match &element.node {
                Some(NodeEnum::ColumnDef(column)) => columns.push(&**column),
                Some(NodeEnum::Constraint(constraint)) => constraints.push(&**constraint),
                Some(NodeEnum::TableLikeClause(_)) => has_key = true,
                _ => {}
            }
        }
        self.tables.insert(table.to_owned(), BTreeMap::new());
        for column in columns {
            self.add_column(table, column, item, broken);
            has_key |= constraints_of(column)
                .any(|constraint| constraint.contype() == ConstrType::ConstrPrimary);
        }
        for constraint in constraints {
            self.check_constraint(table, constraint, item, broken);
            has_key |= constraint.contype() == ConstrType::ConstrPrimary;
        }
        if !has_key {
            broken.push((Rule::PrimaryKey, item.to_owned()));
        }
    }

    fn add_column(
        &mut self,
        table: &str,
        column: &ColumnDef,
        item: &str,
        broken: &mut Vec<Broken>,
    ) {
        let name = format!("{table}.{}", column.colname);
        let Some(ty) = &column.type_name else { return };
        self.check_type(ty, &name, broken);
        self.tables
            .entry(table.to_owned())
            .or_default()
            .insert(column.colname.clone(), type_name(ty).to_owned());
        if column.coll_clause.is_some() {
            broken.push((Rule::TableOption, item.to_owned()));
        }
        for constraint in constraints_of(column) {
            match constraint.contype() {
                ConstrType::ConstrPrimary | ConstrType::ConstrUnique => {
                    self.check_key(table, &column.colname, broken);
                }
                ConstrType::ConstrIdentity
                    if type_name(ty) != "int8"
                        || !is_sequence(&constraint.options, Cache::Required) =>
                {
                    broken.push((Rule::Sequence, name.clone()));
                }
                _ => {}
            }
            self.check_constraint(table, constraint, item, broken);
        }
    }

    /// The rules for a constraint in either place, on a column or a table.
    fn check_constraint(
        &self,
        table: &str,
        constraint: &Constraint,
        item: &str,
        broken: &mut Vec<Broken>,
    ) {
        for column in constraint.keys.iter().filter_map(text) {
            self.check_key(table, column, broken);
        }
        let is_passive = |action: &String| PASSIVE_ACTIONS.contains(&action.as_str());
        if !is_passive(&constraint.fk_del_action) || !is_passive(&constraint.fk_upd_action) {
            broken.push((Rule::Cascade, item.to_owned()));
        }
        if constraint.contype() == ConstrType::ConstrExclusion
            || !constraint.options.is_empty() && constraint.contype() != ConstrType::ConstrIdentity
            || !constraint.indexspace.is_empty()
        {
            broken.push((Rule::TableOption, item.to_owned()));
        }
    }

    /// [`Rule::ColumnType`] and what else a type decides, for the column or domain `name`.
    fn check_type(&self, ty: &TypeName, name: &str, broken: &mut Vec<Broken>) {
        let of = type_name(ty);
        let rule = if !ty.array_bounds.is_empty() {
            Rule::ColumnType
        } else if SERIAL_TYPES.contains(&of) {
            Rule::Sequence
        } else if of == "numeric" && ty.typmods.is_empty() {
            Rule::NumericSize
        } else if INDEXED_TYPES.contains(&of)
            || UNINDEXED_TYPES.contains(&of)
            || self.domains.contains(of)
        {
            return;
        } else {
            Rule::ColumnType
        };
        broken.push((rule, name.to_owned()));
    }

    /// [`Rule::IndexType`] for a column of a key or an index.
    fn check_key(&self, table: &str, column: &str, broken: &mut Vec<Broken>) {
        let ty = self.tables.get(table).and_then(|table| table.get(column));
        if ty.is_some_and(|ty| UNINDEXED_TYPES.contains(&ty.as_str())) {
            broken.push((Rule::IndexType, format!("{table}.{column}")));
        }
    }

    fn create_index(&self, index: &IndexStmt, item: &str, broken: &mut Vec<Broken>) {
        let mut has_option = index.concurrent
            || index.access_method != DEFAULT_ACCESS_METHOD
            || !index.options.is_empty()
            || !index.table_space.is_empty();
        for parameter in &index.index_params {
            if let Some(NodeEnum::IndexElem(element)) = &parameter.node {
                has_option |= !element.collation.is_empty() || !element.opclass.is_empty();
                self.check_key(table_name(index.relation.as_ref()), &element.name, broken);
            }
        }
        if has_option {
            broken.push((Rule::TableOption, item.to_owned()));
        }
    }

    fn alter_table(
        &mut self,
        alter: &AlterTableStmt,
        mode: Mode,
        item: &str,
        broken: &mut Vec<Broken>,
    ) {
        let table = table_name(alter.relation.as_ref());
        for command in &alter.cmds {
            let Some(NodeEnum::AlterTableCmd(command)) = &command.node else {
                continue;
            };
            let definition = command.def.as_ref().and_then(|node| node.node.as_ref());
            if !has_action(command, definition, mode) {
                broken.push((Rule::AlterTable, item.to_owned()));
            }
            match (command.subtype(), definition) {
                (AlterTableType::AtAddColumn, Some(NodeEnum::ColumnDef(column))) => {
                    self.add_column(table, column, item, broken);
                }
                (AlterTableType::AtAddConstraint, Some(NodeEnum::Constraint(constraint))) => {
                    self.check_constraint(table, constraint, item, broken);
                }
                (AlterTableType::AtAddIdentity, Some(NodeEnum::Constraint(identity)))
                    if !is_sequence(&identity.options, Cache::Required) =>
                {
                    broken.push((Rule::Sequence, format!("{table}.{}", command.name)));
                }
                (AlterTableType::AtSetIdentity, Some(NodeEnum::List(options)))
                    if !is_sequence(&options.items, Cache::Kept) =>
                {
                    broken.push((Rule::Sequence, format!("{table}.{}", command.name)));
                }
                _ => {}
            }
        }
    }

    fn rename(&mut self, rename: &RenameStmt) {
        let table = table_name(rename.relation.as_ref());
        match rename.rename_type() {
            ObjectType::ObjectTable => {
                if let Some(columns) = self.tables.remove(table) {
                    self.tables.insert(rename.newname.clone(), columns);
                }
            }
            ObjectType::ObjectColumn => {
                if let Some(columns) = self.tables.get_mut(table)
                    && let Some(ty) = columns.remove(&rename.subname)
                {
                    columns.insert(rename.newname.clone(), ty);
                }
            }
            _ => {}
        }
    }
}

/// Whether DSQL's `ALTER TABLE` has this action:
/// <https://docs.aws.amazon.com/aurora-dsql/latest/userguide/alter-table-syntax-support.html>.
/// `ASYNC` goes with `VALIDATE CONSTRAINT`, and only with that.
fn has_action(command: &AlterTableCmd, definition: Option<&NodeEnum>, mode: Mode) -> bool {
    let action = command.subtype();
    let validates = action == AlterTableType::AtValidateConstraint;
    if validates || mode == Mode::Async {
        return validates && mode == Mode::Async;
    }
    match (action, definition) {
        // A name, a type and `STORAGE`.
        (AlterTableType::AtAddColumn, Some(NodeEnum::ColumnDef(column))) => {
            column.constraints.is_empty() && column.coll_clause.is_none()
        }
        (AlterTableType::AtAddConstraint, Some(NodeEnum::Constraint(constraint))) => {
            match constraint.contype() {
                // `NOT VALID`.
                ConstrType::ConstrCheck | ConstrType::ConstrForeign => constraint.skip_validation,
                // `USING INDEX`.
                ConstrType::ConstrUnique => !constraint.indexname.is_empty(),
                _ => false,
            }
        }
        _ => matches!(
            action,
            AlterTableType::AtColumnDefault
                | AlterTableType::AtDropNotNull
                | AlterTableType::AtDropExpression
                | AlterTableType::AtSetStorage
                | AlterTableType::AtDropColumn
                | AlterTableType::AtAlterConstraint
                | AlterTableType::AtDropConstraint
                | AlterTableType::AtChangeOwner
                | AlterTableType::AtEnableTrig
                | AlterTableType::AtEnableTrigAll
                | AlterTableType::AtEnableTrigUser
                | AlterTableType::AtDisableTrig
                | AlterTableType::AtDisableTrigAll
                | AlterTableType::AtDisableTrigUser
                | AlterTableType::AtAddIdentity
                | AlterTableType::AtSetIdentity
                | AlterTableType::AtDropIdentity
        ),
    }
}

/// Whether a statement must give a sequence's cache.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cache {
    Required,
    /// It keeps the one it has.
    Kept,
}

/// Whether DSQL takes a sequence with these options: a `bigint`, and a cache of 1 or a large one.
fn is_sequence(options: &[Node], cache: Cache) -> bool {
    let mut has_cache = cache == Cache::Kept;
    for option in options {
        let Some(NodeEnum::DefElem(option)) = &option.node else {
            continue;
        };
        match option.defname.as_str() {
            "cache" => {
                has_cache =
                    integer(option).is_some_and(|cache| cache == 1 || cache >= MIN_SEQUENCE_CACHE);
                if !has_cache {
                    return false;
                }
            }
            "as" if !matches!(argument(option), Some(NodeEnum::TypeName(ty)) if type_name(ty) == "int8") =>
            {
                return false;
            }
            _ => {}
        }
    }
    has_cache
}

fn argument(option: &DefElem) -> Option<&NodeEnum> {
    option.arg.as_ref()?.node.as_ref()
}

/// An option's number. The parser gives one over 32 bits as text.
fn integer(option: &DefElem) -> Option<i64> {
    match argument(option)? {
        NodeEnum::Integer(integer) => Some(i64::from(integer.ival)),
        NodeEnum::Float(float) => float.fval.parse().ok(),
        _ => None,
    }
}

fn is_temporary(relation: Option<&RangeVar>) -> bool {
    relation.is_some_and(|relation| relation.relpersistence == TEMPORARY)
}

fn table_name(relation: Option<&RangeVar>) -> &str {
    relation.map_or("", |relation| &relation.relname)
}

fn constraints_of(column: &ColumnDef) -> impl Iterator<Item = &Constraint> {
    column
        .constraints
        .iter()
        .filter_map(|constraint| match &constraint.node {
            Some(NodeEnum::Constraint(constraint)) => Some(&**constraint),
            _ => None,
        })
}

/// A type's name, without a schema.
fn type_name(ty: &TypeName) -> &str {
    ty.names.last().and_then(text).unwrap_or_default()
}

fn text(node: &Node) -> Option<&str> {
    match &node.node {
        Some(NodeEnum::String(string)) => Some(&string.sval),
        _ => None,
    }
}
