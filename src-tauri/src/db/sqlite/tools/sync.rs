//! SQLite schema sync A → B: the statements that make one database (`main` or an attached one,
//! of this or another connection) like another. `load` reads a database into a `SchemaModel`;
//! `plan` is pure: it lists each difference as an item the user can switch off; `script` writes
//! the chosen ones as one transaction on B; `apply` runs it.
//!
//! Tables are compared piece by piece as SQLite reads their stored `CREATE TABLE`: each column's
//! definition, each table constraint and the options after the columns, without spacing,
//! comments, or the case and quotes of names. Indexes, views and triggers are compared by their
//! stored `CREATE` the same way. A changed table takes SQLite's own `DROP COLUMN` and
//! `ADD COLUMN` when they are enough, otherwise the table editor's rebuild, written with A's piece
//! where an item is chosen and B's where it is not. Views and triggers are dropped and created
//! again from A's text. Every name is qualified with B's database, so syncing an attached
//! database leaves `main` alone.
//! Not synced: rows, AUTOINCREMENT counters (a rebuilt table keeps B's), virtual tables.

pub mod apply;
pub mod load;

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::alter::parse::{self, ColumnText, CreateTable, Kind, PartKind};
use super::alter::{ColumnDefault, TableDef, addable, in_schema, prefix, rebuild, rowid_name};
use crate::db::postgres::quote_ident;
pub use crate::db::postgres::tools::sync::{ItemKind, Note, NoteKind, SchemaDdl};
use crate::error::{AppError, Result};

/// Tables, views and triggers a database may hold for the sync, and that the comparison tab
/// shows. A cut list would make the sync drop what it did not read.
pub const OBJECT_LIMIT: usize = 2000;

// --- What a database holds ---

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaModel {
    /// `main` or an attached database.
    pub schema: String,
    /// In name order.
    pub tables: Vec<Table>,
    /// In the order they were made, so a view comes after the views it reads.
    pub views: Vec<Object>,
    /// In the order they were made.
    pub triggers: Vec<Object>,
    /// What the sync leaves out and why.
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Table {
    pub name: String,
    /// As the table editor reads it, with the stored `CREATE TABLE` and `CREATE INDEX`.
    pub def: TableDef,
}

/// A view or a trigger.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Object {
    pub name: String,
    /// A trigger's table or view; a view's own name.
    pub table: String,
    /// As stored: `CREATE VIEW v AS …`, without the database.
    pub sql: String,
}

// --- The plan ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ObjectKind {
    Table,
    View,
    Trigger,
}

impl ObjectKind {
    fn word(self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::View => "view",
            Self::Trigger => "trigger",
        }
    }
}

/// One change the user can take or leave.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncItem {
    /// Stable across plans of the same two databases.
    pub id: String,
    /// The table, view or trigger it belongs to: B's name, or A's for one B lacks.
    pub object: ObjectKind,
    pub name: String,
    pub kind: ItemKind,
    pub label: String,
    /// The statements it runs when it is the only one chosen.
    pub sql: String,
    /// Data or a schema object goes away for good: unchecked until the user asks.
    pub destructive: bool,
    pub warnings: Vec<Note>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPlan {
    pub items: Vec<SyncItem>,
    /// What the sync leaves out.
    pub notes: Vec<Note>,
}

fn item_id(object: ObjectKind, name: &str, label: &str) -> String {
    format!("{}:{name}:{label}", object.word())
}

// --- Reading the text ---

fn invalid(why: impl std::fmt::Display) -> AppError {
    AppError::invalid(why)
}

/// `sql` as SQLite reads it, for comparing: no comments or spacing, names and keywords in ASCII
/// lowercase and without quotes (SQLite ignores both), strings as written.
fn norm(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    for t in parse::tokens(sql) {
        match t.kind {
            Kind::Word | Kind::Name => {
                out.push('"');
                out.push_str(&t.text.to_ascii_lowercase().replace('"', "\"\""));
                out.push('"');
            }
            Kind::Str => {
                out.push('\'');
                out.push_str(&t.text.replace('\'', "''"));
                out.push('\'');
            }
            Kind::Punct => out.push_str(&t.text),
        }
        out.push(' ');
    }
    out
}

/// `sql` on one line without comments, each run of spaces one space: a piece as the comparison
/// tab and the items show it.
fn tidy(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut end = None;
    for t in parse::tokens(sql) {
        if end.is_some_and(|e| e < t.span.start) {
            out.push(' ');
        }
        out.push_str(&sql[t.span.clone()]);
        end = Some(t.span.end);
    }
    out
}

/// Whether `sql` names `name` anywhere.
fn mentions(sql: &str, name: &str) -> bool {
    parse::tokens(sql)
        .iter()
        .any(|t| matches!(t.kind, Kind::Word | Kind::Name) && t.text.eq_ignore_ascii_case(name))
}

fn piece<'s>(sql: &'s str, span: &Range<usize>) -> &'s str {
    &sql[span.clone()]
}

/// SQLite's type affinity of a declared type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Affinity {
    Integer,
    Text,
    /// No conversion: BLOB, no type, or a STRICT table's ANY.
    Blob,
    Real,
    Numeric,
}

fn affinity(declared: &str) -> Affinity {
    let t = declared.trim().to_ascii_uppercase();
    if t.contains("INT") {
        Affinity::Integer
    } else if t.contains("CHAR") || t.contains("CLOB") || t.contains("TEXT") {
        Affinity::Text
    } else if t.is_empty() || t.contains("BLOB") || t == "ANY" {
        Affinity::Blob
    } else if t.contains("REAL") || t.contains("FLOA") || t.contains("DOUB") {
        Affinity::Real
    } else {
        Affinity::Numeric
    }
}

/// Whether copying a column declared `from` into one declared `to` can change its values: another
/// affinity converts what it can (`'012'` becomes 12), except text and none, which take any value
/// as it is, and NUMERIC, which keeps every integer.
fn narrows(from: &str, to: &str) -> bool {
    let (f, t) = (affinity(from), affinity(to));
    f != t
        && !matches!(t, Affinity::Text | Affinity::Blob)
        && !(f == Affinity::Integer && t == Affinity::Numeric)
}

fn is_generated(c: &ColumnText) -> bool {
    c.parts.iter().any(|p| p.kind == PartKind::Generated)
}

// --- Diffing ---

/// What differs between a table in A and the table of the same name in B, piece by piece.
struct TableDiff<'a> {
    a: &'a Table,
    b: &'a Table,
    pa: CreateTable,
    pb: CreateTable,
    /// For each column of A, the same column in B.
    in_b: Vec<Option<usize>>,
    /// B's columns A lacks.
    dropped: Vec<usize>,
    /// Columns both have, written differently, by their place in A.
    altered: Vec<usize>,
    /// The columns both have come in another order.
    reordered: bool,
    /// Table constraints only A has (by place in A) and only B has (in B). A table primary key
    /// both have in other forms is `primary_key` instead.
    added_keys: Vec<usize>,
    dropped_keys: Vec<usize>,
    primary_key: Option<(usize, usize)>,
    /// What follows the columns (`STRICT`, `WITHOUT ROWID`) differs.
    options: bool,
    /// Indexes only A has, by place in `a.def.indexes`.
    created: Vec<usize>,
    /// Indexes only B has, by place in `b.def.indexes`.
    removed: Vec<usize>,
    /// Indexes both have, made differently: (in A, in B).
    replaced: Vec<(usize, usize)>,
}

fn table_diff<'a>(a: &'a Table, b: &'a Table) -> Result<TableDiff<'a>> {
    let (sa, sb) = (a.def.sql.as_str(), b.def.sql.as_str());
    let pa = parse::create_table(sa)?;
    let pb = parse::create_table(sb)?;
    let key = |c: &ColumnText| c.name.to_ascii_lowercase();
    let at_b: HashMap<String, usize> = pb
        .columns
        .iter()
        .enumerate()
        .map(|(j, c)| (key(c), j))
        .collect();
    let in_b: Vec<Option<usize>> = pa
        .columns
        .iter()
        .map(|c| at_b.get(&key(c)).copied())
        .collect();
    let names_a: HashSet<String> = pa.columns.iter().map(key).collect();
    let dropped = (0..pb.columns.len())
        .filter(|&j| !names_a.contains(&key(&pb.columns[j])))
        .collect();
    let altered = in_b
        .iter()
        .enumerate()
        .filter_map(|(i, j)| {
            let j = (*j)?;
            (norm(piece(sa, &pa.columns[i].span)) != norm(piece(sb, &pb.columns[j].span)))
                .then_some(i)
        })
        .collect();
    let order: Vec<usize> = in_b.iter().flatten().copied().collect();
    let reordered = order.windows(2).any(|w| w[0] > w[1]);

    let ka: Vec<String> = pa
        .constraints
        .iter()
        .map(|k| norm(piece(sa, &k.span)))
        .collect();
    let kb: Vec<String> = pb
        .constraints
        .iter()
        .map(|k| norm(piece(sb, &k.span)))
        .collect();
    let mut added_keys: Vec<usize> = (0..ka.len()).filter(|&i| !kb.contains(&ka[i])).collect();
    let mut dropped_keys: Vec<usize> = (0..kb.len()).filter(|&j| !ka.contains(&kb[j])).collect();
    let pk_a = added_keys
        .iter()
        .position(|&i| pa.constraints[i].primary_key);
    let pk_b = dropped_keys
        .iter()
        .position(|&j| pb.constraints[j].primary_key);
    let primary_key = match (pk_a, pk_b) {
        (Some(x), Some(y)) => Some((added_keys.remove(x), dropped_keys.remove(y))),
        _ => None,
    };
    let options = norm(piece(sa, &pa.tail)) != norm(piece(sb, &pb.tail));

    let index_sql = |sql: &Option<String>| norm(sql.as_deref().unwrap_or_default());
    let at_b: HashMap<String, usize> = b
        .def
        .indexes
        .iter()
        .enumerate()
        .map(|(j, x)| (x.name.to_ascii_lowercase(), j))
        .collect();
    let mut created = Vec::new();
    let mut replaced = Vec::new();
    for (i, x) in a.def.indexes.iter().enumerate() {
        match at_b.get(&x.name.to_ascii_lowercase()) {
            None => created.push(i),
            Some(&j) if index_sql(&x.sql) != index_sql(&b.def.indexes[j].sql) => {
                replaced.push((i, j));
            }
            Some(_) => {}
        }
    }
    let names_a: HashSet<String> = a
        .def
        .indexes
        .iter()
        .map(|x| x.name.to_ascii_lowercase())
        .collect();
    let removed = (0..b.def.indexes.len())
        .filter(|&j| !names_a.contains(&b.def.indexes[j].name.to_ascii_lowercase()))
        .collect();

    Ok(TableDiff {
        a,
        b,
        pa,
        pb,
        in_b,
        dropped,
        altered,
        reordered,
        added_keys,
        dropped_keys,
        primary_key,
        options,
        created,
        removed,
        replaced,
    })
}

impl TableDiff<'_> {
    fn sa(&self) -> &str {
        &self.a.def.sql
    }

    fn sb(&self) -> &str {
        &self.b.def.sql
    }

    fn a_column(&self, i: usize) -> &str {
        piece(self.sa(), &self.pa.columns[i].span)
    }

    fn b_column(&self, j: usize) -> &str {
        piece(self.sb(), &self.pb.columns[j].span)
    }

    fn add_label(&self, i: usize) -> String {
        format!("ADD COLUMN {}", tidy(self.a_column(i)))
    }

    fn drop_label(&self, j: usize) -> String {
        format!("DROP COLUMN {}", quote_ident(&self.pb.columns[j].name))
    }

    fn alter_label(&self, i: usize) -> String {
        format!("ALTER COLUMN {}", tidy(self.a_column(i)))
    }

    fn add_key_label(&self, i: usize) -> String {
        format!(
            "ADD {}",
            tidy(piece(self.sa(), &self.pa.constraints[i].span))
        )
    }

    fn drop_key_label(&self, j: usize) -> String {
        format!(
            "DROP {}",
            tidy(piece(self.sb(), &self.pb.constraints[j].span))
        )
    }

    fn primary_key_label(&self, i: usize) -> String {
        format!(
            "REPLACE {}",
            tidy(piece(self.sa(), &self.pa.constraints[i].span))
        )
    }

    fn options_label(&self) -> String {
        let tail = tidy(piece(self.sa(), &self.pa.tail));
        format!(
            "TABLE OPTIONS {}",
            if tail.is_empty() { "(none)" } else { &tail }
        )
    }

    fn create_index_label(&self, i: usize) -> String {
        format!("CREATE INDEX {}", quote_ident(&self.a.def.indexes[i].name))
    }

    fn drop_index_label(&self, j: usize) -> String {
        format!("DROP INDEX {}", quote_ident(&self.b.def.indexes[j].name))
    }

    fn replace_index_label(&self, i: usize) -> String {
        format!(
            "RECREATE INDEX {}",
            quote_ident(&self.a.def.indexes[i].name)
        )
    }

    fn is_empty(&self) -> bool {
        self.in_b.iter().all(Option::is_some)
            && self.dropped.is_empty()
            && self.altered.is_empty()
            && !self.reordered
            && self.added_keys.is_empty()
            && self.dropped_keys.is_empty()
            && self.primary_key.is_none()
            && !self.options
            && self.created.is_empty()
            && self.removed.is_empty()
            && self.replaced.is_empty()
    }
}

/// Views or triggers of A and B by name.
struct Objects<'a> {
    /// Only in A, in A's order.
    new: Vec<&'a Object>,
    /// Only in B, in B's order.
    old: Vec<&'a Object>,
    /// In both, made differently: (A's, B's), in A's order.
    changed: Vec<(&'a Object, &'a Object)>,
}

fn objects<'a>(a: &'a [Object], b: &'a [Object]) -> Objects<'a> {
    let key = |o: &Object| o.name.to_ascii_lowercase();
    let in_b: HashMap<String, &Object> = b.iter().map(|o| (key(o), o)).collect();
    let in_a: HashSet<String> = a.iter().map(key).collect();
    let mut out = Objects {
        new: Vec::new(),
        old: b.iter().filter(|o| !in_a.contains(&key(o))).collect(),
        changed: Vec::new(),
    };
    for x in a {
        match in_b.get(&key(x)) {
            None => out.new.push(x),
            Some(y) if norm(&x.sql) != norm(&y.sql) => out.changed.push((x, y)),
            Some(_) => {}
        }
    }
    out
}

/// Everything that differs between A and B.
struct Diffs<'a> {
    a: &'a SchemaModel,
    b: &'a SchemaModel,
    /// Tables only A has, in name order.
    new_tables: Vec<&'a Table>,
    /// Tables only B has, in name order.
    old_tables: Vec<&'a Table>,
    /// Tables both have that differ.
    tables: Vec<TableDiff<'a>>,
    views: Objects<'a>,
    triggers: Objects<'a>,
    /// B's prefix: `"s".`, or nothing for `main`.
    s: String,
    /// A name no object of B has, for the new table of a rebuild.
    temp: String,
}

impl<'a> Diffs<'a> {
    fn new(a: &'a SchemaModel, b: &'a SchemaModel) -> Result<Self> {
        // A table left out on either side is left out on both: it is not missing from the other.
        let left_out: HashSet<String> = a
            .notes
            .iter()
            .chain(&b.notes)
            .filter(|n| matches!(n.code, NoteKind::VirtualTable | NoteKind::TableUnreadable))
            .filter_map(|n| n.params.get("name"))
            .map(|n| n.to_ascii_lowercase())
            .collect();
        let key = |t: &Table| t.name.to_ascii_lowercase();
        let usable = |t: &&'a Table| !left_out.contains(&key(t));
        let in_b: HashMap<String, &Table> = b
            .tables
            .iter()
            .filter(usable)
            .map(|t| (key(t), t))
            .collect();
        let in_a: HashSet<String> = a.tables.iter().filter(usable).map(key).collect();
        let mut new_tables = Vec::new();
        let mut tables = Vec::new();
        for x in a.tables.iter().filter(usable) {
            match in_b.get(&key(x)) {
                None => new_tables.push(x),
                Some(&y) => {
                    let d = table_diff(x, y)?;
                    if !d.is_empty() {
                        tables.push(d);
                    }
                }
            }
        }
        let old_tables = b
            .tables
            .iter()
            .filter(usable)
            .filter(|t| !in_a.contains(&key(t)))
            .collect();
        let taken: HashSet<String> = b
            .tables
            .iter()
            .flat_map(|t| std::iter::once(&t.name).chain(t.def.indexes.iter().map(|x| &x.name)))
            .chain(b.views.iter().chain(&b.triggers).map(|o| &o.name))
            .map(|n| n.to_ascii_lowercase())
            .collect();
        let temp = (1..)
            .map(|n| format!("_dbique_rebuild{n}"))
            .find(|n| !taken.contains(n))
            .unwrap_or_default();
        Ok(Self {
            a,
            b,
            new_tables,
            old_tables,
            tables,
            views: objects(&a.views, &b.views),
            triggers: objects(&a.triggers, &b.triggers),
            s: prefix(&b.schema),
            temp,
        })
    }
}

// --- Statements ---

/// Statements by where they go in the script. What others stand on goes late and what stands
/// on others goes early: triggers and views go first, then indexes and tables; tables change,
/// new ones come, then their indexes, views (an INSTEAD OF trigger needs its view) and triggers.
#[derive(Default)]
struct Phases {
    drop_triggers: Vec<String>,
    drop_views: Vec<String>,
    drop_indexes: Vec<String>,
    drop_tables: Vec<String>,
    change_tables: Vec<String>,
    create_tables: Vec<String>,
    create_indexes: Vec<String>,
    create_views: Vec<String>,
    create_triggers: Vec<String>,
    /// Tables rebuilt, by B's name.
    rebuilt: Vec<String>,
}

impl Phases {
    fn statements(self) -> Vec<String> {
        [
            self.drop_triggers,
            self.drop_views,
            self.drop_indexes,
            self.drop_tables,
            self.change_tables,
            self.create_tables,
            self.create_indexes,
            self.create_views,
            self.create_triggers,
        ]
        .concat()
    }
}

/// `sql` (a stored `CREATE`) made in B's database, as a statement.
fn create_in(sql: &str, s: &str) -> Result<String> {
    Ok(format!("{};", in_schema(sql, s)?))
}

/// Whether `ADD COLUMN` takes A's column `c` of `t` as written: not a key, not generated, a
/// default it accepts, and no foreign key with a default (refused while foreign keys are on).
fn can_add(t: &Table, c: &ColumnText) -> bool {
    let Some(def) = t
        .def
        .columns
        .iter()
        .find(|d| d.name.eq_ignore_ascii_case(&c.name))
    else {
        return false;
    };
    let references = c.parts.iter().any(|p| p.kind == PartKind::References);
    def.generated.is_none()
        && addable(def)
        && !c
            .parts
            .iter()
            .any(|p| matches!(p.kind, PartKind::PrimaryKey | PartKind::Unique))
        && !(references && !matches!(def.default, ColumnDefault::Absent | ColumnDefault::Null))
}

/// Whether `DROP COLUMN` takes B's column `j`: SQLite refuses a key, UNIQUE or foreign key
/// column, and one that a constraint, another column or an index that stays (`removed` go
/// first) names.
fn can_drop(d: &TableDiff, j: usize, removed: &HashSet<usize>) -> bool {
    let (sql, c) = (d.sb(), &d.pb.columns[j]);
    let named = |text: &str| mentions(text, &c.name);
    !c.parts.iter().any(|p| {
        matches!(
            p.kind,
            PartKind::PrimaryKey | PartKind::Unique | PartKind::References
        )
    }) && !d.pb.constraints.iter().any(|k| named(piece(sql, &k.span)))
        && !d
            .pb
            .columns
            .iter()
            .enumerate()
            .any(|(k, o)| k != j && named(piece(sql, &o.span)))
        && !d
            .b
            .def
            .indexes
            .iter()
            .enumerate()
            .any(|(k, x)| !removed.contains(&k) && x.sql.as_deref().is_some_and(named))
}

/// The statements of the chosen changes of a table both sides have: `on` says whether the item
/// with a label is chosen, `gone` names (lowercase) B's triggers that chosen items drop.
fn change_table(
    diffs: &Diffs,
    d: &TableDiff,
    on: &dyn Fn(&str) -> bool,
    gone: &HashSet<String>,
    out: &mut Phases,
) -> Result<()> {
    let s = diffs.s.as_str();
    let target = format!("{s}{}", quote_ident(&d.b.name));
    let adds: Vec<usize> = (0..d.pa.columns.len())
        .filter(|&i| d.in_b[i].is_none() && on(&d.add_label(i)))
        .collect();
    let drops: HashSet<usize> = d
        .dropped
        .iter()
        .copied()
        .filter(|&j| on(&d.drop_label(j)))
        .collect();
    let alters: HashSet<usize> = d
        .altered
        .iter()
        .copied()
        .filter(|&i| on(&d.alter_label(i)))
        .collect();
    let reorder = d.reordered && on(REORDER);
    let add_keys: HashSet<usize> = d
        .added_keys
        .iter()
        .copied()
        .filter(|&i| on(&d.add_key_label(i)))
        .collect();
    let drop_keys: HashSet<usize> = d
        .dropped_keys
        .iter()
        .copied()
        .filter(|&j| on(&d.drop_key_label(j)))
        .collect();
    let primary_key = d
        .primary_key
        .is_some_and(|(i, _)| on(&d.primary_key_label(i)));
    let options = d.options && on(&d.options_label());
    let mut removed: Vec<usize> = d
        .removed
        .iter()
        .copied()
        .filter(|&j| on(&d.drop_index_label(j)))
        .collect();
    let mut created: Vec<usize> = d
        .created
        .iter()
        .copied()
        .filter(|&i| on(&d.create_index_label(i)))
        .collect();
    for &(i, j) in &d.replaced {
        if on(&d.replace_index_label(i)) {
            removed.push(j);
            created.push(i);
        }
    }
    for &j in &removed {
        out.drop_indexes.push(format!(
            "DROP INDEX {s}{};",
            quote_ident(&d.b.def.indexes[j].name)
        ));
    }
    for &i in &created {
        let x = &d.a.def.indexes[i];
        let sql = x
            .sql
            .as_deref()
            .ok_or_else(|| invalid(format!("Index {} has no stored definition", x.name)))?;
        out.create_indexes.push(create_in(sql, s)?);
    }
    let removed: HashSet<usize> = removed.into_iter().collect();

    // ADD COLUMN only appends: a column A has before one both have needs the rebuild.
    let last_shared = d.in_b.iter().rposition(Option::is_some);
    let direct = alters.is_empty()
        && !reorder
        && add_keys.is_empty()
        && drop_keys.is_empty()
        && !primary_key
        && !options
        && adds
            .iter()
            .all(|&i| last_shared.is_none_or(|l| i > l) && can_add(d.a, &d.pa.columns[i]))
        && drops.iter().all(|&j| can_drop(d, j, &removed));
    if direct {
        let mut drops: Vec<usize> = drops.into_iter().collect();
        drops.sort_unstable();
        for j in drops {
            out.change_tables.push(format!(
                "ALTER TABLE {target} DROP COLUMN {};",
                quote_ident(&d.pb.columns[j].name)
            ));
        }
        for i in adds {
            out.change_tables.push(format!(
                "ALTER TABLE {target} ADD COLUMN {};",
                d.a_column(i)
            ));
        }
        return Ok(());
    }

    // The new table: each column as A writes it where its item is chosen, else as B does.
    let mut columns: Vec<(&str, &ColumnText, Option<usize>)> = Vec::new();
    let shared = |i: usize, j: usize| {
        if alters.contains(&i) {
            (d.a_column(i), &d.pa.columns[i], Some(j))
        } else {
            (d.b_column(j), &d.pb.columns[j], Some(j))
        }
    };
    if reorder || !d.reordered {
        for (i, at) in d.in_b.iter().enumerate() {
            match *at {
                Some(j) => columns.push(shared(i, j)),
                None if adds.contains(&i) => {
                    columns.push((d.a_column(i), &d.pa.columns[i], None));
                }
                None => {}
            }
        }
        for &j in d.dropped.iter().filter(|j| !drops.contains(j)) {
            columns.push((d.b_column(j), &d.pb.columns[j], Some(j)));
        }
    } else {
        for j in 0..d.pb.columns.len() {
            match d.in_b.iter().position(|&at| at == Some(j)) {
                Some(i) => columns.push(shared(i, j)),
                None if !drops.contains(&j) => {
                    columns.push((d.b_column(j), &d.pb.columns[j], Some(j)));
                }
                None => {}
            }
        }
        for &i in &adds {
            columns.push((d.a_column(i), &d.pa.columns[i], None));
        }
    }
    let mut lines: Vec<&str> = columns.iter().map(|(text, ..)| *text).collect();
    for (i, k) in d.pa.constraints.iter().enumerate() {
        let keep = if d.primary_key.is_some_and(|(x, _)| x == i) {
            primary_key
        } else if d.added_keys.contains(&i) {
            add_keys.contains(&i)
        } else {
            true
        };
        if keep {
            lines.push(piece(d.sa(), &k.span));
        }
    }
    for (j, k) in d.pb.constraints.iter().enumerate() {
        let keep = if d.primary_key.is_some_and(|(_, y)| y == j) {
            !primary_key
        } else {
            d.dropped_keys.contains(&j) && !drop_keys.contains(&j)
        };
        if keep {
            lines.push(piece(d.sb(), &k.span));
        }
    }
    let tail = if options {
        piece(d.sa(), &d.pa.tail)
    } else {
        piece(d.sb(), &d.pb.tail)
    };
    let create = format!(
        "CREATE TABLE {s}{} (\n  {}\n){};",
        quote_ident(&diffs.temp),
        lines.join(",\n  "),
        tail.trim_end()
    );
    // What B's columns hold moves over; generated ones compute themselves.
    let mut copied: Vec<String> = columns
        .iter()
        .filter(|(_, c, _)| !is_generated(c))
        .filter_map(|(_, _, j)| j.map(|j| quote_ident(&d.pb.columns[j].name)))
        .collect();
    let new_options = if options {
        &d.a.def.options
    } else {
        &d.b.def.options
    };
    if !d.b.def.options.without_rowid
        && !new_options.without_rowid
        && let Some(alias) = rowid_name(
            (d.a.def.columns.iter())
                .chain(&d.b.def.columns)
                .map(|c| c.name.as_str()),
        )
    {
        copied.insert(0, alias.to_string());
    }
    out.change_tables
        .extend(rebuild(s, &d.b.name, &diffs.temp, create, &copied, &copied));
    for (k, x) in d.b.def.indexes.iter().enumerate() {
        if !removed.contains(&k) {
            let sql = x
                .sql
                .as_deref()
                .ok_or_else(|| invalid(format!("Index {} has no stored definition", x.name)))?;
            out.change_tables.push(create_in(sql, s)?);
        }
    }
    for t in diffs.b.triggers.iter().filter(|t| {
        t.table.eq_ignore_ascii_case(&d.b.name) && !gone.contains(&t.name.to_ascii_lowercase())
    }) {
        out.change_tables.push(create_in(&t.sql, s)?);
    }
    out.rebuilt.push(d.b.name.clone());
    Ok(())
}

const REORDER: &str = "REORDER COLUMNS";

/// The statements of a new table: its `CREATE TABLE` and its indexes.
fn create_table(t: &Table, s: &str, out: &mut Phases) -> Result<()> {
    out.create_tables.push(create_in(&t.def.sql, s)?);
    for x in &t.def.indexes {
        let sql = x
            .sql
            .as_deref()
            .ok_or_else(|| invalid(format!("Index {} has no stored definition", x.name)))?;
        out.create_indexes.push(create_in(sql, s)?);
    }
    Ok(())
}

fn drop_statement(what: &str, s: &str, name: &str) -> String {
    format!("DROP {what} {s}{};", quote_ident(name))
}

/// Which objects `phases` writes: all, or one item's (its kind and name).
type Only<'s> = Option<(ObjectKind, &'s str)>;

/// `create_label`, `drop_label` or `replace_label`.
type Label = fn(&str, &str) -> String;

fn wants(only: Only, kind: ObjectKind, name: &str) -> bool {
    only.is_none_or(|(k, n)| k == kind && n.eq_ignore_ascii_case(name))
}

/// What the chosen items (`on` says which ids) of the objects `only` lets through run, by phase.
fn phases(diffs: &Diffs, on: &dyn Fn(&str) -> bool, only: Only) -> Result<Phases> {
    let s = diffs.s.as_str();
    let mut out = Phases::default();
    // Whether the item `label` names for an object is chosen; the label is made only for the
    // objects `only` lets through.
    let chosen = |kind: ObjectKind, label: Label, name: &str| {
        wants(only, kind, name)
            && on(&item_id(
                kind,
                name,
                &label(&kind.word().to_uppercase(), name),
            ))
    };
    let trigger = |label: Label, name: &str| chosen(ObjectKind::Trigger, label, name);
    let view = |label: Label, name: &str| chosen(ObjectKind::View, label, name);
    let table = |label: Label, name: &str| chosen(ObjectKind::Table, label, name);

    let mut gone = HashSet::new();
    for t in &diffs.triggers.old {
        if trigger(drop_label, &t.name) {
            out.drop_triggers
                .push(drop_statement("TRIGGER", s, &t.name));
            gone.insert(t.name.to_ascii_lowercase());
        }
    }
    let mut replaced_triggers = Vec::new();
    for &(x, y) in &diffs.triggers.changed {
        if trigger(replace_label, &y.name) {
            out.drop_triggers
                .push(drop_statement("TRIGGER", s, &y.name));
            gone.insert(y.name.to_ascii_lowercase());
            replaced_triggers.push(x);
        }
    }

    let mut dropped_views: Vec<&Object> = Vec::new();
    for v in &diffs.views.old {
        if view(drop_label, &v.name) {
            dropped_views.push(v);
        }
    }
    let mut replaced_views = Vec::new();
    for &(x, y) in &diffs.views.changed {
        if view(replace_label, &y.name) {
            dropped_views.push(y);
            replaced_views.push(x);
        }
    }
    // The last made first: a view may read the ones before it.
    if dropped_views.len() > 1 {
        let rank: HashMap<&str, usize> = diffs
            .b
            .views
            .iter()
            .enumerate()
            .map(|(i, v)| (v.name.as_str(), i))
            .collect();
        dropped_views.sort_by_key(|v| std::cmp::Reverse(rank.get(v.name.as_str()).copied()));
    }
    for v in &dropped_views {
        out.drop_views.push(drop_statement("VIEW", s, &v.name));
    }

    for t in &diffs.old_tables {
        if table(drop_label, &t.name) {
            out.drop_tables.push(drop_statement("TABLE", s, &t.name));
        }
    }
    for d in diffs
        .tables
        .iter()
        .filter(|d| wants(only, ObjectKind::Table, &d.b.name))
    {
        let label = |l: &str| on(&item_id(ObjectKind::Table, &d.b.name, l));
        change_table(diffs, d, &label, &gone, &mut out)?;
    }
    for t in &diffs.new_tables {
        if table(create_label, &t.name) {
            create_table(t, s, &mut out)?;
        }
    }

    // In A's order: a view may read the ones made before it.
    let made: HashSet<String> = diffs
        .views
        .new
        .iter()
        .filter(|v| view(create_label, &v.name))
        .chain(&replaced_views)
        .map(|v| v.name.to_ascii_lowercase())
        .collect();
    if !made.is_empty() {
        for v in &diffs.a.views {
            if made.contains(&v.name.to_ascii_lowercase()) {
                out.create_views.push(create_in(&v.sql, s)?);
            }
        }
    }
    // Dropping a view drops its triggers: the ones no item drops come back.
    if !replaced_views.is_empty() {
        let remade: HashSet<String> = replaced_views
            .iter()
            .map(|v| v.name.to_ascii_lowercase())
            .collect();
        for t in &diffs.b.triggers {
            if remade.contains(&t.table.to_ascii_lowercase())
                && !gone.contains(&t.name.to_ascii_lowercase())
            {
                out.create_triggers.push(create_in(&t.sql, s)?);
            }
        }
    }
    let made: HashSet<String> = diffs
        .triggers
        .new
        .iter()
        .filter(|t| trigger(create_label, &t.name))
        .chain(&replaced_triggers)
        .map(|t| t.name.to_ascii_lowercase())
        .collect();
    if !made.is_empty() {
        for t in &diffs.a.triggers {
            if made.contains(&t.name.to_ascii_lowercase()) {
                out.create_triggers.push(create_in(&t.sql, s)?);
            }
        }
    }
    Ok(out)
}

fn create_label(what: &str, name: &str) -> String {
    format!("CREATE {what} {}", quote_ident(name))
}

fn drop_label(what: &str, name: &str) -> String {
    format!("DROP {what} {}", quote_ident(name))
}

fn replace_label(what: &str, name: &str) -> String {
    format!("RECREATE {what} {}", quote_ident(name))
}

// --- Planning ---

struct Planner<'a> {
    diffs: &'a Diffs<'a>,
    items: Vec<SyncItem>,
}

impl Planner<'_> {
    /// Adds the item with this label unless one with its id is already there (a table that
    /// repeats a constraint), with the statements it runs alone.
    fn push(
        &mut self,
        object: ObjectKind,
        name: &str,
        kind: ItemKind,
        label: String,
        warnings: Vec<Note>,
        destructive: bool,
    ) -> Result<()> {
        let id = item_id(object, name, &label);
        if self.items.iter().any(|i| i.id == id) {
            return Ok(());
        }
        let alone = phases(self.diffs, &|other| other == id, Some((object, name)))?;
        self.items.push(SyncItem {
            id,
            object,
            name: name.to_string(),
            kind,
            label,
            sql: alone.statements().join("\n"),
            destructive,
            warnings,
        });
        Ok(())
    }

    fn table(&mut self, d: &TableDiff) -> Result<()> {
        let t = d.b.name.as_str();
        let column = |td: &TableDef, name: &str| {
            td.columns
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(name))
                .cloned()
        };
        let (obj, alter) = (ObjectKind::Table, ItemKind::Alter);
        for (i, at) in d.in_b.iter().enumerate() {
            if at.is_some() {
                continue;
            }
            let name = &d.pa.columns[i].name;
            let mut warnings = Vec::new();
            if let Some(c) = column(&d.a.def, name)
                && !c.nullable
                && c.generated.is_none()
                && matches!(c.default, ColumnDefault::Absent | ColumnDefault::Null)
            {
                warnings.push(
                    Note::new(NoteKind::AddNotNull)
                        .with("name", name)
                        .with("table", t),
                );
            }
            self.push(obj, t, alter, d.add_label(i), warnings, false)?;
        }
        for &j in &d.dropped {
            let name = &d.pb.columns[j].name;
            let note = Note::new(NoteKind::DropColumn).with("name", name);
            self.push(obj, t, alter, d.drop_label(j), vec![note], true)?;
        }
        for &i in &d.altered {
            let name = &d.pa.columns[i].name;
            let (Some(x), Some(y)) = (column(&d.a.def, name), column(&d.b.def, name)) else {
                continue;
            };
            let mut warnings = Vec::new();
            let mut destructive = false;
            if x.generated.is_some() && y.generated.is_none() {
                warnings.push(Note::new(NoteKind::RecreateColumn).with("name", name));
                destructive = true;
            } else if x.generated.is_none() && narrows(&y.column_type, &x.column_type) {
                warnings.push(
                    Note::new(NoteKind::NarrowType)
                        .with("name", name)
                        .with("from", type_word(&y.column_type))
                        .with("to", type_word(&x.column_type)),
                );
                destructive = true;
            }
            if y.nullable && !x.nullable {
                warnings.push(
                    Note::new(NoteKind::NotNull)
                        .with("name", name)
                        .with("table", t),
                );
            }
            self.push(obj, t, alter, d.alter_label(i), warnings, destructive)?;
        }
        if d.reordered {
            self.push(obj, t, alter, REORDER.into(), Vec::new(), false)?;
        }
        if let Some((i, _)) = d.primary_key {
            self.push(obj, t, alter, d.primary_key_label(i), Vec::new(), false)?;
        }
        for &i in &d.added_keys {
            self.push(obj, t, alter, d.add_key_label(i), Vec::new(), false)?;
        }
        for &j in &d.dropped_keys {
            let note = Note::new(NoteKind::DropConstraint)
                .with("name", tidy(piece(d.sb(), &d.pb.constraints[j].span)))
                .with("table", t);
            self.push(obj, t, alter, d.drop_key_label(j), vec![note], true)?;
        }
        if d.options {
            self.push(obj, t, alter, d.options_label(), Vec::new(), false)?;
        }
        for &i in &d.created {
            self.push(obj, t, alter, d.create_index_label(i), Vec::new(), false)?;
        }
        for &(i, _) in &d.replaced {
            self.push(obj, t, alter, d.replace_index_label(i), Vec::new(), false)?;
        }
        for &j in &d.removed {
            let note = Note::new(NoteKind::DropIndex)
                .with("name", &d.b.def.indexes[j].name)
                .with("table", t);
            self.push(obj, t, alter, d.drop_index_label(j), vec![note], true)?;
        }
        Ok(())
    }

    /// Views or triggers: new ones are created, B's own dropped, changed ones made again.
    fn objects(&mut self, object: ObjectKind, what: &str, o: &Objects) -> Result<()> {
        for x in &o.new {
            let label = create_label(what, &x.name);
            self.push(object, &x.name, ItemKind::Create, label, Vec::new(), false)?;
        }
        for &(_, y) in &o.changed {
            let label = replace_label(what, &y.name);
            self.push(object, &y.name, ItemKind::Replace, label, Vec::new(), false)?;
        }
        for y in &o.old {
            let note = Note::new(if object == ObjectKind::View {
                NoteKind::DropView
            } else {
                NoteKind::DropTrigger
            })
            .with("name", &y.name);
            let label = drop_label(what, &y.name);
            self.push(object, &y.name, ItemKind::Drop, label, vec![note], true)?;
        }
        Ok(())
    }
}

/// A declared type as the notes show it.
fn type_word(declared: &str) -> String {
    let t = declared.trim();
    if t.is_empty() {
        "none".into()
    } else {
        t.into()
    }
}

/// Every difference between A and B as items.
pub fn plan(a: &SchemaModel, b: &SchemaModel) -> Result<SyncPlan> {
    let diffs = Diffs::new(a, b)?;
    let mut p = Planner {
        diffs: &diffs,
        items: Vec::new(),
    };
    for t in &diffs.new_tables {
        let label = create_label("TABLE", &t.name);
        p.push(
            ObjectKind::Table,
            &t.name,
            ItemKind::Create,
            label,
            Vec::new(),
            false,
        )?;
    }
    for t in &diffs.old_tables {
        let note = Note::new(NoteKind::DropTable).with("name", &t.name);
        let label = drop_label("TABLE", &t.name);
        p.push(
            ObjectKind::Table,
            &t.name,
            ItemKind::Drop,
            label,
            vec![note],
            true,
        )?;
    }
    for d in &diffs.tables {
        p.table(d)?;
    }
    p.objects(ObjectKind::View, "VIEW", &diffs.views)?;
    p.objects(ObjectKind::Trigger, "TRIGGER", &diffs.triggers)?;
    let mut items = p.items;
    // Stable: an object's items keep the order they were made in.
    items.sort_by_cached_key(|i| (i.object, i.name.to_ascii_lowercase()));
    let notes = |side: &str, m: &SchemaModel| {
        m.notes
            .iter()
            .map(|n| n.clone().of_side(side))
            .collect::<Vec<_>>()
    };
    Ok(SyncPlan {
        items,
        notes: [notes("A", a), notes("B", b)].concat(),
    })
}

/// What `apply` runs for the chosen items, and what the script says around it.
pub(crate) struct Script {
    /// Notes and the chosen items' warnings, in English.
    pub warnings: Vec<String>,
    /// Inside the transaction, in order.
    pub statements: Vec<String>,
    /// A table is rebuilt or dropped: foreign keys must not act meanwhile.
    pub tables: bool,
    /// The plan has items, and notes.
    items: bool,
    notes: bool,
}

pub(crate) fn compose(a: &SchemaModel, b: &SchemaModel, selected: &[String]) -> Result<Script> {
    let plan = plan(a, b)?;
    let diffs = Diffs::new(a, b)?;
    let chosen: HashSet<&str> = selected.iter().map(String::as_str).collect();
    let out = phases(&diffs, &|id| chosen.contains(id), None)?;
    let mut warnings: Vec<String> = plan
        .notes
        .iter()
        .chain(
            plan.items
                .iter()
                .filter(|i| chosen.contains(i.id.as_str()))
                .flat_map(|i| &i.warnings),
        )
        .map(Note::english)
        .collect();
    warnings.extend(out.rebuilt.iter().map(|t| {
        format!(
            "Table {t} is rebuilt: its rows are copied into a new table, which takes time and \
             room on a big table."
        )
    }));
    let tables = !out.rebuilt.is_empty() || !out.drop_tables.is_empty();
    Ok(Script {
        warnings,
        statements: out.statements(),
        tables,
        items: !plan.items.is_empty(),
        notes: !plan.notes.is_empty(),
    })
}

/// The script for the items with these ids: warnings as comments, then one transaction with the
/// statements in the order they run.
pub fn script(a: &SchemaModel, b: &SchemaModel, selected: &[String]) -> Result<String> {
    let sc = compose(a, b, selected)?;
    let mut out = String::new();
    for w in &sc.warnings {
        out.push_str("-- WARNING: ");
        out.push_str(&w.replace(['\n', '\r'], " "));
        out.push('\n');
    }
    if !sc.warnings.is_empty() {
        out.push('\n');
    }
    if sc.statements.is_empty() {
        out.push_str(if sc.items {
            "-- Nothing selected."
        } else if sc.notes {
            "-- Nothing else to sync."
        } else {
            "-- Already identical: nothing to sync."
        });
        return Ok(out);
    }
    if sc.tables {
        out.push_str("PRAGMA foreign_keys = OFF;\n");
    }
    out.push_str("BEGIN IMMEDIATE;\n\n");
    out.push_str(&sc.statements.join("\n\n"));
    out.push_str("\n\n");
    if sc.tables {
        out.push_str(&format!("PRAGMA {}foreign_key_check;\n", prefix(&b.schema)));
    }
    out.push_str("COMMIT;");
    if sc.tables {
        out.push_str("\nPRAGMA foreign_keys = ON;");
    }
    Ok(out)
}

// --- The comparison tab's text ---

/// A stored `CREATE TABLE` with a line for each column and table constraint.
fn table_text(sql: &str) -> String {
    let Ok(p) = parse::create_table(sql) else {
        return format!("{};", tidy(sql));
    };
    let start = p.columns.first().map_or(0, |c| c.span.start);
    let lines: Vec<String> = p
        .columns
        .iter()
        .map(|c| &c.span)
        .chain(p.constraints.iter().map(|k| &k.span))
        .map(|r| tidy(piece(sql, r)))
        .collect();
    let tail = tidy(piece(sql, &p.tail));
    format!(
        "{}\n  {}\n){}{tail};",
        tidy(&sql[..start]),
        lines.join(",\n  "),
        if tail.is_empty() { "" } else { " " }
    )
}

/// What the comparison tab shows of a database: each table with its indexes, then views and
/// triggers, by name. `total`: the tables, views and triggers the database holds; past
/// `OBJECT_LIMIT` the model was cut.
pub fn schema_ddl(m: &SchemaModel, total: usize) -> SchemaDdl {
    let by_name = |x: &&Object, y: &&Object| {
        x.name
            .to_ascii_lowercase()
            .cmp(&y.name.to_ascii_lowercase())
    };
    let mut objects: Vec<String> = Vec::new();
    for t in &m.tables {
        let mut lines = vec![table_text(&t.def.sql)];
        let mut indexes: Vec<_> = t.def.indexes.iter().collect();
        indexes.sort_by_cached_key(|x| x.name.to_ascii_lowercase());
        lines.extend(
            indexes
                .iter()
                .filter_map(|x| x.sql.as_deref())
                .map(|x| format!("{};", tidy(x))),
        );
        objects.push(lines.join("\n"));
    }
    for list in [&m.views, &m.triggers] {
        let mut list: Vec<&Object> = list.iter().collect();
        list.sort_by(by_name);
        objects.extend(list.iter().map(|o| format!("{};", o.sql.trim())));
    }
    SchemaDdl {
        ddl: objects.join("\n\n"),
        shown: total.min(OBJECT_LIMIT),
        total,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A database that `sql` made in `main`, as the sync reads it.
    fn model(sql: &str) -> SchemaModel {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(sql).unwrap();
        load::read(&c, "main", OBJECT_LIMIT).unwrap().0
    }

    /// (object name, label, destructive) of each item.
    fn items(p: &SyncPlan) -> Vec<(String, String, bool)> {
        p.items
            .iter()
            .map(|i| (i.name.clone(), i.label.clone(), i.destructive))
            .collect()
    }

    fn ids(p: &SyncPlan, labels: &[&str]) -> Vec<String> {
        labels
            .iter()
            .map(|l| {
                p.items
                    .iter()
                    .find(|i| i.label == *l)
                    .unwrap_or_else(|| panic!("no item {l}: {:?}", items(p)))
                    .id
                    .clone()
            })
            .collect()
    }

    #[test]
    fn spacing_quotes_case_and_comments_are_no_difference() {
        let a = model(
            "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT NOT NULL DEFAULT 'x' COLLATE NOCASE);
             CREATE INDEX t_name ON t (name DESC) WHERE id > 0;
             CREATE VIEW v AS SELECT id FROM t;
             CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END;",
        );
        let b = model(
            "CREATE TABLE \"T\" (\n  \"ID\" integer primary key, -- the key\n  [name] text not null \
             default 'x' collate nocase\n);
             create index T_NAME on T(NAME desc) where ID>0;
             CREATE VIEW \"v\" AS SELECT ID FROM T;
             CREATE TRIGGER tr AFTER INSERT ON t BEGIN select 1; end;",
        );
        let p = plan(&a, &b).unwrap();
        assert!(p.items.is_empty(), "{:?}", items(&p));
        assert_eq!(
            script(&a, &b, &[]).unwrap(),
            "-- Already identical: nothing to sync."
        );
        // A string is data: its case counts.
        let c = model(
            "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT NOT NULL DEFAULT 'X' COLLATE NOCASE)",
        );
        let p = plan(&a, &c).unwrap();
        assert!(
            items(&p)
                .iter()
                .any(|(_, l, _)| l.starts_with("ALTER COLUMN name")),
            "{:?}",
            items(&p)
        );
    }

    #[test]
    fn each_kind_of_difference_is_an_item_and_what_destroys_is_unchecked() {
        let a = model(
            "CREATE TABLE gone_in_b (x);
             CREATE TABLE t (
               id INTEGER PRIMARY KEY,
               qty INTEGER NOT NULL,
               name TEXT COLLATE NOCASE,
               twice INTEGER GENERATED ALWAYS AS (qty * 2),
               extra TEXT,
               CHECK (qty > 0),
               UNIQUE (name)
             ) STRICT;
             CREATE INDEX t_new ON t (extra);
             CREATE INDEX t_changed ON t (qty DESC);
             CREATE TABLE k (a, b, PRIMARY KEY (a, b));
             CREATE VIEW v_new AS SELECT 1;
             CREATE VIEW v_changed AS SELECT id FROM t;
             CREATE TRIGGER tr_new AFTER INSERT ON t BEGIN SELECT 1; END;
             CREATE TRIGGER tr_changed AFTER DELETE ON t BEGIN SELECT 2; END;",
        );
        let b = model(
            "CREATE TABLE only_b (x);
             CREATE TABLE t (
               id INTEGER PRIMARY KEY,
               name TEXT,
               qty TEXT,
               twice INTEGER,
               old TEXT,
               UNIQUE (name)
             );
             CREATE INDEX t_old ON t (old);
             CREATE INDEX t_changed ON t (qty);
             CREATE TABLE k (a, b, PRIMARY KEY (a));
             CREATE VIEW v_old AS SELECT 1;
             CREATE VIEW v_changed AS SELECT id, name FROM t;
             CREATE TRIGGER tr_old AFTER INSERT ON t BEGIN SELECT 1; END;
             CREATE TRIGGER tr_changed AFTER DELETE ON t BEGIN SELECT 3; END;",
        );
        let p = plan(&a, &b).unwrap();
        let s = |n: &str, l: &str, d: bool| (n.to_string(), l.to_string(), d);
        assert_eq!(
            items(&p),
            [
                s("gone_in_b", "CREATE TABLE \"gone_in_b\"", false),
                s("k", "REPLACE PRIMARY KEY (a, b)", false),
                s("only_b", "DROP TABLE \"only_b\"", true),
                s("t", "ADD COLUMN extra TEXT", false),
                s("t", "DROP COLUMN \"old\"", true),
                s("t", "ALTER COLUMN qty INTEGER NOT NULL", true),
                s("t", "ALTER COLUMN name TEXT COLLATE NOCASE", false),
                s(
                    "t",
                    "ALTER COLUMN twice INTEGER GENERATED ALWAYS AS (qty * 2)",
                    true
                ),
                s("t", "REORDER COLUMNS", false),
                s("t", "ADD CHECK (qty > 0)", false),
                s("t", "TABLE OPTIONS STRICT", false),
                s("t", "CREATE INDEX \"t_new\"", false),
                s("t", "RECREATE INDEX \"t_changed\"", false),
                s("t", "DROP INDEX \"t_old\"", true),
                s("v_changed", "RECREATE VIEW \"v_changed\"", false),
                s("v_new", "CREATE VIEW \"v_new\"", false),
                s("v_old", "DROP VIEW \"v_old\"", true),
                s("tr_changed", "RECREATE TRIGGER \"tr_changed\"", false),
                s("tr_new", "CREATE TRIGGER \"tr_new\"", false),
                s("tr_old", "DROP TRIGGER \"tr_old\"", true),
            ]
        );
        let qty = p
            .items
            .iter()
            .find(|i| i.label.starts_with("ALTER COLUMN qty"))
            .unwrap();
        let codes: Vec<NoteKind> = qty.warnings.iter().map(|n| n.code).collect();
        assert_eq!(codes, [NoteKind::NarrowType, NoteKind::NotNull]);
        // Ids stay put when the plan is made again.
        let again = plan(&a, &b).unwrap();
        assert_eq!(
            p.items.iter().map(|i| &i.id).collect::<Vec<_>>(),
            again.items.iter().map(|i| &i.id).collect::<Vec<_>>()
        );
    }

    #[test]
    fn appended_columns_and_free_drops_run_directly_others_rebuild() {
        let b = model(
            "CREATE TABLE t (id INTEGER PRIMARY KEY, a TEXT, old TEXT, kept TEXT);
             CREATE INDEX t_kept ON t (kept);",
        );
        let a = model(
            "CREATE TABLE t (id INTEGER PRIMARY KEY, a TEXT, c TEXT DEFAULT 'x' CHECK (c <> ''), \
             d TEXT DEFAULT (lower('X')));
             CREATE INDEX t_c ON t (c);",
        );
        let p = plan(&a, &b).unwrap();
        let direct = ids(
            &p,
            &[
                "DROP COLUMN \"old\"",
                "ADD COLUMN c TEXT DEFAULT 'x' CHECK (c <> '')",
                "DROP INDEX \"t_kept\"",
                "CREATE INDEX \"t_c\"",
            ],
        );
        let sql = script(&a, &b, &direct).unwrap();
        assert_eq!(
            sql,
            "-- WARNING: Dropping column old deletes its data.\n\
             -- WARNING: Dropping index t_kept of t.\n\n\
             BEGIN IMMEDIATE;\n\n\
             DROP INDEX \"t_kept\";\n\n\
             ALTER TABLE \"t\" DROP COLUMN \"old\";\n\n\
             ALTER TABLE \"t\" ADD COLUMN c TEXT DEFAULT 'x' CHECK (c <> '');\n\n\
             CREATE INDEX t_c ON t (c);\n\n\
             COMMIT;"
        );
        // An expression default is not for ADD COLUMN, nor is dropping an indexed column.
        for label in [
            "ADD COLUMN d TEXT DEFAULT (lower('X'))",
            "DROP COLUMN \"kept\"",
        ] {
            let sql = script(&a, &b, &ids(&p, &[label])).unwrap();
            assert!(sql.contains("CREATE TABLE \"_dbique_rebuild1\""), "{sql}");
            assert!(sql.starts_with("-- WARNING"), "{sql}");
            assert!(sql.contains("PRAGMA foreign_keys = OFF;"), "{sql}");
        }
    }

    #[test]
    fn a_rebuild_takes_a_piece_from_a_only_for_chosen_items() {
        let b = model(
            "CREATE TABLE t (id INTEGER PRIMARY KEY AUTOINCREMENT, a TEXT, b TEXT, d TEXT);
             CREATE INDEX t_d ON t (d);
             CREATE TRIGGER t_ai AFTER INSERT ON t BEGIN SELECT 1; END;",
        );
        let a = model(
            "CREATE TABLE t (id INTEGER PRIMARY KEY AUTOINCREMENT, a INT, b TEXT CHECK (b <> ''), \
             c TEXT, CHECK (id > 0));",
        );
        let p = plan(&a, &b).unwrap();
        let sql = script(&a, &b, &ids(&p, &["ALTER COLUMN a INT"])).unwrap();
        let rebuild = "CREATE TABLE \"_dbique_rebuild1\" (\n  \
                       id INTEGER PRIMARY KEY AUTOINCREMENT,\n  a INT,\n  b TEXT,\n  d TEXT\n);\n\n\
                       INSERT INTO \"_dbique_rebuild1\" (rowid, \"id\", \"a\", \"b\", \"d\")\n  \
                       SELECT rowid, \"id\", \"a\", \"b\", \"d\" FROM \"t\";\n\n\
                       DELETE FROM sqlite_sequence WHERE name = '_dbique_rebuild1';\n\n\
                       INSERT INTO sqlite_sequence (name, seq)\n  \
                       SELECT '_dbique_rebuild1', seq FROM sqlite_sequence WHERE name = 't';\n\n\
                       DROP TABLE \"t\";\n\n\
                       PRAGMA legacy_alter_table = ON;\n\n\
                       ALTER TABLE \"_dbique_rebuild1\" RENAME TO \"t\";\n\n\
                       PRAGMA legacy_alter_table = OFF;\n\n\
                       CREATE INDEX t_d ON t (d);\n\n\
                       CREATE TRIGGER t_ai AFTER INSERT ON t BEGIN SELECT 1; END;";
        assert!(sql.contains(rebuild), "{sql}");
        assert!(
            sql.ends_with("PRAGMA foreign_key_check;\nCOMMIT;\nPRAGMA foreign_keys = ON;"),
            "{sql}"
        );
    }

    #[test]
    fn an_attached_b_is_named_in_every_statement() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(
            "ATTACH ':memory:' AS aux;
             CREATE TABLE aux.t (id INTEGER PRIMARY KEY, a TEXT, gone TEXT);
             CREATE TABLE aux.old (x);
             CREATE VIEW aux.v AS SELECT 2;
             CREATE TRIGGER aux.tr AFTER INSERT ON t BEGIN SELECT 2; END;
             CREATE TABLE main.t (a TEXT, id INTEGER PRIMARY KEY);
             CREATE TABLE main.fresh (x);
             CREATE INDEX main.fresh_x ON fresh (x);
             CREATE VIEW main.v AS SELECT 1;
             CREATE TRIGGER main.tr AFTER INSERT ON t BEGIN SELECT 1; END;",
        )
        .unwrap();
        let a = load::read(&c, "main", OBJECT_LIMIT).unwrap().0;
        let b = load::read(&c, "aux", OBJECT_LIMIT).unwrap().0;
        let p = plan(&a, &b).unwrap();
        let all: Vec<String> = p.items.iter().map(|i| i.id.clone()).collect();
        let sc = compose(&a, &b, &all).unwrap();
        assert!(!sc.statements.is_empty());
        for s in &sc.statements {
            assert!(
                s.contains("\"aux\".") || s.starts_with("PRAGMA legacy_alter_table"),
                "{s}"
            );
        }
        assert!(
            sc.statements
                .contains(&"CREATE TABLE \"aux\".fresh (x);".to_string()),
            "{:?}",
            sc.statements
        );
        assert!(
            sc.statements
                .contains(&"CREATE INDEX \"aux\".fresh_x ON fresh (x);".to_string()),
            "{:?}",
            sc.statements
        );
    }

    #[test]
    fn statements_go_in_the_order_their_objects_need() {
        let b = model(
            "CREATE TABLE t (id INTEGER PRIMARY KEY, a TEXT);
             CREATE VIEW v AS SELECT id FROM t;
             CREATE TRIGGER v_ins INSTEAD OF INSERT ON v BEGIN SELECT 1; END;
             CREATE TRIGGER t_ai AFTER INSERT ON t BEGIN SELECT 1; END;",
        );
        let a = model(
            "CREATE TABLE t (id INTEGER PRIMARY KEY, a INT);
             CREATE VIEW v AS SELECT id, a FROM t;
             CREATE TRIGGER v_ins INSTEAD OF INSERT ON v BEGIN SELECT 1; END;
             CREATE TRIGGER t_ai AFTER INSERT ON t BEGIN SELECT 2; END;",
        );
        let p = plan(&a, &b).unwrap();
        let all: Vec<String> = p.items.iter().map(|i| i.id.clone()).collect();
        let st = compose(&a, &b, &all).unwrap().statements;
        let at = |prefix: &str| {
            st.iter()
                .position(|s| s.starts_with(prefix))
                .unwrap_or_else(|| panic!("no {prefix} in {st:?}"))
        };
        assert!(at("DROP TRIGGER \"t_ai\"") < at("DROP VIEW \"v\""));
        assert!(at("DROP VIEW \"v\"") < at("CREATE TABLE \"_dbique_rebuild1\""));
        assert!(at("CREATE TABLE \"_dbique_rebuild1\"") < at("CREATE VIEW v"));
        // The view's own trigger goes with it and comes back after it; the changed one is A's.
        assert!(at("CREATE VIEW v") < at("CREATE TRIGGER v_ins"));
        assert!(st.contains(&"CREATE TRIGGER t_ai AFTER INSERT ON t BEGIN SELECT 2; END;".into()));
        assert_eq!(
            st.iter()
                .filter(|s| s.starts_with("CREATE TRIGGER t_ai"))
                .count(),
            1,
            "{st:?}"
        );
    }

    #[test]
    fn an_affinity_that_converts_values_narrows() {
        for (from, to) in [
            ("TEXT", "INTEGER"),
            ("VARCHAR(10)", "NUMERIC"),
            ("REAL", "INT"),
            ("INTEGER", "REAL"),
            ("", "INTEGER"),
        ] {
            assert!(narrows(from, to), "{from} -> {to}");
        }
        for (from, to) in [
            ("INTEGER", "TEXT"),
            ("INT", "BIGINT"),
            ("INTEGER", "NUMERIC"),
            ("REAL", ""),
            ("VARCHAR(10)", "VARCHAR(5)"),
            ("INTEGER", "ANY"),
        ] {
            assert!(!narrows(from, to), "{from} -> {to}");
        }
    }

    #[test]
    fn the_comparison_text_puts_each_column_on_a_line() {
        let m = model(
            "CREATE TABLE t (id INTEGER PRIMARY KEY,   name   TEXT, -- note\n CHECK (id > 0)) STRICT;
             CREATE INDEX t_name ON t (name);
             CREATE VIEW v AS SELECT 1;",
        );
        let ddl = schema_ddl(&m, 3);
        assert_eq!(
            ddl.ddl,
            "CREATE TABLE t (\n  id INTEGER PRIMARY KEY,\n  name TEXT,\n  CHECK (id > 0)\n) STRICT;\n\
             CREATE INDEX t_name ON t (name);\n\nCREATE VIEW v AS SELECT 1;"
        );
        assert_eq!((ddl.shown, ddl.total), (3, 3));
    }
}
