//! PostgreSQL schema sync A → B: the statements that make one schema (of any database or server)
//! like another. `load` reads a schema from the catalogs into a `SchemaModel`; `plan` is pure: it
//! diffs two models and lists each change as an item the user can switch off; `script` orders the
//! chosen items so the text runs top to bottom, inside one transaction (PostgreSQL DDL is
//! transactional, so a failing statement changes nothing); `apply` runs it.
//!
//! Both schemas are read with `search_path` set to the schema itself (then `public`), so a name in
//! the same schema reads unqualified and the same structure reads the same text whatever the
//! schemas are called. The script sets that search path for B before its statements, and a lock
//! timeout, so a table someone holds fails the sync instead of queueing behind them (and every
//! query after it).
//! Not synced: comments, triggers, privileges (grants), owners, partitioned and foreign tables,
//! types. A view dropped and created again therefore comes back without the grants B had on it.
//! A view's options (`security_invoker`, `security_barrier`, `check_option`) are synced.

pub mod apply;
pub mod load;
mod notes;
mod sql;
mod types;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::db::postgres::quote_ident;
pub use notes::{Note, NoteKind};
use sql::alter_table;
use types::narrows;

/// Objects the comparison tab's text shows, so a huge schema does not freeze the editor.
const SCHEMA_OBJECT_LIMIT: usize = 2000;

// --- What a schema holds ---

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaModel {
    pub database: String,
    pub schema: String,
    /// In name order.
    pub tables: Vec<Table>,
    /// A view comes after the views it selects from.
    pub views: Vec<View>,
    /// In name order. Sequences behind identity columns are part of their column, not listed.
    pub sequences: Vec<Sequence>,
    /// What the sync leaves alone and why.
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Table {
    pub name: String,
    pub columns: Vec<Column>,
    /// Primary key, unique, foreign key, check and exclusion constraints, in name order.
    pub constraints: Vec<Constraint>,
    /// The indexes no constraint makes, in name order.
    pub indexes: Vec<Index>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    pub name: String,
    #[serde(rename = "type")]
    pub data_type: String,
    pub not_null: bool,
    /// The expression as `pg_get_expr` writes it; none for a generated column.
    pub default: Option<String>,
    pub identity: Option<Identity>,
    /// `GENERATED ALWAYS AS (…) STORED`.
    pub generated: Option<String>,
    /// Only when it is not the type's own.
    pub collation: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Identity {
    Always,
    ByDefault,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConstraintKind {
    Primary,
    Unique,
    Foreign,
    Check,
    Exclusion,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Constraint {
    pub name: String,
    pub kind: ConstraintKind,
    /// What follows `CONSTRAINT name`, from `pg_get_constraintdef`.
    pub def: String,
    /// A foreign key's table, when it is in this schema.
    pub ref_table: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Index {
    pub name: String,
    pub unique: bool,
    /// What follows `ON table`: `USING btree (a) WHERE …`.
    pub tail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewColumn {
    pub name: String,
    #[serde(rename = "type")]
    pub data_type: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub name: String,
    pub materialized: bool,
    /// A materialized view was filled at least once.
    pub populated: bool,
    /// The query as `pg_get_viewdef` writes it.
    pub definition: String,
    /// A plain view's `reloptions` (`security_invoker=true`), in name order.
    #[serde(default)]
    pub options: Vec<String>,
    pub columns: Vec<ViewColumn>,
    /// The tables and views of this schema it reads.
    pub deps: Vec<String>,
    /// The columns of those tables it reads, in order. `column` is empty for a whole row: it
    /// reads every column.
    #[serde(default)]
    pub uses: Vec<ColumnUse>,
    /// A materialized view's indexes.
    pub indexes: Vec<Index>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnUse {
    pub table: String,
    pub column: String,
}

/// Numbers are text: JSON numbers lose the end of a `bigint`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sequence {
    pub name: String,
    #[serde(rename = "type")]
    pub data_type: String,
    pub start: String,
    pub increment: String,
    pub min: String,
    pub max: String,
    pub cache: String,
    pub cycle: bool,
    /// The column of this schema that owns it (and drops it).
    pub owned_by: Option<OwnedBy>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnedBy {
    pub table: String,
    pub column: String,
}

/// `SET LOCAL` of the search path the models are read with and the script runs with.
fn set_path(schema: &str) -> String {
    format!("SET LOCAL search_path TO {}, public;", quote_ident(schema))
}

/// How long a statement of the script waits for a lock on B before it fails.
const LOCK_TIMEOUT: &str = "SET LOCAL lock_timeout = '10s';";

/// What the script starts with after `BEGIN`, and what `apply` runs first in its transaction.
fn preamble(schema: &str) -> String {
    format!("{}\n{LOCK_TIMEOUT}", set_path(schema))
}

// --- The plan ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ObjectKind {
    Table,
    View,
    Sequence,
}

impl ObjectKind {
    fn word(self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::View => "view",
            Self::Sequence => "sequence",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    /// The whole object is new in B.
    Create,
    /// The whole object goes from B.
    Drop,
    /// A column, constraint, index or sequence setting changes.
    Alter,
    /// A view is written again.
    Replace,
}

/// Where a statement goes in the script. What others stand on goes late and what stands on
/// others goes early: views and foreign keys first, then keys and indexes that go, tables and
/// columns that go, sequences and tables that come, columns that change, keys, indexes and
/// foreign keys that come, sequences that go, and views last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Phase {
    DropView,
    DropForeignKey,
    DropKey,
    Rename,
    DropTable,
    DropColumn,
    CreateSequence,
    AlterSequence,
    CreateTable,
    AlterColumn,
    AddKey,
    CreateIndex,
    AddForeignKey,
    DropSequence,
    OwnSequence,
    CreateView,
    CreateViewIndex,
}

/// Order inside a phase: the table, the column or key, and a step of that column.
type Rank = (usize, usize, u8);

#[derive(Debug, Clone)]
struct Step {
    phase: Phase,
    rank: Rank,
    sql: String,
}

fn step(phase: Phase, rank: Rank, sql: String) -> Step {
    Step { phase, rank, sql }
}

/// One change the user can take or leave.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncItem {
    /// Stable across plans of the same two schemas.
    pub id: String,
    /// The table, view or sequence it belongs to: B's name, or A's for one B lacks.
    pub object: ObjectKind,
    pub name: String,
    pub kind: ItemKind,
    pub label: String,
    /// The statements as the script will have them.
    pub sql: String,
    /// Data or a schema object goes away for good: unchecked until the user asks.
    pub destructive: bool,
    pub warnings: Vec<Note>,
    #[serde(skip)]
    steps: Vec<Step>,
}

fn join_sql(steps: &[Step]) -> String {
    steps
        .iter()
        .map(|s| s.sql.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn item(
    object: ObjectKind,
    name: &str,
    kind: ItemKind,
    label: String,
    mut steps: Vec<Step>,
) -> SyncItem {
    steps.sort_by_key(|s| (s.phase, s.rank));
    SyncItem {
        id: format!("{}:{name}:{label}", object.word()),
        object,
        name: name.to_string(),
        kind,
        label,
        sql: join_sql(&steps),
        destructive: false,
        warnings: Vec::new(),
        steps,
    }
}

impl SyncItem {
    fn destructive(mut self, warning: Note) -> Self {
        self.destructive = true;
        self.warnings.push(warning);
        self
    }

    fn noted(mut self, warning: Note) -> Self {
        self.warnings.push(warning);
        self
    }

    /// Statements that have to run with this one, whichever item asks for them. The script
    /// keeps one of each.
    fn also(&mut self, steps: impl IntoIterator<Item = Step>) {
        self.steps.extend(steps);
        self.steps.sort_by_key(|s| (s.phase, s.rank));
        self.sql = join_sql(&self.steps);
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPlan {
    pub items: Vec<SyncItem>,
    /// What the sync leaves alone.
    pub notes: Vec<Note>,
    #[serde(skip)]
    schema: String,
}

// --- Diffing named things ---

struct Diff<'a, T> {
    /// With their index in A.
    only_a: Vec<(usize, &'a T)>,
    /// With their index in B.
    only_b: Vec<(usize, &'a T)>,
    /// With their index in A.
    both: Vec<(usize, &'a T, &'a T)>,
}

fn diff<'a, T>(a: &'a [T], b: &'a [T], name: impl Fn(&T) -> &str) -> Diff<'a, T> {
    let in_b: HashMap<&str, &T> = b.iter().map(|y| (name(y), y)).collect();
    let in_a: HashSet<&str> = a.iter().map(&name).collect();
    let mut out = Diff {
        only_a: Vec::new(),
        only_b: Vec::new(),
        both: Vec::new(),
    };
    for (i, x) in a.iter().enumerate() {
        match in_b.get(name(x)) {
            Some(y) => out.both.push((i, x, y)),
            None => out.only_a.push((i, x)),
        }
    }
    out.only_b = b
        .iter()
        .enumerate()
        .filter(|(_, y)| !in_a.contains(name(y)))
        .collect();
    out
}

/// What it takes to turn B's constraints (or indexes) into A's. A pair that only differs in
/// its name is a rename, not a drop and an add.
struct Changes<'a, T> {
    added: Vec<(usize, &'a T)>,
    dropped: Vec<(usize, &'a T)>,
    /// Same name, other shape: (index in A, A's, B's).
    replaced: Vec<(usize, &'a T, &'a T)>,
    /// Same shape, other name: (index in A, A's, B's).
    renamed: Vec<(usize, &'a T, &'a T)>,
}

fn changes<'a, T>(
    a: &'a [T],
    b: &'a [T],
    name: impl Fn(&T) -> &str,
    same: impl Fn(&T, &T) -> bool,
) -> Changes<'a, T> {
    let d = diff(a, b, name);
    let mut out = Changes {
        added: Vec::new(),
        dropped: Vec::new(),
        replaced: d.both.into_iter().filter(|(_, x, y)| !same(x, y)).collect(),
        renamed: Vec::new(),
    };
    let mut free = d.only_b;
    for (i, x) in d.only_a {
        match free.iter().position(|(_, y)| same(x, y)) {
            Some(at) => out.renamed.push((i, x, free.remove(at).1)),
            None => out.added.push((i, x)),
        }
    }
    out.dropped = free;
    out
}

fn same_index(x: &Index, y: &Index) -> bool {
    x.unique == y.unique && x.tail == y.tail
}

fn is_key(c: &Constraint) -> bool {
    matches!(
        c.kind,
        ConstraintKind::Primary | ConstraintKind::Unique | ConstraintKind::Exclusion
    )
}

/// B's tables whose primary key or unique constraint goes or changes: a foreign key that points
/// at one cannot stay while it does.
fn rekeyed(a: &SchemaModel, b: &SchemaModel) -> HashSet<String> {
    diff(&a.tables, &b.tables, |t| &t.name)
        .both
        .into_iter()
        .filter(|(_, x, y)| {
            let c = changes(
                &x.constraints,
                &y.constraints,
                |c| &c.name,
                |p, q| p.kind == q.kind && p.def == q.def,
            );
            c.dropped.iter().any(|(_, k)| is_key(k)) || c.replaced.iter().any(|(_, _, k)| is_key(k))
        })
        .map(|(_, _, y)| y.name.clone())
        .collect()
}

// --- Planning ---

struct Planner<'a> {
    /// B's schema.
    s: &'a str,
    items: Vec<SyncItem>,
    rekeyed: HashSet<String>,
    /// B's columns that go or change type, by table, with the items that do it: a view that reads
    /// one has to be dropped and made again around that item, and only then.
    altered: HashMap<String, Vec<(String, usize)>>,
}

/// An item of table `t`; each clause is one `ALTER TABLE` statement.
fn alter_item(s: &str, t: &str, label: String, clauses: Vec<(Phase, Rank, String)>) -> SyncItem {
    let steps = clauses
        .into_iter()
        .map(|(phase, rank, clause)| step(phase, rank, alter_table(Some(s), t, &clause)))
        .collect();
    item(ObjectKind::Table, t, ItemKind::Alter, label, steps)
}

/// An item that is one clause, labelled with it.
fn clause_item(s: &str, t: &str, phase: Phase, rank: Rank, clause: String) -> SyncItem {
    alter_item(s, t, clause.clone(), vec![(phase, rank, clause)])
}

fn phases(c: &Constraint) -> (Phase, Phase) {
    match c.kind {
        ConstraintKind::Foreign => (Phase::AddForeignKey, Phase::DropForeignKey),
        _ => (Phase::AddKey, Phase::DropKey),
    }
}

fn own_step(s: &str, q: &Sequence, i: usize) -> Step {
    step(
        Phase::OwnSequence,
        (i, 0, 0),
        sql::sequence_owner(Some(s), q),
    )
}

fn view_index_steps(s: &str, v: &View, i: usize) -> Vec<Step> {
    v.indexes
        .iter()
        .enumerate()
        .map(|(j, x)| {
            step(
                Phase::CreateViewIndex,
                (i, j, 0),
                sql::create_index(Some(s), &v.name, x),
            )
        })
        .collect()
}

/// Every difference between A and B as items.
pub fn plan(a: &SchemaModel, b: &SchemaModel) -> SyncPlan {
    let mut p = Planner {
        s: &b.schema,
        items: Vec::new(),
        rekeyed: rekeyed(a, b),
        altered: HashMap::new(),
    };
    let tables = diff(&a.tables, &b.tables, |t| &t.name);
    for &(n, t) in &tables.only_a {
        p.create_table(n, t);
    }
    for &(n, t) in &tables.only_b {
        p.drop_table(n, t);
    }
    for &(n, x, y) in &tables.both {
        p.table(n, x, y);
    }
    p.sequences(a, b);
    p.views(a, b);
    // Stable: an object's items keep the order they were made in.
    p.items
        .sort_by(|x, y| (x.object, &x.name).cmp(&(y.object, &y.name)));
    let notes = |side: &str, m: &SchemaModel| {
        m.notes
            .iter()
            .map(|n| n.clone().of_side(side))
            .collect::<Vec<_>>()
    };
    SyncPlan {
        items: p.items,
        notes: [notes("A", a), notes("B", b)].concat(),
        schema: b.schema.clone(),
    }
}

impl Planner<'_> {
    fn create_table(&mut self, n: usize, t: &Table) {
        let s = Some(self.s);
        let mut steps = vec![step(Phase::CreateTable, (n, 0, 0), sql::create_table(s, t))];
        let foreign = t
            .constraints
            .iter()
            .filter(|c| c.kind == ConstraintKind::Foreign);
        for (i, c) in foreign.enumerate() {
            steps.push(step(
                Phase::AddForeignKey,
                (n, i, 0),
                alter_table(s, &t.name, &sql::add_constraint(c)),
            ));
        }
        for (i, x) in t.indexes.iter().enumerate() {
            steps.push(step(
                Phase::CreateIndex,
                (n, i, 0),
                sql::create_index(s, &t.name, x),
            ));
        }
        self.items.push(item(
            ObjectKind::Table,
            &t.name,
            ItemKind::Create,
            format!("CREATE TABLE {}", quote_ident(&t.name)),
            steps,
        ));
    }

    fn drop_table(&mut self, n: usize, t: &Table) {
        let s = Some(self.s);
        let mut steps = vec![step(
            Phase::DropTable,
            (n, 0, 0),
            sql::drop_table(s, &t.name),
        )];
        // Its own foreign keys go first, so tables that point at each other drop in any order.
        let foreign = t
            .constraints
            .iter()
            .filter(|c| c.kind == ConstraintKind::Foreign);
        for (i, c) in foreign.enumerate() {
            steps.push(step(
                Phase::DropForeignKey,
                (n, i, 0),
                alter_table(s, &t.name, &sql::drop_constraint(&c.name)),
            ));
        }
        self.items.push(
            item(
                ObjectKind::Table,
                &t.name,
                ItemKind::Drop,
                format!("DROP TABLE {}", quote_ident(&t.name)),
                steps,
            )
            .destructive(Note::new(NoteKind::DropTable).with("name", &t.name)),
        );
    }

    /// The item just pushed drops or retypes `column` of table `t`.
    fn changes_column(&mut self, t: &str, column: &str) {
        let at = self.items.len() - 1;
        self.altered
            .entry(t.to_string())
            .or_default()
            .push((column.to_string(), at));
    }

    fn table(&mut self, n: usize, at: &Table, bt: &Table) {
        let (s, t) = (self.s, bt.name.as_str());
        let in_b: HashMap<&str, &Column> =
            bt.columns.iter().map(|c| (c.name.as_str(), c)).collect();
        let in_a: HashSet<&str> = at.columns.iter().map(|c| c.name.as_str()).collect();
        for (i, ac) in at.columns.iter().enumerate() {
            let Some(bc) = in_b.get(ac.name.as_str()) else {
                let add = clause_item(s, t, Phase::AlterColumn, (n, i, 0), sql::add_column(ac));
                let fills = ac.default.is_some() || ac.identity.is_some() || ac.generated.is_some();
                self.items.push(if ac.not_null && !fills {
                    add.noted(
                        Note::new(NoteKind::AddNotNull)
                            .with("name", &ac.name)
                            .with("table", t),
                    )
                } else {
                    add
                });
                continue;
            };
            self.column(n, i, t, ac, bc);
        }
        for (i, bc) in bt
            .columns
            .iter()
            .enumerate()
            .filter(|(_, c)| !in_a.contains(c.name.as_str()))
        {
            self.items.push(
                clause_item(
                    s,
                    t,
                    Phase::DropColumn,
                    (n, i, 0),
                    sql::drop_column(&bc.name),
                )
                .destructive(Note::new(NoteKind::DropColumn).with("name", &bc.name)),
            );
            self.changes_column(t, &bc.name);
        }
        self.constraints(n, t, &at.constraints, &bt.constraints);
        self.indexes(
            ObjectKind::Table,
            n,
            t,
            &at.indexes,
            &bt.indexes,
            Phase::CreateIndex,
        );
    }

    /// The changes of one column both tables have. Steps of a column run by their last number:
    /// identity and NOT NULL that go (0, 4), default that goes (1), type (2), default that comes
    /// (3), NOT NULL (5) and identity (6) that come.
    fn column(&mut self, n: usize, i: usize, t: &str, a: &Column, b: &Column) {
        let s = self.s;
        let q = quote_ident(&a.name);
        let rank = |sub: u8| (n, i, sub);
        if a.generated != b.generated {
            // A generated column's expression cannot be changed, only the column made again.
            self.items.push(
                alter_item(
                    s,
                    t,
                    format!("RECREATE COLUMN {q}"),
                    vec![
                        (Phase::DropColumn, rank(0), sql::drop_column(&a.name)),
                        (Phase::AlterColumn, rank(0), sql::add_column(a)),
                    ],
                )
                .destructive(Note::new(NoteKind::RecreateColumn).with("name", &a.name)),
            );
            self.changes_column(t, &a.name);
            return;
        }
        if a.data_type != b.data_type || a.collation != b.collation {
            // A default that cannot be cast to the new type stops the change, so it goes first
            // and A's comes back after.
            let mut clauses = Vec::new();
            if b.default.is_some() {
                clauses.push((Phase::AlterColumn, rank(1), sql::drop_default(&a.name)));
            }
            clauses.push((Phase::AlterColumn, rank(2), sql::set_type(a, &b.data_type)));
            if let Some(d) = &a.default {
                clauses.push((Phase::AlterColumn, rank(3), sql::set_default(&a.name, d)));
            }
            let it = alter_item(
                s,
                t,
                format!("ALTER COLUMN {q} TYPE {}", a.data_type),
                clauses,
            );
            self.items.push(if narrows(&b.data_type, &a.data_type) {
                // The statement fails on a value that does not fit, but rounds decimals and
                // fractional seconds, so it is red and unchecked.
                it.destructive(
                    Note::new(NoteKind::NarrowType)
                        .with("name", &a.name)
                        .with("from", &b.data_type)
                        .with("to", &a.data_type),
                )
            } else {
                it.noted(
                    Note::new(NoteKind::ChangeType)
                        .with("name", &a.name)
                        .with("table", t),
                )
            });
            self.changes_column(t, &a.name);
        } else if a.default != b.default {
            self.items.push(match &a.default {
                Some(d) => clause_item(
                    s,
                    t,
                    Phase::AlterColumn,
                    rank(3),
                    sql::set_default(&a.name, d),
                ),
                None => clause_item(
                    s,
                    t,
                    Phase::AlterColumn,
                    rank(1),
                    sql::drop_default(&a.name),
                ),
            });
        }
        if a.not_null != b.not_null {
            let sub = if a.not_null { 5 } else { 4 };
            self.items.push(clause_item(
                s,
                t,
                Phase::AlterColumn,
                rank(sub),
                sql::set_not_null(&a.name, a.not_null),
            ));
        }
        if let Some(clause) = sql::identity(&a.name, b.identity, a.identity) {
            let sub = if a.identity.is_some() { 6 } else { 0 };
            self.items
                .push(clause_item(s, t, Phase::AlterColumn, rank(sub), clause));
        }
    }

    fn constraints(&mut self, n: usize, t: &str, a: &[Constraint], b: &[Constraint]) {
        let s = self.s;
        let ch = {
            let rekeyed = &self.rekeyed;
            changes(
                a,
                b,
                |c| &c.name,
                |x, y| {
                    // A foreign key onto a key that changes is made again with it.
                    x.kind == y.kind
                        && x.def == y.def
                        && !y.ref_table.as_ref().is_some_and(|r| rekeyed.contains(r))
                },
            )
        };
        for (i, c) in ch.added {
            let (add, _) = phases(c);
            self.items
                .push(clause_item(s, t, add, (n, i, 0), sql::add_constraint(c)));
        }
        for (i, c) in ch.dropped {
            let (_, drop) = phases(c);
            self.items.push(
                clause_item(s, t, drop, (n, i, 0), sql::drop_constraint(&c.name)).destructive(
                    Note::new(NoteKind::DropConstraint)
                        .with("name", &c.name)
                        .with("table", t),
                ),
            );
        }
        for (i, x, y) in ch.replaced {
            let (add, drop) = phases(x);
            self.items.push(alter_item(
                s,
                t,
                format!("REPLACE {}", sql::constraint_def(x)),
                vec![
                    (drop, (n, i, 0), sql::drop_constraint(&y.name)),
                    (add, (n, i, 0), sql::add_constraint(x)),
                ],
            ));
        }
        for (i, x, y) in ch.renamed {
            self.items.push(clause_item(
                s,
                t,
                Phase::Rename,
                (n, i, 0),
                sql::rename_constraint(&y.name, &x.name),
            ));
        }
    }

    /// The indexes of a table or materialized view that both sides have; `create` is the phase
    /// that makes them.
    fn indexes(
        &mut self,
        object: ObjectKind,
        n: usize,
        owner: &str,
        a: &[Index],
        b: &[Index],
        create: Phase,
    ) {
        let s = Some(self.s);
        let ch = changes(a, b, |x| &x.name, same_index);
        let one = |kind, label: String, steps| item(object, owner, kind, label, steps);
        for (i, x) in ch.added {
            self.items.push(one(
                ItemKind::Alter,
                format!("CREATE INDEX {}", quote_ident(&x.name)),
                vec![step(create, (n, i, 0), sql::create_index(s, owner, x))],
            ));
        }
        for (i, y) in ch.dropped {
            self.items.push(
                one(
                    ItemKind::Alter,
                    format!("DROP INDEX {}", quote_ident(&y.name)),
                    vec![step(Phase::DropKey, (n, i, 0), sql::drop_index(s, &y.name))],
                )
                .destructive(
                    Note::new(NoteKind::DropIndex)
                        .with("name", &y.name)
                        .with("table", owner),
                ),
            );
        }
        for (i, x, y) in ch.replaced {
            self.items.push(one(
                ItemKind::Alter,
                format!("REPLACE INDEX {}", quote_ident(&x.name)),
                vec![
                    step(Phase::DropKey, (n, i, 0), sql::drop_index(s, &y.name)),
                    step(create, (n, i, 0), sql::create_index(s, owner, x)),
                ],
            ));
        }
        for (i, x, y) in ch.renamed {
            self.items.push(one(
                ItemKind::Alter,
                format!(
                    "RENAME INDEX {} TO {}",
                    quote_ident(&y.name),
                    quote_ident(&x.name)
                ),
                vec![step(
                    Phase::Rename,
                    (n, i, 0),
                    sql::rename_index(s, &y.name, &x.name),
                )],
            ));
        }
    }

    fn sequences(&mut self, a: &SchemaModel, b: &SchemaModel) {
        let s = self.s;
        let d = diff(&a.sequences, &b.sequences, |q| &q.name);
        let object = ObjectKind::Sequence;
        for &(i, q) in &d.only_a {
            let mut steps = vec![step(
                Phase::CreateSequence,
                (i, 0, 0),
                sql::create_sequence(Some(s), q),
            )];
            if q.owned_by.is_some() {
                steps.push(own_step(s, q, i));
            }
            self.items.push(item(
                object,
                &q.name,
                ItemKind::Create,
                format!("CREATE SEQUENCE {}", quote_ident(&q.name)),
                steps,
            ));
        }
        for &(i, q) in &d.only_b {
            self.items.push(
                item(
                    object,
                    &q.name,
                    ItemKind::Drop,
                    format!("DROP SEQUENCE {}", quote_ident(&q.name)),
                    vec![step(
                        Phase::DropSequence,
                        (i, 0, 0),
                        sql::drop_sequence(Some(s), &q.name),
                    )],
                )
                .destructive(Note::new(NoteKind::DropSequence).with("name", &q.name)),
            );
        }
        for &(i, x, y) in &d.both {
            let settings = |q: &'_ Sequence| {
                (
                    q.data_type.clone(),
                    q.start.clone(),
                    q.increment.clone(),
                    q.min.clone(),
                    q.max.clone(),
                    q.cache.clone(),
                    q.cycle,
                )
            };
            if settings(x) != settings(y) {
                self.items.push(item(
                    object,
                    &x.name,
                    ItemKind::Alter,
                    format!("ALTER SEQUENCE {}", quote_ident(&x.name)),
                    vec![step(
                        Phase::AlterSequence,
                        (i, 0, 0),
                        sql::alter_sequence(Some(s), x),
                    )],
                ));
            }
            if x.owned_by != y.owned_by {
                let owner = x.owned_by.as_ref().map_or_else(
                    || "NONE".to_string(),
                    |o| format!("{}.{}", quote_ident(&o.table), quote_ident(&o.column)),
                );
                self.items.push(item(
                    object,
                    &x.name,
                    ItemKind::Alter,
                    format!("ALTER SEQUENCE {} OWNED BY {owner}", quote_ident(&x.name)),
                    vec![own_step(s, x, i)],
                ));
            }
        }
    }

    fn views(&mut self, a: &SchemaModel, b: &SchemaModel) {
        let s = self.s;
        let d = diff(&a.views, &b.views, |v| &v.name);
        let at_b: HashMap<&str, usize> = b
            .views
            .iter()
            .enumerate()
            .map(|(j, v)| (v.name.as_str(), j))
            .collect();
        // B lists a view after the views it reads, so dropping goes the other way round.
        let drop_rank = |name: &str| (b.views.len() - at_b.get(name).copied().unwrap_or(0), 0, 0);

        // Views that go and come back (`recreate`): those that cannot be replaced in place (a
        // materialized view, a changed kind, columns that no longer lead with the same ones),
        // and, round and round, those that read a column that goes or changes type, or a view
        // that is made again. A change of the second kind only needs it when the change is
        // ticked, so it is no item of its own: its statements go with the items that need them,
        // unless the view differs anyway (its query, options or a materialized view's indexes),
        // and so is an item too.
        let mut own: HashSet<String> = HashSet::new();
        for &(_, x, y) in &d.both {
            // Options are no reason to recreate: `CREATE OR REPLACE VIEW` sets them afresh.
            let in_place = !x.materialized && !y.materialized && x.columns.starts_with(&y.columns);
            if (x.materialized != y.materialized || x.definition != y.definition) && !in_place {
                own.insert(y.name.clone());
            }
        }
        let mut recreate = own.clone();
        loop {
            let altered = &self.altered;
            let more: Vec<(&View, &View)> = d
                .both
                .iter()
                .filter(|(_, _, y)| {
                    !recreate.contains(&y.name)
                        && (y.deps.iter().any(|dep| recreate.contains(dep))
                            || y.uses.iter().any(|u| reads_changed(altered, u)))
                })
                .map(|&(_, x, y)| (x, y))
                .collect();
            if more.is_empty() {
                break;
            }
            for (x, y) in more {
                recreate.insert(y.name.clone());
                if x.definition != y.definition
                    || x.options != y.options
                    || (x.materialized && x.indexes != y.indexes)
                {
                    own.insert(y.name.clone());
                }
            }
        }

        let object = ObjectKind::View;
        let word = |v: &View| {
            if v.materialized {
                "MATERIALIZED VIEW"
            } else {
                "VIEW"
            }
        };
        for &(i, v) in &d.only_a {
            let mut steps = vec![step(
                Phase::CreateView,
                (i, 0, 0),
                sql::create_view(Some(s), v, false),
            )];
            steps.extend(view_index_steps(s, v, i));
            self.items.push(item(
                object,
                &v.name,
                ItemKind::Create,
                format!("CREATE {} {}", word(v), quote_ident(&v.name)),
                steps,
            ));
        }
        for &(_, v) in &d.only_b {
            let note = Note::new(if v.materialized {
                NoteKind::DropMatview
            } else {
                NoteKind::DropView
            })
            .with("name", &v.name);
            self.items.push(
                item(
                    object,
                    &v.name,
                    ItemKind::Drop,
                    format!("DROP {} {}", word(v), quote_ident(&v.name)),
                    vec![step(
                        Phase::DropView,
                        drop_rank(&v.name),
                        sql::drop_view(Some(s), v),
                    )],
                )
                .destructive(note),
            );
        }
        // The items that drop and create a view again for a change of its own.
        let mut own_item: HashMap<&str, usize> = HashMap::new();
        for &(i, x, y) in &d.both {
            if own.contains(&y.name) {
                own_item.insert(&y.name, self.items.len());
                self.items.push(
                    item(
                        object,
                        &x.name,
                        ItemKind::Replace,
                        format!("DROP and CREATE {} {}", word(x), quote_ident(&x.name)),
                        again_steps(s, x, y, i, drop_rank(&y.name)),
                    )
                    .noted(Note::new(NoteKind::ViewAgain).with("name", &x.name)),
                );
            } else if x.definition != y.definition || x.options != y.options {
                self.items.push(item(
                    object,
                    &x.name,
                    ItemKind::Replace,
                    format!("CREATE OR REPLACE VIEW {}", quote_ident(&x.name)),
                    vec![step(
                        Phase::CreateView,
                        (i, 0, 0),
                        sql::create_view(Some(s), x, true),
                    )],
                ));
            } else if x.materialized && !recreate.contains(&y.name) {
                self.indexes(
                    object,
                    i,
                    &x.name,
                    &x.indexes,
                    &y.indexes,
                    Phase::CreateViewIndex,
                );
            }
        }

        // Each view made again goes with every item it depends on, whichever of them is ticked.
        let by_name: HashMap<&str, &View> = b.views.iter().map(|v| (v.name.as_str(), v)).collect();
        let mut with: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
        for &(i, x, y) in &d.both {
            if !recreate.contains(&y.name) {
                continue;
            }
            let mut needs = BTreeSet::new();
            needed_by(y, &self.altered, &own_item, &by_name, &recreate, &mut needs);
            for at in needs {
                self.items[at].also(again_steps(s, x, y, i, drop_rank(&y.name)));
                with.entry(at).or_default().push(&y.name);
            }
        }
        for (at, views) in with {
            self.items[at]
                .warnings
                .push(Note::new(NoteKind::ViewsAgain).with("views", views.join(", ")));
        }
    }
}

/// Whether `u` is a column of a table that goes or changes type (`altered`), or the whole row
/// of a table that has such a column.
fn reads_changed(altered: &HashMap<String, Vec<(String, usize)>>, u: &ColumnUse) -> bool {
    altered.get(&u.table).is_some_and(|cols| {
        cols.iter()
            .any(|(c, _)| u.column.is_empty() || *c == u.column)
    })
}

/// The items that `v` (a view of B) cannot stay in place for: those that drop or retype a column
/// it reads, those that make a view it reads again, and what those views need in turn.
fn needed_by(
    v: &View,
    altered: &HashMap<String, Vec<(String, usize)>>,
    own_item: &HashMap<&str, usize>,
    by_name: &HashMap<&str, &View>,
    recreate: &HashSet<String>,
    out: &mut BTreeSet<usize>,
) {
    for u in &v.uses {
        for (column, at) in altered.get(&u.table).into_iter().flatten() {
            if u.column.is_empty() || *column == u.column {
                out.insert(*at);
            }
        }
    }
    for dep in &v.deps {
        out.extend(own_item.get(dep.as_str()));
        if recreate.contains(dep)
            && let Some(dep) = by_name.get(dep.as_str())
        {
            needed_by(dep, altered, own_item, by_name, recreate, out);
        }
    }
}

/// Drops B's `y` and creates A's `x` (position `i` in A) with its indexes.
fn again_steps(s: &str, x: &View, y: &View, i: usize, drop_rank: Rank) -> Vec<Step> {
    let mut steps = vec![
        step(Phase::DropView, drop_rank, sql::drop_view(Some(s), y)),
        step(
            Phase::CreateView,
            (i, 0, 0),
            sql::create_view(Some(s), x, false),
        ),
    ];
    steps.extend(view_index_steps(s, x, i));
    steps
}

// --- The script ---

impl SyncPlan {
    /// Warnings (and notes) and the statements of the items with these ids, in the order they
    /// can run.
    fn statements(&self, selected: &[String]) -> (Vec<String>, Vec<String>) {
        let chosen: HashSet<&str> = selected.iter().map(String::as_str).collect();
        let items: Vec<&SyncItem> = self
            .items
            .iter()
            .filter(|i| chosen.contains(i.id.as_str()))
            .collect();
        let warnings = self
            .notes
            .iter()
            .chain(items.iter().flat_map(|i| &i.warnings))
            .map(Note::english)
            .collect();
        let mut steps: Vec<&Step> = items.iter().flat_map(|i| i.steps.iter()).collect();
        // Stable: the clauses of one column keep the order they were made in.
        steps.sort_by_key(|s| (s.phase, s.rank));
        // An item may carry statements another one needs (a view that goes around a column
        // change): they run once.
        let mut seen = HashSet::new();
        steps.retain(|s| seen.insert((s.phase, s.rank, s.sql.as_str())));
        (warnings, steps.iter().map(|s| s.sql.clone()).collect())
    }

    /// The script for the items with these ids: warnings and notes as comments, then one
    /// transaction with the statements in the order they can run.
    pub fn script(&self, selected: &[String]) -> String {
        let (warnings, statements) = self.statements(selected);
        let mut out = String::new();
        for w in &warnings {
            out.push_str("-- WARNING: ");
            out.push_str(&w.replace(['\n', '\r'], " "));
            out.push('\n');
        }
        if !warnings.is_empty() {
            out.push('\n');
        }
        if statements.is_empty() {
            out.push_str(if !self.items.is_empty() {
                "-- Nothing selected."
            } else if self.notes.is_empty() {
                "-- Already identical: nothing to sync."
            } else {
                "-- Nothing else to sync."
            });
            return out;
        }
        out.push_str(&format!("BEGIN;\n{}\n\n", preamble(&self.schema)));
        out.push_str(&statements.join("\n\n"));
        out.push_str("\n\nCOMMIT;");
        out
    }
}

// --- The comparison tab's text ---

/// What the comparison tab shows: every object of the schema as unqualified `CREATE` text, tables
/// first and then views and sequences, capped at `SCHEMA_OBJECT_LIMIT` objects. Columns are in
/// name order: PostgreSQL cannot reorder them, so their order is no difference to show.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDdl {
    pub ddl: String,
    /// Objects in `ddl`.
    pub shown: usize,
    /// Objects the schema has; more than `shown` when the cap cut the list.
    pub total: usize,
}

pub fn schema_ddl(m: &SchemaModel) -> SchemaDdl {
    let mut objects: Vec<String> = Vec::new();
    for t in &m.tables {
        let mut t = t.clone();
        t.columns.sort_by(|x, y| x.name.cmp(&y.name));
        let mut lines = vec![sql::create_table(None, &t)];
        let foreign = t
            .constraints
            .iter()
            .filter(|c| c.kind == ConstraintKind::Foreign);
        lines.extend(foreign.map(|c| alter_table(None, &t.name, &sql::add_constraint(c))));
        lines.extend(
            t.indexes
                .iter()
                .map(|x| sql::create_index(None, &t.name, x)),
        );
        objects.push(lines.join("\n"));
    }
    for v in &m.views {
        let mut lines = vec![sql::create_view(None, v, false)];
        lines.extend(
            v.indexes
                .iter()
                .map(|x| sql::create_index(None, &v.name, x)),
        );
        objects.push(lines.join("\n"));
    }
    for q in &m.sequences {
        let mut lines = vec![sql::create_sequence(None, q)];
        if q.owned_by.is_some() {
            lines.push(sql::sequence_owner(None, q));
        }
        objects.push(lines.join("\n"));
    }
    let total = objects.len();
    objects.truncate(SCHEMA_OBJECT_LIMIT);
    SchemaDdl {
        shown: objects.len(),
        ddl: objects.join("\n\n"),
        total,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, data_type: &str) -> Column {
        Column {
            name: name.into(),
            data_type: data_type.into(),
            not_null: false,
            default: None,
            identity: None,
            generated: None,
            collation: None,
        }
    }

    fn table(name: &str, columns: Vec<Column>) -> Table {
        Table {
            name: name.into(),
            columns,
            constraints: Vec::new(),
            indexes: Vec::new(),
        }
    }

    fn constraint(name: &str, kind: ConstraintKind, def: &str) -> Constraint {
        Constraint {
            name: name.into(),
            kind,
            def: def.into(),
            ref_table: None,
        }
    }

    fn index(name: &str, tail: &str) -> Index {
        Index {
            name: name.into(),
            unique: false,
            tail: tail.into(),
        }
    }

    fn view(name: &str, definition: &str, columns: &[&str], deps: &[&str]) -> View {
        View {
            name: name.into(),
            materialized: false,
            populated: true,
            definition: definition.into(),
            options: Vec::new(),
            columns: columns
                .iter()
                .map(|c| ViewColumn {
                    name: (*c).into(),
                    data_type: "integer".into(),
                })
                .collect(),
            deps: deps.iter().map(ToString::to_string).collect(),
            uses: Vec::new(),
            indexes: Vec::new(),
        }
    }

    /// `v` reading these columns of tables (`"t.a"`; `"t."` is a whole row).
    fn reading(v: View, columns: &[&str]) -> View {
        View {
            uses: columns
                .iter()
                .map(|c| {
                    let (table, column) = c.split_once('.').unwrap();
                    ColumnUse {
                        table: table.into(),
                        column: column.into(),
                    }
                })
                .collect(),
            ..v
        }
    }

    /// What an item warns of, in English.
    fn said(it: &SyncItem) -> Vec<String> {
        it.warnings.iter().map(Note::english).collect()
    }

    fn sequence(name: &str) -> Sequence {
        Sequence {
            name: name.into(),
            data_type: "bigint".into(),
            start: "1".into(),
            increment: "1".into(),
            min: "1".into(),
            max: "9223372036854775807".into(),
            cache: "1".into(),
            cycle: false,
            owned_by: None,
        }
    }

    fn model(schema: &str, tables: Vec<Table>) -> SchemaModel {
        SchemaModel {
            database: "db".into(),
            schema: schema.into(),
            tables,
            views: Vec::new(),
            sequences: Vec::new(),
            notes: Vec::new(),
        }
    }

    fn labels(p: &SyncPlan) -> Vec<&str> {
        p.items.iter().map(|i| i.label.as_str()).collect()
    }

    fn all(p: &SyncPlan) -> Vec<String> {
        p.items.iter().map(|i| i.id.clone()).collect()
    }

    fn item<'a>(p: &'a SyncPlan, label: &str) -> &'a SyncItem {
        p.items
            .iter()
            .find(|i| i.label == label)
            .unwrap_or_else(|| panic!("no item {label}: {:?}", labels(p)))
    }

    #[test]
    fn identical_schemas_have_nothing_to_sync() {
        let t = table("t", vec![col("id", "integer")]);
        let p = plan(&model("a", vec![t.clone()]), &model("b", vec![t]));
        assert!(p.items.is_empty());
        assert_eq!(p.script(&[]), "-- Already identical: nothing to sync.");
    }

    #[test]
    fn a_table_only_in_a_is_created_with_its_indexes_and_foreign_keys_after_it() {
        let mut orders = table(
            "orders",
            vec![
                Column {
                    not_null: true,
                    identity: Some(Identity::Always),
                    ..col("id", "integer")
                },
                Column {
                    collation: Some("pg_catalog.\"C\"".into()),
                    default: Some("'x'::text".into()),
                    ..col("note", "text")
                },
                Column {
                    generated: Some("GENERATED ALWAYS AS (id * 2) STORED".into()),
                    ..col("twice", "integer")
                },
            ],
        );
        orders.constraints = vec![
            constraint("orders_pkey", ConstraintKind::Primary, "PRIMARY KEY (id)"),
            Constraint {
                ref_table: Some("users".into()),
                ..constraint(
                    "orders_user_fk",
                    ConstraintKind::Foreign,
                    "FOREIGN KEY (id) REFERENCES users(id)",
                )
            },
        ];
        orders.indexes = vec![Index {
            unique: true,
            ..index("orders_note_idx", "USING btree (note)")
        }];
        let p = plan(&model("a", vec![orders]), &model("b", Vec::new()));
        assert_eq!(labels(&p), ["CREATE TABLE \"orders\""]);
        let it = &p.items[0];
        assert_eq!(it.kind, ItemKind::Create);
        assert!(!it.destructive);
        assert_eq!(
            it.sql,
            "CREATE TABLE \"b\".\"orders\" (\n  \
             \"id\" integer GENERATED ALWAYS AS IDENTITY NOT NULL,\n  \
             \"note\" text COLLATE pg_catalog.\"C\" DEFAULT 'x'::text,\n  \
             \"twice\" integer GENERATED ALWAYS AS (id * 2) STORED,\n  \
             CONSTRAINT \"orders_pkey\" PRIMARY KEY (id)\n);\n\
             CREATE UNIQUE INDEX \"orders_note_idx\" ON \"b\".\"orders\" USING btree (note);\n\
             ALTER TABLE \"b\".\"orders\" ADD CONSTRAINT \"orders_user_fk\" FOREIGN KEY (id) REFERENCES users(id);"
        );
    }

    #[test]
    fn a_table_with_no_columns_is_created() {
        let p = plan(
            &model("a", vec![table("e", Vec::new())]),
            &model("b", Vec::new()),
        );
        assert_eq!(p.items[0].sql, "CREATE TABLE \"b\".\"e\" ();");
    }

    #[test]
    fn a_table_only_in_b_is_dropped_after_its_own_foreign_keys_and_is_red() {
        let mut t = table("old", vec![col("id", "integer")]);
        t.constraints = vec![constraint(
            "old_fk",
            ConstraintKind::Foreign,
            "FOREIGN KEY (id) REFERENCES other(id)",
        )];
        let p = plan(&model("a", Vec::new()), &model("b", vec![t]));
        let it = item(&p, "DROP TABLE \"old\"");
        assert!(it.destructive);
        assert_eq!(said(it), ["Dropping table old deletes its data."]);
        assert_eq!(
            it.sql,
            "ALTER TABLE \"b\".\"old\" DROP CONSTRAINT \"old_fk\";\nDROP TABLE \"b\".\"old\";"
        );
    }

    #[test]
    fn columns_are_added_dropped_and_changed() {
        let a = table(
            "t",
            vec![
                col("keep", "integer"),
                Column {
                    not_null: true,
                    ..col("fresh", "text")
                },
                Column {
                    default: Some("0".into()),
                    not_null: true,
                    ..col("n", "bigint")
                },
            ],
        );
        let b = table(
            "t",
            vec![
                col("keep", "integer"),
                col("gone", "integer"),
                Column {
                    default: Some("1".into()),
                    ..col("n", "integer")
                },
            ],
        );
        let p = plan(&model("a", vec![a]), &model("b", vec![b]));
        let add = item(&p, "ADD COLUMN \"fresh\" text NOT NULL");
        assert!(!add.destructive);
        assert_eq!(
            said(add),
            ["Column fresh is NOT NULL without a default: adding it fails when t has rows."]
        );
        let drop = item(&p, "DROP COLUMN \"gone\"");
        assert!(drop.destructive);
        // A default that cannot be cast would stop the type change: it goes and comes back.
        let ty = item(&p, "ALTER COLUMN \"n\" TYPE bigint");
        assert!(!ty.destructive && said(ty).len() == 1);
        assert_eq!(
            ty.sql,
            "ALTER TABLE \"b\".\"t\" ALTER COLUMN \"n\" DROP DEFAULT;\n\
             ALTER TABLE \"b\".\"t\" ALTER COLUMN \"n\" TYPE bigint USING \"n\"::bigint;\n\
             ALTER TABLE \"b\".\"t\" ALTER COLUMN \"n\" SET DEFAULT 0;"
        );
        assert_eq!(
            item(&p, "ALTER COLUMN \"n\" SET NOT NULL").sql,
            "ALTER TABLE \"b\".\"t\" ALTER COLUMN \"n\" SET NOT NULL;"
        );
        assert_eq!(p.items.len(), 4, "{:?}", labels(&p));
    }

    #[test]
    fn defaults_and_not_null_change_on_their_own() {
        let a = table(
            "t",
            vec![
                Column {
                    default: Some("now()".into()),
                    ..col("set", "timestamp with time zone")
                },
                col("unset", "integer"),
                col("nullable", "integer"),
            ],
        );
        let b = table(
            "t",
            vec![
                col("set", "timestamp with time zone"),
                Column {
                    default: Some("1".into()),
                    ..col("unset", "integer")
                },
                Column {
                    not_null: true,
                    ..col("nullable", "integer")
                },
            ],
        );
        let p = plan(&model("a", vec![a]), &model("b", vec![b]));
        assert_eq!(
            item(&p, "ALTER COLUMN \"set\" SET DEFAULT now()").sql,
            "ALTER TABLE \"b\".\"t\" ALTER COLUMN \"set\" SET DEFAULT now();"
        );
        assert_eq!(
            item(&p, "ALTER COLUMN \"unset\" DROP DEFAULT").sql,
            "ALTER TABLE \"b\".\"t\" ALTER COLUMN \"unset\" DROP DEFAULT;"
        );
        assert_eq!(
            item(&p, "ALTER COLUMN \"nullable\" DROP NOT NULL").sql,
            "ALTER TABLE \"b\".\"t\" ALTER COLUMN \"nullable\" DROP NOT NULL;"
        );
    }

    #[test]
    fn identity_is_added_switched_and_dropped_around_the_default_and_not_null() {
        let always = |name: &str| Column {
            not_null: true,
            identity: Some(Identity::Always),
            ..col(name, "integer")
        };
        let by_default = |name: &str| Column {
            not_null: true,
            identity: Some(Identity::ByDefault),
            ..col(name, "integer")
        };
        let a = table(
            "t",
            vec![always("new"), always("switch"), col("off", "integer")],
        );
        let b = table(
            "t",
            vec![
                Column {
                    default: Some("1".into()),
                    ..col("new", "integer")
                },
                by_default("switch"),
                by_default("off"),
            ],
        );
        let p = plan(&model("a", vec![a]), &model("b", vec![b]));
        let script = p.script(&all(&p));
        let at = |s: &str| script.find(s).unwrap_or_else(|| panic!("{s} in {script}"));
        assert!(
            at("ALTER COLUMN \"new\" DROP DEFAULT") < at("ALTER COLUMN \"new\" SET NOT NULL")
                && at("ALTER COLUMN \"new\" SET NOT NULL")
                    < at("ALTER COLUMN \"new\" ADD GENERATED ALWAYS AS IDENTITY"),
            "{script}"
        );
        assert!(script.contains("ALTER COLUMN \"switch\" SET GENERATED ALWAYS;"));
        assert!(
            at("ALTER COLUMN \"off\" DROP IDENTITY") < at("ALTER COLUMN \"off\" DROP NOT NULL"),
            "{script}"
        );
    }

    #[test]
    fn a_changed_generated_expression_makes_the_column_again_and_is_red() {
        let generated = |expr: &str| Column {
            generated: Some(format!("GENERATED ALWAYS AS ({expr}) STORED")),
            ..col("g", "integer")
        };
        let p = plan(
            &model("a", vec![table("t", vec![generated("a + 1")])]),
            &model("b", vec![table("t", vec![generated("a + 2")])]),
        );
        let it = item(&p, "RECREATE COLUMN \"g\"");
        assert!(it.destructive);
        assert_eq!(
            it.sql,
            "ALTER TABLE \"b\".\"t\" DROP COLUMN \"g\";\n\
             ALTER TABLE \"b\".\"t\" ADD COLUMN \"g\" integer GENERATED ALWAYS AS (a + 1) STORED;"
        );
    }

    #[test]
    fn constraints_are_added_dropped_replaced_and_renamed() {
        let mut a = table("t", vec![col("id", "integer")]);
        let mut b = a.clone();
        a.constraints = vec![
            constraint("pk", ConstraintKind::Primary, "PRIMARY KEY (id)"),
            constraint("positive", ConstraintKind::Check, "CHECK ((id > 0))"),
            constraint("fresh", ConstraintKind::Unique, "UNIQUE (id)"),
            constraint("new_name", ConstraintKind::Check, "CHECK ((id < 100))"),
        ];
        b.constraints = vec![
            constraint("pk", ConstraintKind::Primary, "PRIMARY KEY (id)"),
            constraint("positive", ConstraintKind::Check, "CHECK ((id >= 0))"),
            constraint("old", ConstraintKind::Check, "CHECK ((id <> 5))"),
            constraint("old_name", ConstraintKind::Check, "CHECK ((id < 100))"),
        ];
        let p = plan(&model("a", vec![a]), &model("b", vec![b]));
        assert_eq!(
            item(&p, "ADD CONSTRAINT \"fresh\" UNIQUE (id)").sql,
            "ALTER TABLE \"b\".\"t\" ADD CONSTRAINT \"fresh\" UNIQUE (id);"
        );
        let drop = item(&p, "DROP CONSTRAINT \"old\"");
        assert!(drop.destructive);
        assert_eq!(drop.sql, "ALTER TABLE \"b\".\"t\" DROP CONSTRAINT \"old\";");
        assert_eq!(
            item(&p, "REPLACE CONSTRAINT \"positive\" CHECK ((id > 0))").sql,
            "ALTER TABLE \"b\".\"t\" DROP CONSTRAINT \"positive\";\n\
             ALTER TABLE \"b\".\"t\" ADD CONSTRAINT \"positive\" CHECK ((id > 0));"
        );
        assert_eq!(
            item(&p, "RENAME CONSTRAINT \"old_name\" TO \"new_name\"").sql,
            "ALTER TABLE \"b\".\"t\" RENAME CONSTRAINT \"old_name\" TO \"new_name\";"
        );
        assert_eq!(p.items.len(), 4, "{:?}", labels(&p));
    }

    #[test]
    fn a_foreign_key_onto_a_key_that_changes_is_made_again_with_it() {
        let users = |pk: &str| {
            let mut t = table("users", vec![col("id", "integer"), col("code", "text")]);
            t.constraints = vec![constraint("users_pk", ConstraintKind::Primary, pk)];
            t
        };
        let posts = || {
            let mut t = table("posts", vec![col("user_id", "integer")]);
            t.constraints = vec![Constraint {
                ref_table: Some("users".into()),
                ..constraint(
                    "posts_user",
                    ConstraintKind::Foreign,
                    "FOREIGN KEY (user_id) REFERENCES users(id)",
                )
            }];
            t
        };
        let a = model("a", vec![posts(), users("PRIMARY KEY (id, code)")]);
        let b = model("b", vec![posts(), users("PRIMARY KEY (id)")]);
        let p = plan(&a, &b);
        let script = p.script(&all(&p));
        let at = |s: &str| script.find(s).unwrap_or_else(|| panic!("{s} in {script}"));
        // Dropped before the key goes, put back after the new key exists.
        assert!(at("DROP CONSTRAINT \"posts_user\"") < at("DROP CONSTRAINT \"users_pk\""));
        assert!(at("ADD CONSTRAINT \"users_pk\"") < at("ADD CONSTRAINT \"posts_user\""));
    }

    #[test]
    fn indexes_are_created_dropped_replaced_and_renamed() {
        let mut a = table("t", vec![col("x", "integer")]);
        let mut b = a.clone();
        a.indexes = vec![
            index("same", "USING btree (x)"),
            index("fresh", "USING hash (x)"),
            index("changed", "USING btree (x DESC)"),
            index("new_name", "USING gin (x)"),
        ];
        b.indexes = vec![
            index("same", "USING btree (x)"),
            index("stale", "USING btree (x, x)"),
            index("changed", "USING btree (x)"),
            index("old_name", "USING gin (x)"),
        ];
        let p = plan(&model("a", vec![a]), &model("b", vec![b]));
        assert_eq!(
            item(&p, "CREATE INDEX \"fresh\"").sql,
            "CREATE INDEX \"fresh\" ON \"b\".\"t\" USING hash (x);"
        );
        let drop = item(&p, "DROP INDEX \"stale\"");
        assert!(drop.destructive);
        assert_eq!(drop.sql, "DROP INDEX \"b\".\"stale\";");
        assert_eq!(
            item(&p, "REPLACE INDEX \"changed\"").sql,
            "DROP INDEX \"b\".\"changed\";\nCREATE INDEX \"changed\" ON \"b\".\"t\" USING btree (x DESC);"
        );
        assert_eq!(
            item(&p, "RENAME INDEX \"old_name\" TO \"new_name\"").sql,
            "ALTER INDEX \"b\".\"old_name\" RENAME TO \"new_name\";"
        );
        assert_eq!(p.items.len(), 4, "{:?}", labels(&p));
    }

    #[test]
    fn sequences_are_created_dropped_altered_and_re_owned() {
        let mut a = model("a", Vec::new());
        let mut b = model("b", Vec::new());
        let owned = |q: Sequence| Sequence {
            owned_by: Some(OwnedBy {
                table: "t".into(),
                column: "id".into(),
            }),
            ..q
        };
        a.sequences = vec![
            owned(sequence("fresh")),
            Sequence {
                increment: "5".into(),
                cycle: true,
                ..sequence("changed")
            },
            owned(sequence("adopted")),
        ];
        b.sequences = vec![sequence("gone"), sequence("changed"), sequence("adopted")];
        let p = plan(&a, &b);
        assert_eq!(
            item(&p, "CREATE SEQUENCE \"fresh\"").sql,
            "CREATE SEQUENCE \"b\".\"fresh\" AS bigint INCREMENT BY 1 MINVALUE 1 \
             MAXVALUE 9223372036854775807 START WITH 1 CACHE 1 NO CYCLE;\n\
             ALTER SEQUENCE \"b\".\"fresh\" OWNED BY \"b\".\"t\".\"id\";"
        );
        let drop = item(&p, "DROP SEQUENCE \"gone\"");
        assert!(drop.destructive);
        assert_eq!(drop.sql, "DROP SEQUENCE IF EXISTS \"b\".\"gone\";");
        assert_eq!(
            item(&p, "ALTER SEQUENCE \"changed\"").sql,
            "ALTER SEQUENCE \"b\".\"changed\" AS bigint INCREMENT BY 5 MINVALUE 1 \
             MAXVALUE 9223372036854775807 START WITH 1 CACHE 1 CYCLE;"
        );
        assert_eq!(
            item(&p, "ALTER SEQUENCE \"adopted\" OWNED BY \"t\".\"id\"").sql,
            "ALTER SEQUENCE \"b\".\"adopted\" OWNED BY \"b\".\"t\".\"id\";"
        );
        assert_eq!(p.items.len(), 4, "{:?}", labels(&p));
    }

    #[test]
    fn views_are_created_dropped_and_replaced_in_place_when_they_can_be() {
        let mut a = model("a", Vec::new());
        let mut b = model("b", Vec::new());
        a.views = vec![
            view("fresh", " SELECT 1 AS x;", &["x"], &[]),
            view("same", "SELECT 2", &["x"], &[]),
            view("wider", "SELECT 1 AS x, 2 AS y", &["x", "y"], &[]),
        ];
        b.views = vec![
            view("same", "SELECT 2", &["x"], &[]),
            view("stale", "SELECT 3", &["x"], &[]),
            view("wider", "SELECT 1 AS x", &["x"], &[]),
        ];
        let p = plan(&a, &b);
        assert_eq!(
            item(&p, "CREATE VIEW \"fresh\"").sql,
            "CREATE VIEW \"b\".\"fresh\" AS\nSELECT 1 AS x;"
        );
        let drop = item(&p, "DROP VIEW \"stale\"");
        assert!(drop.destructive);
        assert_eq!(drop.sql, "DROP VIEW \"b\".\"stale\";");
        // Same leading columns: replaced where it stands.
        assert_eq!(
            item(&p, "CREATE OR REPLACE VIEW \"wider\"").sql,
            "CREATE OR REPLACE VIEW \"b\".\"wider\" AS\nSELECT 1 AS x, 2 AS y;"
        );
        assert_eq!(p.items.len(), 3, "{:?}", labels(&p));
    }

    #[test]
    fn a_view_that_loses_a_column_is_dropped_and_made_again_with_the_views_on_it() {
        let mut a = model("a", Vec::new());
        let mut b = model("b", Vec::new());
        a.views = vec![
            view("base", "SELECT 1 AS x", &["x"], &[]),
            view("top", "SELECT x FROM base", &["x"], &["base"]),
        ];
        b.views = vec![
            view("base", "SELECT 1 AS x, 2 AS y", &["x", "y"], &[]),
            view("top", "SELECT x FROM base", &["x"], &["base"]),
        ];
        let p = plan(&a, &b);
        // `top` is no item: it goes with `base`, which it reads.
        assert_eq!(labels(&p), ["DROP and CREATE VIEW \"base\""]);
        let base = item(&p, "DROP and CREATE VIEW \"base\"");
        assert!(!base.destructive);
        assert!(base.sql.contains("DROP VIEW \"b\".\"top\""), "{}", base.sql);
        assert!(
            said(base).iter().any(|w| w.ends_with(": top.")),
            "{:?}",
            said(base)
        );
        let script = p.script(&all(&p));
        let at = |s: &str| script.find(s).unwrap_or_else(|| panic!("{s} in {script}"));
        assert!(
            at("DROP VIEW \"b\".\"top\"") < at("DROP VIEW \"b\".\"base\"")
                && at("DROP VIEW \"b\".\"base\"") < at("CREATE VIEW \"b\".\"base\"")
                && at("CREATE VIEW \"b\".\"base\"") < at("CREATE VIEW \"b\".\"top\""),
            "{script}"
        );
    }

    #[test]
    fn a_view_on_a_column_that_changes_type_goes_around_the_change_only_when_it_is_ticked() {
        let a_view = reading(view("v", "SELECT a FROM t", &["a"], &["t"]), &["t.a"]);
        let mut a = model("a", vec![table("t", vec![col("a", "bigint")])]);
        let mut b = model("b", vec![table("t", vec![col("a", "integer")])]);
        a.views = vec![a_view.clone()];
        b.views = vec![a_view];
        let p = plan(&a, &b);
        // The view is the same on both sides: no item of its own.
        assert_eq!(labels(&p), ["ALTER COLUMN \"a\" TYPE bigint"]);
        let alter = &p.items[0];
        assert!(!alter.destructive);
        assert!(
            said(alter)
                .iter()
                .any(|w| w.contains("privileges") && w.ends_with(": v.")),
            "{:?}",
            said(alter)
        );
        let script = p.script(&all(&p));
        let at = |s: &str| script.find(s).unwrap_or_else(|| panic!("{s} in {script}"));
        assert!(
            at("DROP VIEW \"b\".\"v\"") < at("TYPE bigint")
                && at("TYPE bigint") < at("CREATE VIEW \"b\".\"v\""),
            "{script}"
        );
        // Not ticked, not touched.
        assert_eq!(p.script(&[]), "-- Nothing selected.");
    }

    #[test]
    fn a_view_stays_put_when_the_column_that_goes_is_not_one_it_reads() {
        let wide = table("t", vec![col("a", "integer"), col("b", "integer")]);
        let narrow = table("t", vec![col("a", "integer")]);
        let reads_a = reading(view("v", "SELECT a FROM t", &["a"], &["t"]), &["t.a"]);
        let whole_row = reading(view("w", "SELECT t FROM t", &["t"], &["t"]), &["t."]);
        let mut a = model("a", vec![narrow]);
        let mut b = model("b", vec![wide]);
        a.views = vec![reads_a.clone(), whole_row.clone()];
        b.views = vec![reads_a, whole_row];
        let p = plan(&a, &b);
        assert_eq!(labels(&p), ["DROP COLUMN \"b\""]);
        let script = p.script(&all(&p));
        assert!(!script.contains("DROP VIEW \"b\".\"v\""), "{script}");
        // A view of the whole row reads every column.
        assert!(script.contains("DROP VIEW \"b\".\"w\""), "{script}");
    }

    #[test]
    fn two_items_that_need_the_same_view_drop_it_once() {
        let a_view = reading(
            view("v", "SELECT a, b FROM t", &["a", "b"], &["t"]),
            &["t.a", "t.b"],
        );
        let mut a = model(
            "a",
            vec![table("t", vec![col("a", "bigint"), col("b", "bigint")])],
        );
        let mut b = model(
            "b",
            vec![table("t", vec![col("a", "integer"), col("b", "integer")])],
        );
        a.views = vec![a_view.clone()];
        b.views = vec![a_view];
        let p = plan(&a, &b);
        assert_eq!(p.items.len(), 2, "{:?}", labels(&p));
        let script = p.script(&all(&p));
        assert_eq!(
            script.matches("DROP VIEW \"b\".\"v\"").count(),
            1,
            "{script}"
        );
        assert_eq!(
            script.matches("CREATE VIEW \"b\".\"v\"").count(),
            1,
            "{script}"
        );
    }

    #[test]
    fn a_view_made_again_warns_that_its_grants_are_lost() {
        let mut a = model("a", Vec::new());
        let mut b = model("b", Vec::new());
        a.views = vec![view("v", "SELECT 1 AS x", &["x"], &[])];
        b.views = vec![view("v", "SELECT 1 AS x, 2 AS y", &["x", "y"], &[])];
        let p = plan(&a, &b);
        let said = said(item(&p, "DROP and CREATE VIEW \"v\""));
        assert!(
            said.len() == 1 && said[0].contains("privileges") && said[0].contains("not synced"),
            "{said:?}"
        );
        // Replaced in place, the grants stay.
        a.views = vec![view("v", "SELECT 1 AS x, 2 AS y", &["x", "y"], &[])];
        b.views = vec![view("v", "SELECT 1 AS x", &["x"], &[])];
        let p = plan(&a, &b);
        assert!(item(&p, "CREATE OR REPLACE VIEW \"v\"").warnings.is_empty());
    }

    #[test]
    fn view_options_are_written_and_a_change_in_them_replaces_the_view() {
        let with = |options: &[&str]| View {
            options: options.iter().map(ToString::to_string).collect(),
            ..view("v", "SELECT 1 AS x", &["x"], &[])
        };
        let mut a = model("a", Vec::new());
        let mut b = model("b", Vec::new());
        a.views = vec![with(&["check_option=local", "security_invoker=true"])];
        let p = plan(&a, &b);
        assert_eq!(
            item(&p, "CREATE VIEW \"v\"").sql,
            "CREATE VIEW \"b\".\"v\" WITH (check_option=local, security_invoker=true) AS\nSELECT 1 AS x;"
        );
        // Same query, other options: replaced in place, which sets the options afresh.
        b.views = vec![with(&["security_barrier=true"])];
        let p = plan(&a, &b);
        assert_eq!(
            item(&p, "CREATE OR REPLACE VIEW \"v\"").sql,
            "CREATE OR REPLACE VIEW \"b\".\"v\" WITH (check_option=local, security_invoker=true) AS\nSELECT 1 AS x;"
        );
        // Options gone in A: replaced with none.
        a.views = vec![with(&[])];
        let p = plan(&a, &b);
        assert_eq!(
            item(&p, "CREATE OR REPLACE VIEW \"v\"").sql,
            "CREATE OR REPLACE VIEW \"b\".\"v\" AS\nSELECT 1 AS x;"
        );
        b.views = vec![with(&[])];
        assert!(plan(&a, &b).items.is_empty());
    }

    #[test]
    fn a_shorter_column_type_is_red_without_a_cutting_cast() {
        let col_of = |ty: &str| table("t", vec![col("v", ty)]);
        let change = |from: &str, to: &str| {
            plan(
                &model("a", vec![col_of(to)]),
                &model("b", vec![col_of(from)]),
            )
        };
        // Same type, other length: no USING, so a value that is too long fails.
        let p = change("character varying(20)", "character varying(5)");
        let it = item(&p, "ALTER COLUMN \"v\" TYPE character varying(5)");
        assert!(it.destructive);
        assert_eq!(
            said(it),
            [
                "Changing v from character varying(20) to character varying(5) can lose or round values, and fails when one does not fit."
            ]
        );
        assert_eq!(
            it.sql,
            "ALTER TABLE \"b\".\"t\" ALTER COLUMN \"v\" TYPE character varying(5);"
        );
        // Another type: cast to the base type, never to `varchar(5)`, which would cut.
        let p = change("text", "character varying(5)");
        let it = item(&p, "ALTER COLUMN \"v\" TYPE character varying(5)");
        assert!(it.destructive);
        assert_eq!(
            it.sql,
            "ALTER TABLE \"b\".\"t\" ALTER COLUMN \"v\" TYPE character varying(5) USING \"v\"::character varying;"
        );
        let p = change("numeric(10,2)", "numeric(5,2)");
        assert!(item(&p, "ALTER COLUMN \"v\" TYPE numeric(5,2)").destructive);
        let p = change("bigint", "integer");
        let it = item(&p, "ALTER COLUMN \"v\" TYPE integer");
        assert!(it.destructive);
        assert!(it.sql.ends_with("USING \"v\"::integer;"), "{}", it.sql);
        // Longer or wider is plain, ticked, and keeps the rewrite-free statement.
        let p = change("character varying(5)", "character varying(20)");
        let it = item(&p, "ALTER COLUMN \"v\" TYPE character varying(20)");
        assert!(!it.destructive);
        assert!(!it.sql.contains("USING"), "{}", it.sql);
        assert!(!change("integer", "bigint").items[0].destructive);
    }

    #[test]
    fn a_materialized_view_is_made_again_when_its_query_changes_and_keeps_its_indexes() {
        let mv = |query: &str| View {
            materialized: true,
            populated: false,
            indexes: vec![Index {
                unique: true,
                ..index("mv_x", "USING btree (x)")
            }],
            ..view("mv", query, &["x"], &[])
        };
        let mut a = model("a", Vec::new());
        let mut b = model("b", Vec::new());
        a.views = vec![mv("SELECT 2 AS x")];
        b.views = vec![mv("SELECT 1 AS x")];
        let p = plan(&a, &b);
        assert_eq!(
            item(&p, "DROP and CREATE MATERIALIZED VIEW \"mv\"").sql,
            "DROP MATERIALIZED VIEW \"b\".\"mv\";\n\
             CREATE MATERIALIZED VIEW \"b\".\"mv\" AS\nSELECT 2 AS x\nWITH NO DATA;\n\
             CREATE UNIQUE INDEX \"mv_x\" ON \"b\".\"mv\" USING btree (x);"
        );
    }

    #[test]
    fn the_script_runs_in_one_transaction_in_dependency_order() {
        let mut a = model("a", Vec::new());
        let mut b = model("b", Vec::new());
        // A: new table with a foreign key onto a table both have, a new sequence it uses.
        let mut child = table("child", vec![col("id", "integer"), col("p", "integer")]);
        child.constraints = vec![Constraint {
            ref_table: Some("parent".into()),
            ..constraint(
                "child_p",
                ConstraintKind::Foreign,
                "FOREIGN KEY (p) REFERENCES parent(id)",
            )
        }];
        let parent = table("parent", vec![col("id", "integer")]);
        a.tables = vec![child, parent.clone()];
        a.sequences = vec![sequence("s")];
        a.views = vec![view("v", "SELECT 1 AS x", &["x"], &[])];
        b.tables = vec![parent, table("old", vec![col("id", "integer")])];
        let p = plan(&a, &b);
        let script = p.script(&all(&p));
        let at = |s: &str| script.find(s).unwrap_or_else(|| panic!("{s} in {script}"));
        assert!(
            script.contains(
                "\n\nBEGIN;\nSET LOCAL search_path TO \"b\", public;\nSET LOCAL lock_timeout = '10s';\n\n"
            ),
            "{script}"
        );
        assert!(script.ends_with("\n\nCOMMIT;"));
        assert!(
            at("DROP TABLE") < at("CREATE SEQUENCE")
                && at("CREATE SEQUENCE") < at("CREATE TABLE")
                && at("CREATE TABLE") < at("ADD CONSTRAINT \"child_p\"")
                && at("ADD CONSTRAINT \"child_p\"") < at("CREATE VIEW"),
            "{script}"
        );
    }

    #[test]
    fn only_the_chosen_items_run_and_warnings_head_the_script() {
        let a = model(
            "a",
            vec![table(
                "t",
                vec![Column {
                    not_null: true,
                    ..col("n", "integer")
                }],
            )],
        );
        let b = model("b", vec![table("t", Vec::new()), table("old", Vec::new())]);
        let p = plan(&a, &b);
        let add = item(&p, "ADD COLUMN \"n\" integer NOT NULL").id.clone();
        let script = p.script(&[add]);
        assert!(
            script.starts_with("-- WARNING: Column n is NOT NULL"),
            "{script}"
        );
        assert!(!script.contains("DROP TABLE"));
        assert_eq!(p.script(&[]), "-- Nothing selected.");
    }

    #[test]
    fn item_ids_are_unique_and_notes_name_their_side() {
        let mut a = model("a", vec![table("t", vec![col("x", "integer")])]);
        let mut b = model("b", vec![table("t", vec![col("y", "integer")])]);
        a.notes = vec![Note::new(NoteKind::Partition).with("name", "p")];
        b.sequences = vec![sequence("s")];
        let p = plan(&a, &b);
        let ids = all(&p);
        let unique: HashSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "{ids:?}");
        assert_eq!(
            p.notes.iter().map(Note::english).collect::<Vec<_>>(),
            ["A: Partition p is left out."]
        );
        assert_eq!(p.notes[0].params["side"], "A");
    }

    #[test]
    fn the_models_round_trip_through_json_with_bigint_limits_intact() {
        let mut m = model("a", vec![table("t", vec![col("id", "integer")])]);
        m.sequences = vec![sequence("s")];
        let json = serde_json::to_string(&m).unwrap();
        assert!(json.contains("\"max\":\"9223372036854775807\""), "{json}");
        let back: SchemaModel = serde_json::from_str(&json).unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn the_comparison_text_lists_columns_by_name() {
        let t = table("t", vec![col("b", "integer"), col("a", "text")]);
        let d = schema_ddl(&model("a", vec![t]));
        assert_eq!(
            d.ddl,
            "CREATE TABLE \"t\" (\n  \"a\" text,\n  \"b\" integer\n);"
        );
    }

    #[test]
    fn the_comparison_text_is_unqualified() {
        let mut t = table("t", vec![col("id", "integer")]);
        t.indexes = vec![index("t_idx", "USING btree (id)")];
        let mut m = model("a", vec![t]);
        m.views = vec![view("v", "SELECT id FROM t", &["id"], &["t"])];
        m.sequences = vec![sequence("s")];
        let d = schema_ddl(&m);
        assert_eq!((d.shown, d.total), (3, 3));
        assert!(d.ddl.starts_with("CREATE TABLE \"t\" (\n  \"id\" integer\n);\nCREATE INDEX \"t_idx\" ON \"t\" USING btree (id);\n\nCREATE VIEW \"v\" AS\nSELECT id FROM t;"), "{}", d.ddl);
        assert!(d.ddl.ends_with("NO CYCLE;"));
    }
}
