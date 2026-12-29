//! Schema sync A → B: the statements that make database B (or one table or view of
//! it) like database A. `load::schema_defs` reads a database with a few information_schema
//! queries (plus one `SHOW CREATE` per view, and per table when the `CREATE` text is wanted).
//! `plan` is pure: it diffs every table both sides have with `alter::diff` (B as current, A as
//! desired), compares foreign keys and views, and lists each change as an item the user can
//! switch off. `script` orders the chosen items so the text runs top to bottom; `apply` runs it.

pub mod apply;
pub mod load;

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::alter::{self, TableDef};
use super::sql::table_ref;
use crate::db::mysql::quote_ident;
use crate::error::{AppError, Result};

/// Referential actions MySQL accepts.
const FK_ACTIONS: [&str; 5] = [
    "RESTRICT",
    "CASCADE",
    "SET NULL",
    "NO ACTION",
    "SET DEFAULT",
];

// --- What a database holds ---

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKeyDef {
    pub name: String,
    pub columns: Vec<String>,
    /// `None` for the table's own database; only another database is named.
    #[serde(default)]
    pub ref_schema: Option<String>,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    pub on_update: String,
    pub on_delete: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableSchema {
    pub name: String,
    pub def: TableDef,
    #[serde(default)]
    pub foreign_keys: Vec<ForeignKeyDef>,
    /// `SHOW CREATE TABLE` without the AUTO_INCREMENT counter. Only read for side A, where a table
    /// B lacks is created from it.
    #[serde(default)]
    pub create_sql: String,
    /// MariaDB only: the `CHECK`s that are no part of a column, as (name, expression).
    #[serde(default)]
    pub checks: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewSchema {
    pub name: String,
    /// `SHOW CREATE VIEW` without the DEFINER.
    pub create_sql: String,
}

/// A MariaDB sequence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequenceSchema {
    pub name: String,
    /// `SHOW CREATE SEQUENCE`; empty when only picked tables were read.
    #[serde(default)]
    pub create_sql: String,
}

impl SequenceSchema {
    /// The settings alone: neither the name nor the storage engine makes numbers differ.
    fn settings(&self) -> &str {
        let sql = &self.create_sql;
        let rest = &sql[skip_name(sql, sql.find('`').unwrap_or(sql.len()))..];
        rest.split(" ENGINE=").next().unwrap_or(rest)
    }
}

/// A table that could not be read into a `TableDef`; the sync leaves it alone on both sides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Skipped {
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDefs {
    pub database: String,
    /// In name order.
    pub tables: Vec<TableSchema>,
    /// In creation order: a view comes after the views it selects from.
    pub views: Vec<ViewSchema>,
    /// Every sequence of the database, also when only picked tables were read.
    #[serde(default)]
    pub sequences: Vec<SequenceSchema>,
    #[serde(default)]
    pub skipped: Vec<Skipped>,
    /// The server's collations, lower-cased: what B cannot take. Empty when unknown.
    #[serde(default)]
    pub collations: Vec<String>,
    /// The server keeps column SRIDs (MySQL 5.7 does not).
    #[serde(default)]
    pub srids: bool,
    /// The server keeps `DESC` index parts (MySQL 5.7 and MariaDB before 10.8 do not).
    #[serde(default)]
    pub desc_indexes: bool,
    /// The server is MariaDB: it has sequences, and `CHECK`s that are part of a column.
    #[serde(default)]
    pub mariadb: bool,
}

// --- The plan ---

/// A pairing the user made: B's column `from` is the same column as A's `to`, renamed.
#[derive(Debug, Clone, Deserialize)]
pub struct ColumnPair {
    /// The table, by B's name.
    pub table: String,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncOptions {
    /// Compare this table (or view) of A with this one of B, whatever they are called; `None`
    /// compares the whole databases.
    #[serde(default)]
    pub pair: Option<(String, String)>,
    #[serde(default)]
    pub renames: Vec<ColumnPair>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Create,
    Drop,
    Alter,
    Replace,
}

/// Where a statement goes in the script. Foreign keys are let go first and put back last, so
/// tables can be created, dropped and changed in any order in between. `Alter` runs after the
/// drops (a dropped table's keys may stand on a column it removes) and before the creates (a new
/// table's inline keys may point at a column or index it adds). Sequences come first: a column
/// default may take its value from one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    CreateSequence,
    DropView,
    DropForeignKey,
    DropTable,
    Alter,
    CreateTable,
    AddForeignKey,
    CreateView,
}

#[derive(Debug)]
struct Step {
    phase: Phase,
    /// Order inside the phase.
    rank: usize,
    /// For `Alter`, the table whose `ALTER` takes `sql` as one more clause.
    table: String,
    sql: String,
}

/// One change the user can take or leave.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncItem {
    /// Stable across plans of the same two databases, so a choice survives a new pairing.
    pub id: String,
    /// The table, view or sequence it belongs to: B's name, or A's for one B lacks.
    pub table: String,
    pub view: bool,
    pub kind: ItemKind,
    pub label: String,
    /// The statement as the script will have it.
    pub sql: String,
    /// Data or a schema object goes away for good: unchecked until the user asks.
    pub destructive: bool,
    pub warning: Option<String>,
    /// B lacks what the statement needs (a collation), so the server would refuse it: unchecked
    /// until the user asks.
    pub blocked: bool,
    #[serde(skip)]
    steps: Vec<Step>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnBrief {
    pub name: String,
    pub column_type: String,
    /// Equal for two types the sync treats as the same (`int` and `int(11)`).
    pub type_key: String,
}

/// A table with columns only in A and columns only in B: some of them may be one column renamed.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameChoices {
    pub table: String,
    pub only_a: Vec<ColumnBrief>,
    pub only_b: Vec<ColumnBrief>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPlan {
    pub items: Vec<SyncItem>,
    pub renames: Vec<RenameChoices>,
    /// What the sync could not handle (tables left out and why).
    pub notes: Vec<String>,
    #[serde(skip)]
    database: String,
    /// Tables to create or drop refer to each other in a cycle.
    #[serde(skip)]
    cyclic: bool,
}

type TablePair<'a> = (Option<&'a TableSchema>, Option<&'a TableSchema>);
type ViewPair<'a> = (Option<&'a ViewSchema>, Option<&'a ViewSchema>);

/// What to compare: tables, views, and the sequences B lacks.
type Objects<'a> = (
    Vec<TablePair<'a>>,
    Vec<ViewPair<'a>>,
    Vec<&'a SequenceSchema>,
);

fn key(name: &str) -> String {
    name.to_lowercase()
}

fn one_line(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

fn invalid(why: impl std::fmt::Display) -> AppError {
    AppError::invalid(why)
}

/// End of the `` `schema`.`name` `` (or `` `name` ``) that starts at `from`.
fn skip_name(s: &str, from: usize) -> usize {
    let bytes = s.as_bytes();
    let mut i = from;
    while bytes.get(i) == Some(&b'`') {
        i += 1;
        while i < bytes.len() {
            if bytes[i] != b'`' {
                i += 1;
            } else if bytes.get(i + 1) == Some(&b'`') {
                i += 2;
            } else {
                break;
            }
        }
        i += 1;
        if bytes.get(i) == Some(&b'.') {
            i += 1;
        } else {
            break;
        }
    }
    i.min(s.len())
}

/// `CREATE TABLE `t` (…)` as `CREATE TABLE `db`.`t` (…);`; `kind` is `TABLE` or `SEQUENCE`.
fn qualify_create(kind: &str, sql: &str, db: &str, name: &str) -> Result<String> {
    let rest = sql
        .trim()
        .strip_prefix("CREATE ")
        .and_then(|s| s.strip_prefix(kind)?.strip_prefix(' '))
        .ok_or_else(|| invalid(format!("The CREATE statement of {name} was not loaded")))?;
    let at = skip_name(rest, 0);
    Ok(format!(
        "CREATE {kind} {}{};",
        table_ref(Some(db), name),
        &rest[at..]
    ))
}

/// A view's `CREATE` taken apart at its name: what comes before the name, and what follows it
/// with the tables of `from_db` renamed to `to_db`. `SHOW CREATE VIEW` writes the tables of the
/// current database without a qualifier (8.0) or all of them qualified (5.7, MariaDB, or another
/// current database): both read the same here.
fn view_parts(sql: &str, from_db: &str, to_db: &str) -> Result<(String, String)> {
    const KEYWORD: &str = " VIEW ";
    let at = sql
        .find(KEYWORD)
        .map(|n| n + KEYWORD.len())
        .ok_or_else(|| invalid("Not a CREATE VIEW statement"))?;
    let rest = sql[skip_name(sql, at)..].trim_end();
    let rest = if from_db == to_db {
        rest.to_string()
    } else {
        requalify(rest, from_db, to_db)
    };
    Ok((sql[..at].to_string(), rest))
}

/// `body` with each `` `from`. `` qualifier made `` `to`. ``; string literals, other quoted names
/// and comments stay as they are.
fn requalify(body: &str, from: &str, to: &str) -> String {
    replace_qualifier(body, from, &format!("{}.", quote_ident(to)))
}

/// `body` without its `` `db`. `` qualifiers. MariaDB names the database of a sequence in a column
/// default (``nextval(`db`.`seq`)``), so a table made elsewhere would go on using that one.
pub(in crate::db::mysql) fn unqualify(body: &str, db: &str) -> String {
    replace_qualifier(body, db, "")
}

fn replace_qualifier(body: &str, from: &str, to: &str) -> String {
    let from = quote_ident(from);
    let bytes = body.as_bytes();
    let mut out = String::with_capacity(body.len());
    let (mut i, mut copied) = (0, 0);
    while i < bytes.len() {
        match bytes[i] {
            q @ (b'\'' | b'"') => i = skip_quoted(bytes, i, q, true),
            b'`' => {
                let end = skip_quoted(bytes, i, b'`', false);
                if body[i..end] == from && bytes.get(end) == Some(&b'.') {
                    out.push_str(&body[copied..i]);
                    out.push_str(to);
                    copied = end + 1;
                }
                i = end;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = body[i + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |n| i + 2 + n + 2);
            }
            _ => i += 1,
        }
    }
    out.push_str(&body[copied..]);
    out
}

/// One past the closing quote of the quoted text that opens at `at`. A doubled quote stays
/// inside, and with `escapes` so does a character after a backslash.
pub(super) fn skip_quoted(bytes: &[u8], at: usize, quote: u8, escapes: bool) -> usize {
    let mut i = at + 1;
    while i < bytes.len() {
        if escapes && bytes[i] == b'\\' {
            i += 2;
        } else if bytes[i] != quote {
            i += 1;
        } else if bytes.get(i + 1) == Some(&quote) {
            i += 2;
        } else {
            return i + 1;
        }
    }
    bytes.len()
}

/// The collations `sql` names after `COLLATE` (`COLLATE x`, `COLLATE=x`), lower-cased.
fn collations_in(sql: &str) -> Vec<String> {
    let lower = sql.to_ascii_lowercase();
    let mut out: Vec<String> = Vec::new();
    for (at, word) in lower.match_indices("collate") {
        let rest = &lower[at + word.len()..];
        if lower[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            || !rest.starts_with([' ', '=', '\n', '\t'])
        {
            continue;
        }
        let name: String = rest
            .trim_start_matches([' ', '=', '\n', '\t'])
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// `target`'s server does not have this collation.
fn lacks(target: &SchemaDefs, collation: &str) -> bool {
    !target.collations.is_empty()
        && !target
            .collations
            .iter()
            .any(|c| c.eq_ignore_ascii_case(collation))
}

/// Why B's server would refuse `sql`: a collation it does not have.
fn refused(sql: &str, target: &SchemaDefs) -> Option<String> {
    let missing: Vec<String> = collations_in(sql)
        .into_iter()
        .filter(|c| lacks(target, c))
        .collect();
    (!missing.is_empty()).then(|| {
        format!(
            "B has no collation {}; the server would refuse this statement.",
            missing.join(", ")
        )
    })
}

/// The view `sql` as `to_db.name`, for B.
fn view_statement(sql: &str, from_db: &str, to_db: &str, name: &str) -> Result<String> {
    let (head, rest) = view_parts(sql, from_db, to_db)?;
    Ok(format!("{head}{}{rest}", table_ref(Some(to_db), name)))
}

/// Rank of each table so that it comes after the tables its foreign keys point at (`tables` are in
/// name order); tables in a cycle follow in name order, and the flag says there was one.
fn fk_order(tables: &[&TableSchema]) -> (Vec<usize>, bool) {
    let index: HashMap<&str, usize> = tables
        .iter()
        .enumerate()
        .map(|(i, t)| (t.name.as_str(), i))
        .collect();
    let deps: Vec<Vec<usize>> = tables
        .iter()
        .enumerate()
        .map(|(i, t)| {
            t.foreign_keys
                .iter()
                .filter(|f| f.ref_schema.is_none())
                .filter_map(|f| index.get(f.ref_table.as_str()).copied())
                .filter(|&j| j != i)
                .collect()
        })
        .collect();
    let mut rank = vec![usize::MAX; tables.len()];
    let mut cyclic = false;
    // ponytail: quadratic in the table count; a real topological sort if thousands matter.
    for next in 0..tables.len() {
        let ready = (0..tables.len())
            .find(|&i| rank[i] == usize::MAX && deps[i].iter().all(|&j| rank[j] != usize::MAX));
        let i = match ready {
            Some(i) => i,
            None => {
                cyclic = true;
                match (0..tables.len()).find(|&i| rank[i] == usize::MAX) {
                    Some(i) => i,
                    None => break,
                }
            }
        };
        rank[i] = next;
    }
    (rank, cyclic)
}

// --- Foreign keys ---

fn drop_fk_sql(db: &str, table: &str, fk: &ForeignKeyDef) -> String {
    format!(
        "ALTER TABLE {}\n  DROP FOREIGN KEY {};",
        table_ref(Some(db), table),
        quote_ident(&fk.name)
    )
}

/// `own` is the table's name on A and on B: a key that points at its own table keeps doing so.
fn add_fk_sql(db: &str, table: &str, fk: &ForeignKeyDef, own: (&str, &str)) -> Result<String> {
    let rule = |action: &str, what: &str| -> Result<String> {
        let action = action.trim().to_ascii_uppercase();
        if !FK_ACTIONS.contains(&action.as_str()) {
            return Err(invalid(format!(
                "Foreign key {}: {what} {action:?} is not accepted",
                fk.name
            )));
        }
        // NO ACTION is what an absent clause means, and SHOW CREATE TABLE leaves it out too.
        Ok(if action == "NO ACTION" {
            String::new()
        } else {
            format!(" {what} {action}")
        })
    };
    let target = if fk.ref_schema.is_none() && fk.ref_table == own.0 {
        own.1
    } else {
        &fk.ref_table
    };
    Ok(format!(
        "ALTER TABLE {}\n  ADD CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {} ({}){}{};",
        table_ref(Some(db), table),
        quote_ident(&fk.name),
        alter::quoted_list(&fk.columns),
        table_ref(Some(fk.ref_schema.as_deref().unwrap_or(db)), target),
        alter::quoted_list(&fk.ref_columns),
        rule(&fk.on_delete, "ON DELETE")?,
        rule(&fk.on_update, "ON UPDATE")?,
    ))
}

/// `RESTRICT` and `NO ACTION` do the same in InnoDB, and the server reports either.
fn rule_key(action: &str) -> String {
    let action = action.trim().to_ascii_uppercase();
    if action == "RESTRICT" {
        "NO ACTION".into()
    } else {
        action
    }
}

/// What the ALTERs of all tables did to names, for comparing foreign keys.
struct Ctx<'a> {
    /// B's database.
    db: &'a str,
    /// B's table → (B's column, lower-cased → the column of A it becomes).
    renames: HashMap<String, HashMap<String, String>>,
    /// B's table → its columns (lower-cased) that an ALTER rewrites.
    rewritten: HashMap<String, HashSet<String>>,
}

impl Ctx<'_> {
    /// B's column of `table`, as A calls it once the sync is through.
    fn renamed(&self, table: &str, column: &str) -> String {
        self.renames
            .get(table)
            .and_then(|m| m.get(&key(column)))
            .cloned()
            .unwrap_or_else(|| column.to_string())
    }

    fn rewrites(&self, table: &str, column: &str) -> bool {
        self.rewritten
            .get(table)
            .is_some_and(|s| s.contains(&key(column)))
    }

    /// Whether `fb`, a key of B's `table`, says what `fa`, a key of A's table, says once B's
    /// columns have their A names: everything but the key's name.
    fn same_fk(
        &self,
        table: &str,
        own: (&str, &str),
        fb: &ForeignKeyDef,
        fa: &ForeignKeyDef,
    ) -> bool {
        // `None`: the key points at its own table, whatever that is called.
        let target = |fk: &ForeignKeyDef, own: &str| {
            (fk.ref_schema.is_some() || fk.ref_table != own).then(|| key(&fk.ref_table))
        };
        let same_names = |mine: &[String], theirs: &[String], owner: &str| {
            mine.len() == theirs.len()
                && mine
                    .iter()
                    .zip(theirs)
                    .all(|(x, y)| key(&self.renamed(owner, x)) == key(y))
        };
        // The columns the key points at are renamed by the pairs of the table it points at.
        let ref_owner = fb.ref_table.as_str();
        same_names(&fb.columns, &fa.columns, table)
            && fb.ref_schema.as_deref().map(key) == fa.ref_schema.as_deref().map(key)
            && target(fb, own.1) == target(fa, own.0)
            && same_names(&fb.ref_columns, &fa.ref_columns, ref_owner)
            && rule_key(&fb.on_update) == rule_key(&fa.on_update)
            && rule_key(&fb.on_delete) == rule_key(&fa.on_delete)
    }

    /// A column this key stands on gets rewritten, or one it points at.
    fn touched(&self, table: &str, fk: &ForeignKeyDef) -> bool {
        fk.columns.iter().any(|c| self.rewrites(table, c))
            || (fk.ref_schema.is_none()
                && fk
                    .ref_columns
                    .iter()
                    .any(|c| self.rewrites(&fk.ref_table, c)))
    }
}

fn describe_fk(fk: &ForeignKeyDef) -> String {
    format!(
        "FOREIGN KEY {} ({}) REFERENCES {} ({})",
        quote_ident(&fk.name),
        alter::quoted_list(&fk.columns),
        quote_ident(&fk.ref_table),
        alter::quoted_list(&fk.ref_columns)
    )
}

/// The items for the foreign keys of one table both sides have.
fn foreign_key_items(
    a: &TableSchema,
    b: &TableSchema,
    ctx: &Ctx,
    rank: usize,
) -> Result<Vec<SyncItem>> {
    let own = (a.name.as_str(), b.name.as_str());
    let table = b.name.as_str();
    let (a_keys, b_keys) = (&a.foreign_keys, &b.foreign_keys);
    // Keys are paired by name first, then by what they say, so a key that only has another name
    // is replaced rather than dropped and added as two things.
    let mut taken = vec![false; b_keys.len()];
    let mut partner: Vec<Option<usize>> = vec![None; a_keys.len()];
    for (i, fa) in a_keys.iter().enumerate() {
        if let Some(j) = b_keys.iter().position(|fb| key(&fb.name) == key(&fa.name)) {
            partner[i] = Some(j);
            taken[j] = true;
        }
    }
    for (i, fa) in a_keys.iter().enumerate() {
        if partner[i].is_none()
            && let Some(j) =
                (0..b_keys.len()).find(|&j| !taken[j] && ctx.same_fk(table, own, &b_keys[j], fa))
        {
            partner[i] = Some(j);
            taken[j] = true;
        }
    }

    let item = |id: String,
                kind: ItemKind,
                label: String,
                destructive: bool,
                warning: Option<String>,
                steps: Vec<Step>| SyncItem {
        sql: steps
            .iter()
            .map(|s| s.sql.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        id,
        table: table.to_string(),
        view: false,
        kind,
        label,
        destructive,
        warning,
        blocked: false,
        steps,
    };
    let step = |phase: Phase, sql: String| Step {
        phase,
        rank,
        table: table.to_string(),
        sql,
    };
    let mut items = Vec::new();
    for (i, fa) in a_keys.iter().enumerate() {
        let add = step(Phase::AddForeignKey, add_fk_sql(ctx.db, table, fa, own)?);
        let Some(j) = partner[i] else {
            items.push(item(
                format!("fk:{table}:add:{}", fa.name),
                ItemKind::Alter,
                format!("ADD {}", describe_fk(fa)),
                false,
                None,
                vec![add],
            ));
            continue;
        };
        let fb = &b_keys[j];
        let same = ctx.same_fk(table, own, fb, fa);
        let renamed = key(&fb.name) != key(&fa.name);
        if same && !renamed && !ctx.touched(table, fb) {
            continue;
        }
        let (verb, why) = if !same {
            ("CHANGE", None)
        } else if renamed {
            ("RENAME", None)
        } else {
            (
                "REBUILD",
                Some(format!(
                    "{table}: foreign key {} is dropped and added again because a column it \
                     uses is rewritten.",
                    fb.name
                )),
            )
        };
        items.push(item(
            format!("fk:{table}:change:{}", fa.name),
            ItemKind::Alter,
            format!("{verb} {}", describe_fk(fa)),
            false,
            why,
            vec![
                step(Phase::DropForeignKey, drop_fk_sql(ctx.db, table, fb)),
                add,
            ],
        ));
    }
    for (fb, _) in b_keys.iter().zip(&taken).filter(|(_, used)| !**used) {
        items.push(item(
            format!("fk:{table}:drop:{}", fb.name),
            ItemKind::Drop,
            format!("DROP {}", describe_fk(fb)),
            true,
            Some(format!("{table}: foreign key {} is dropped.", fb.name)),
            vec![step(Phase::DropForeignKey, drop_fk_sql(ctx.db, table, fb))],
        ));
    }
    Ok(items)
}

// --- Tables and views ---

fn alter_plan(
    a: &TableSchema,
    b: &TableSchema,
    source: &SchemaDefs,
    target: &SchemaDefs,
    renames: &[&ColumnPair],
    notes: &mut Vec<String>,
) -> Result<alter::Plan> {
    let mut desired = a.def.clone();
    // The next AUTO_INCREMENT value is data, not structure.
    desired.options.auto_increment = None;
    desired.options.convert = false;
    for c in &mut desired.columns {
        c.renamed_from = None;
    }
    for r in renames {
        let column = desired
            .columns
            .iter_mut()
            .find(|c| key(&c.name) == key(&r.to))
            .ok_or_else(|| invalid(format!("Column {} does not exist in {}", r.to, a.name)))?;
        column.renamed_from = Some(r.from.clone());
    }
    // `diff` takes checks that name columns as B does.
    let names = renames
        .iter()
        .map(|r| (key(&r.to), r.from.clone()))
        .collect();
    for c in &mut desired.columns {
        c.check = c.check.as_ref().map(|e| alter::rename_in(e, &names));
    }
    fit_checks(&mut desired, b, source, target, notes);
    fit(&mut desired, b, target, notes);
    alter::diff(&b.def, &desired)
}

/// `desired` without what B's server cannot have, with a note: a collation it lacks stays as B has
/// it, column SRIDs go when it keeps none, and index parts turn ascending when it keeps no `DESC`.
/// Asked for, the first would fail and the others would never take.
fn fit(desired: &mut TableDef, b: &TableSchema, target: &SchemaDefs, notes: &mut Vec<String>) {
    let mut missing: Vec<String> = Vec::new();
    let mut miss = |c: &str| {
        if !missing.iter().any(|m| m.eq_ignore_ascii_case(c)) {
            missing.push(c.to_string());
        }
    };
    if let Some(c) = desired.options.collation.as_deref()
        && lacks(target, c)
    {
        miss(c);
        desired.options.collation = b.def.options.collation.clone();
    }
    let mut no_srid = Vec::new();
    for column in &mut desired.columns {
        if let Some(c) = column.collation.as_deref()
            && lacks(target, c)
        {
            miss(c);
            let was = column.renamed_from.as_deref().unwrap_or(&column.name);
            column.collation = b
                .def
                .columns
                .iter()
                .find(|x| key(&x.name) == key(was))
                .and_then(|x| x.collation.clone());
        }
        if column.srid.is_some() && !target.srids {
            column.srid = None;
            no_srid.push(column.name.clone());
        }
    }
    if !missing.is_empty() {
        notes.push(format!(
            "Table {}: B has no collation {}, so B's collation stays.",
            b.name,
            missing.join(", ")
        ));
    }
    if !no_srid.is_empty() {
        notes.push(format!(
            "Table {}: B keeps no column SRIDs (MySQL before 8.0), so these columns get none: {}.",
            b.name,
            no_srid.join(", ")
        ));
    }
    if !target.desc_indexes {
        let mut ascending = Vec::new();
        for index in &mut desired.indexes {
            if index.columns.iter().any(|p| p.desc) {
                index.columns.iter_mut().for_each(|p| p.desc = false);
                ascending.push(index.name.clone());
            }
        }
        if !ascending.is_empty() {
            notes.push(format!(
                "Table {}: {DESC_NOTE}, so these indexes are ascending there: {}.",
                b.name,
                ascending.join(", ")
            ));
        }
    }
}

/// A `CHECK` that is part of a column is MariaDB's alone. MySQL would take it as a constraint of the
/// table, once more with every sync; and an A that is MySQL says nothing about B's.
fn fit_checks(
    desired: &mut TableDef,
    b: &TableSchema,
    source: &SchemaDefs,
    target: &SchemaDefs,
    notes: &mut Vec<String>,
) {
    if source.mariadb && target.mariadb {
        return;
    }
    let mut left = Vec::new();
    for column in &mut desired.columns {
        let was = column.renamed_from.as_deref().unwrap_or(&column.name);
        let kept = b.def.columns.iter().find(|x| key(&x.name) == key(was));
        if column.check.is_some() {
            left.push(column.name.clone());
        }
        column.check = kept.and_then(|x| x.check.clone());
    }
    if !left.is_empty() {
        notes.push(format!(
            "Table {}: the CHECK of these columns is MariaDB's and does not go to B: {}.",
            b.name,
            left.join(", ")
        ));
    }
}

/// A note for the `CHECK`s of the table (not of a column) that differ; the sync leaves them alone.
fn check_note(a: &TableSchema, b: &TableSchema) -> Option<String> {
    let differs = |x: &TableSchema, y: &TableSchema| -> Vec<String> {
        x.checks
            .iter()
            .filter(|c| !y.checks.contains(c))
            .map(|(name, _)| name.clone())
            .collect()
    };
    let mut names = differs(a, b);
    names.extend(differs(b, a));
    names.sort_unstable();
    names.dedup();
    (!names.is_empty()).then(|| {
        format!(
            "Table {}: CHECK constraints differ and are left as they are: {}.",
            b.name,
            names.join(", ")
        )
    })
}

const DESC_NOTE: &str =
    "B keeps index columns ascending only (MySQL before 8.0, MariaDB before 10.8)";

fn has_desc(def: &TableDef) -> bool {
    def.indexes.iter().any(|i| i.columns.iter().any(|p| p.desc))
}

fn alter_items(b: &TableSchema, plan: &alter::Plan, db: &str, rank: usize) -> Vec<SyncItem> {
    plan.clauses
        .iter()
        .map(|clause| SyncItem {
            id: format!("alter:{}:{}", b.name, clause.sql),
            table: b.name.clone(),
            view: false,
            kind: ItemKind::Alter,
            label: one_line(&clause.sql),
            sql: alter::alter_statement(db, &b.name, &[clause.sql.as_str()]).unwrap_or_default(),
            destructive: clause.destructive,
            warning: clause.warning.as_ref().map(|w| format!("{}: {w}", b.name)),
            blocked: false,
            steps: vec![Step {
                phase: Phase::Alter,
                rank,
                table: b.name.clone(),
                sql: clause.sql.clone(),
            }],
        })
        .collect()
}

fn whole_item(
    table: &str,
    view: bool,
    kind: ItemKind,
    label: String,
    sql: String,
    warning: Option<String>,
    (phase, rank): (Phase, usize),
) -> SyncItem {
    SyncItem {
        id: format!(
            "{}:{table}",
            match (view, kind) {
                (false, ItemKind::Create) => "create",
                (false, _) => "drop",
                (true, ItemKind::Create) => "create-view",
                (true, ItemKind::Replace) => "replace-view",
                (true, _) => "drop-view",
            }
        ),
        table: table.to_string(),
        view,
        kind,
        label,
        destructive: kind == ItemKind::Drop,
        warning,
        blocked: false,
        steps: vec![Step {
            phase,
            rank,
            table: table.to_string(),
            sql: sql.clone(),
        }],
        sql,
    }
}

fn choices(a: &TableSchema, b: &TableSchema) -> Option<RenameChoices> {
    let brief = |c: &alter::ColumnDef| ColumnBrief {
        name: c.name.clone(),
        column_type: c.column_type.clone(),
        type_key: alter::type_key(&c.column_type),
    };
    let has = |t: &TableSchema, name: &str| t.def.columns.iter().any(|c| key(&c.name) == key(name));
    let only_a: Vec<_> = a
        .def
        .columns
        .iter()
        .filter(|c| !has(b, &c.name))
        .map(brief)
        .collect();
    let only_b: Vec<_> = b
        .def
        .columns
        .iter()
        .filter(|c| !has(a, &c.name))
        .map(brief)
        .collect();
    (!only_a.is_empty() && !only_b.is_empty()).then(|| RenameChoices {
        table: b.name.clone(),
        only_a,
        only_b,
    })
}

/// The pairs of tables and of views to compare when whole databases are synced. Skipped tables
/// are left out of both sides; a name that is a table on one side and a view on the other is
/// left out with a note, and so is a sequence that is something else on the other side.
fn database_objects<'a>(
    a: &'a SchemaDefs,
    b: &'a SchemaDefs,
    notes: &mut Vec<String>,
) -> Objects<'a> {
    for s in a.skipped.iter().chain(&b.skipped) {
        notes.push(format!("Table {} was left out: {}", s.name, s.reason));
    }
    let skipped: HashSet<&str> = a
        .skipped
        .iter()
        .chain(&b.skipped)
        .map(|s| s.name.as_str())
        .collect();
    let by_name = |d: &'a SchemaDefs| -> HashMap<&'a str, &'a TableSchema> {
        d.tables.iter().map(|t| (t.name.as_str(), t)).collect()
    };
    let views_by_name = |d: &'a SchemaDefs| -> HashMap<&'a str, &'a ViewSchema> {
        d.views.iter().map(|v| (v.name.as_str(), v)).collect()
    };
    let (a_tables, b_tables) = (by_name(a), by_name(b));
    let (a_views, b_views) = (views_by_name(a), views_by_name(b));
    let mut clash = HashSet::new();
    for name in a_tables.keys().filter(|n| b_views.contains_key(*n)) {
        notes.push(format!("{name} is a table in A but a view in B; left out."));
        clash.insert(*name);
    }
    for name in a_views.keys().filter(|n| b_tables.contains_key(*n)) {
        notes.push(format!("{name} is a view in A but a table in B; left out."));
        clash.insert(*name);
    }
    for (defs, tables, views, here, there) in [
        (a, &b_tables, &b_views, "A", "B"),
        (b, &a_tables, &a_views, "B", "A"),
    ] {
        for name in defs.sequences.iter().map(|s| s.name.as_str()) {
            if tables.contains_key(name) || views.contains_key(name) {
                notes.push(format!(
                    "{name} is a sequence in {here} but a table or view in {there}; left out."
                ));
                clash.insert(name);
            }
        }
    }
    let mut sequences = Vec::new();
    let left_out = |name: &str| skipped.contains(name) || clash.contains(name);
    for s in a.sequences.iter().filter(|s| !left_out(&s.name)) {
        match b.sequences.iter().find(|o| o.name == s.name) {
            None => sequences.push(s),
            Some(o) if o.settings() != s.settings() => notes.push(format!(
                "Sequence {} has other settings in B; left as it is.",
                s.name
            )),
            Some(_) => {}
        }
    }
    for s in b.sequences.iter().filter(|s| !left_out(&s.name)) {
        if !a.sequences.iter().any(|o| o.name == s.name) {
            notes.push(format!("Sequence {} is only in B; left as it is.", s.name));
        }
    }
    let names = |x: Vec<&'a str>, y: Vec<&'a str>| -> Vec<&'a str> {
        let mut all: Vec<&str> = x
            .into_iter()
            .chain(y)
            .filter(|n| !skipped.contains(n) && !clash.contains(n))
            .collect();
        all.sort_unstable();
        all.dedup();
        all
    };
    let tables = names(
        a_tables.keys().copied().collect(),
        b_tables.keys().copied().collect(),
    )
    .into_iter()
    .map(|n| (a_tables.get(n).copied(), b_tables.get(n).copied()))
    .collect();
    let views = names(
        a_views.keys().copied().collect(),
        b_views.keys().copied().collect(),
    )
    .into_iter()
    .map(|n| (a_views.get(n).copied(), b_views.get(n).copied()))
    .collect();
    (tables, views, sequences)
}

/// The one pair to compare when a table (or view) is synced with another.
fn pair_objects<'a>(
    a: &'a SchemaDefs,
    b: &'a SchemaDefs,
    x: &str,
    y: &str,
    notes: &mut Vec<String>,
) -> Result<Objects<'a>> {
    for (defs, name) in [(a, x), (b, y)] {
        if defs.sequences.iter().any(|s| s.name == name) {
            return Err(invalid(format!(
                "{name} is a sequence; compare the whole databases to sync it"
            )));
        }
        if let Some(s) = defs.skipped.iter().find(|s| s.name == name) {
            return Err(invalid(format!(
                "Table {name} cannot be synced: {}",
                s.reason
            )));
        }
    }
    let table = |d: &'a SchemaDefs, n: &str| d.tables.iter().find(|t| t.name == n);
    let view = |d: &'a SchemaDefs, n: &str| d.views.iter().find(|v| v.name == n);
    match (table(a, x), table(b, y), view(a, x), view(b, y)) {
        (Some(at), Some(bt), _, _) => {
            for s in &a.sequences {
                if draws_from(at, &s.name) && !b.sequences.iter().any(|o| o.name == s.name) {
                    notes.push(format!(
                        "{x} takes numbers from sequence {}, which B lacks; create it in B first.",
                        s.name
                    ));
                }
            }
            Ok((vec![(Some(at), Some(bt))], Vec::new(), Vec::new()))
        }
        (_, _, Some(av), Some(bv)) => Ok((Vec::new(), vec![(Some(av), Some(bv))], Vec::new())),
        (None, _, None, _) => Err(AppError::NotFound(format!("{x} was not found in A"))),
        (_, None, _, None) => Err(AppError::NotFound(format!("{y} was not found in B"))),
        _ => Err(invalid(
            "A table can only be synced with a table, and a view with a view",
        )),
    }
}

/// Whether a column default of `table` is `nextval` of this sequence of its own database.
fn draws_from(table: &TableSchema, sequence: &str) -> bool {
    let call = format!("nextval({})", quote_ident(sequence));
    table
        .def
        .columns
        .iter()
        .any(|c| matches!(&c.default, alter::ColumnDefault::Expr(e) if e.contains(&call)))
}

/// Every difference between A and B as items, with what the renames the user paired imply.
pub fn plan(a: &SchemaDefs, b: &SchemaDefs, options: &SyncOptions) -> Result<SyncPlan> {
    let mut out = SyncPlan {
        items: Vec::new(),
        renames: Vec::new(),
        notes: Vec::new(),
        database: b.database.clone(),
        cyclic: false,
    };
    let (tables, views, sequences) = match &options.pair {
        Some((x, y)) => pair_objects(a, b, x, y, &mut out.notes)?,
        None => database_objects(a, b, &mut out.notes),
    };
    for (rank, s) in sequences.into_iter().enumerate() {
        let mut item = whole_item(
            &s.name,
            false,
            ItemKind::Create,
            format!("CREATE SEQUENCE {}", quote_ident(&s.name)),
            qualify_create("SEQUENCE", &s.create_sql, &b.database, &s.name)?,
            Some(if b.mariadb {
                format!(
                    "Sequence {} begins at its start value in B, not where A has got to; rows \
                     copied from A may already use those numbers.",
                    s.name
                )
            } else {
                "B has no sequences (MariaDB only); the server would refuse this statement.".into()
            }),
            (Phase::CreateSequence, rank),
        );
        item.blocked = !b.mariadb;
        out.items.push(item);
    }

    // The ALTER of every table both sides have, first: foreign keys need to know which columns
    // of other tables it rewrites.
    let mut ctx = Ctx {
        db: &b.database,
        renames: HashMap::new(),
        rewritten: HashMap::new(),
    };
    let mut alters: HashMap<&str, alter::Plan> = HashMap::new();
    for (x, y) in &tables {
        let (Some(at), Some(bt)) = (x, y) else {
            continue;
        };
        let pairs: Vec<&ColumnPair> = options
            .renames
            .iter()
            .filter(|r| r.table == bt.name)
            .collect();
        if a.mariadb && b.mariadb {
            out.notes.extend(check_note(at, bt));
        }
        match alter_plan(at, bt, a, b, &pairs, &mut out.notes) {
            Ok(p) => {
                ctx.rewritten.insert(
                    bt.name.clone(),
                    p.rewritten.iter().map(|c| key(c)).collect(),
                );
                ctx.renames.insert(
                    bt.name.clone(),
                    pairs.iter().map(|r| (key(&r.from), r.to.clone())).collect(),
                );
                alters.insert(&bt.name, p);
            }
            Err(e) => out
                .notes
                .push(format!("Table {} cannot be synced: {e}", bt.name)),
        }
    }

    // Tables to create go referenced-first, tables to drop referencing-first.
    let created: Vec<&TableSchema> = tables
        .iter()
        .filter_map(|(x, y)| y.is_none().then_some(*x).flatten())
        .collect();
    let dropped: Vec<&TableSchema> = tables
        .iter()
        .filter_map(|(x, y)| x.is_none().then_some(*y).flatten())
        .collect();
    let (create_rank, create_cycle) = fk_order(&created);
    let (drop_rank, drop_cycle) = fk_order(&dropped);
    out.cyclic = create_cycle || drop_cycle;
    let create_rank: HashMap<&str, usize> = created
        .iter()
        .map(|t| t.name.as_str())
        .zip(create_rank)
        .collect();
    let drop_rank: HashMap<&str, usize> = dropped
        .iter()
        .map(|t| t.name.as_str())
        .zip(drop_rank.iter().map(|r| dropped.len() - 1 - r))
        .collect();

    for (n, (x, y)) in tables.iter().enumerate() {
        match (x, y) {
            (Some(at), None) => {
                let sql = qualify_create("TABLE", &at.create_sql, &b.database, &at.name)?;
                let refusal = refused(&sql, b);
                let warning = refusal.clone().or_else(|| {
                    let mut lost = Vec::new();
                    if !b.srids && at.def.columns.iter().any(|c| c.srid.is_some()) {
                        lost.push(format!(
                            "B keeps no column SRIDs (MySQL before 8.0); {} is created without them.",
                            at.name
                        ));
                    }
                    if !b.desc_indexes && has_desc(&at.def) {
                        lost.push(format!(
                            "{DESC_NOTE}; {} is created with ascending indexes.",
                            at.name
                        ));
                    }
                    (!lost.is_empty()).then(|| lost.join(" "))
                });
                let mut item = whole_item(
                    &at.name,
                    false,
                    ItemKind::Create,
                    format!("CREATE TABLE {}", quote_ident(&at.name)),
                    sql,
                    warning,
                    (Phase::CreateTable, create_rank[at.name.as_str()]),
                );
                item.blocked = refusal.is_some();
                out.items.push(item);
            }
            (None, Some(bt)) => out.items.push(whole_item(
                &bt.name,
                false,
                ItemKind::Drop,
                format!("DROP TABLE {}", quote_ident(&bt.name)),
                format!("DROP TABLE {};", table_ref(Some(&b.database), &bt.name)),
                Some(format!("Dropping table {} deletes its data.", bt.name)),
                (Phase::DropTable, drop_rank[bt.name.as_str()]),
            )),
            (Some(at), Some(bt)) => {
                let Some(p) = alters.get(bt.name.as_str()) else {
                    continue;
                };
                out.items.extend(alter_items(bt, p, &b.database, n));
                out.items.extend(foreign_key_items(at, bt, &ctx, n)?);
                out.renames.extend(choices(at, bt));
            }
            (None, None) => {}
        }
    }

    // Views come last; one that selects from another view comes after it.
    let a_rank: HashMap<&str, usize> = a
        .views
        .iter()
        .enumerate()
        .map(|(i, v)| (v.name.as_str(), i))
        .collect();
    let b_rank: HashMap<&str, usize> = b
        .views
        .iter()
        .enumerate()
        .map(|(i, v)| (v.name.as_str(), b.views.len() - 1 - i))
        .collect();
    for (x, y) in &views {
        let statement = |view: &ViewSchema, name: &str| {
            view_statement(&view.create_sql, &a.database, &b.database, name)
        };
        match (x, y) {
            (Some(av), None) => match statement(av, &av.name) {
                Ok(sql) => {
                    let refusal = refused(&sql, b);
                    let mut item = whole_item(
                        &av.name,
                        true,
                        ItemKind::Create,
                        format!("CREATE VIEW {}", quote_ident(&av.name)),
                        create_or_replace(&sql),
                        refusal.clone(),
                        (
                            Phase::CreateView,
                            a_rank.get(av.name.as_str()).copied().unwrap_or(0),
                        ),
                    );
                    item.blocked = refusal.is_some();
                    out.items.push(item);
                }
                Err(e) => out.notes.push(format!("View {} left out: {e}", av.name)),
            },
            (None, Some(bv)) => out.items.push(whole_item(
                &bv.name,
                true,
                ItemKind::Drop,
                format!("DROP VIEW {}", quote_ident(&bv.name)),
                format!("DROP VIEW {};", table_ref(Some(&b.database), &bv.name)),
                Some(format!("Dropping view {}.", bv.name)),
                (
                    Phase::DropView,
                    b_rank.get(bv.name.as_str()).copied().unwrap_or(0),
                ),
            )),
            (Some(av), Some(bv)) => {
                let same = matches!(
                    (
                        view_parts(&av.create_sql, &a.database, &b.database),
                        view_parts(&bv.create_sql, &b.database, &b.database)
                    ),
                    (Ok(wanted), Ok(have)) if wanted == have
                );
                if !same {
                    match statement(av, &bv.name) {
                        Ok(sql) => {
                            let refusal = refused(&sql, b);
                            let mut item = whole_item(
                                &bv.name,
                                true,
                                ItemKind::Replace,
                                format!("CREATE OR REPLACE VIEW {}", quote_ident(&bv.name)),
                                create_or_replace(&sql),
                                refusal.clone(),
                                (
                                    Phase::CreateView,
                                    a_rank.get(av.name.as_str()).copied().unwrap_or(0),
                                ),
                            );
                            item.blocked = refusal.is_some();
                            out.items.push(item);
                        }
                        Err(e) => out.notes.push(format!("View {} left out: {e}", bv.name)),
                    }
                }
            }
            (None, None) => {}
        }
    }
    Ok(out)
}

/// `CREATE … VIEW …;` as `CREATE OR REPLACE … VIEW …;`.
fn create_or_replace(sql: &str) -> String {
    let body = sql.strip_prefix("CREATE ").unwrap_or(sql);
    format!(
        "CREATE OR REPLACE {};",
        body.trim_end().trim_end_matches(';')
    )
}

impl SyncPlan {
    /// Warnings (and notes) and the statements of the items with these ids, in the order they can run.
    fn statements(&self, selected: &[String]) -> (Vec<String>, Vec<String>) {
        let chosen: HashSet<&str> = selected.iter().map(String::as_str).collect();
        let items: Vec<&SyncItem> = self
            .items
            .iter()
            .filter(|i| chosen.contains(i.id.as_str()))
            .collect();
        let mut warnings = self.notes.clone();
        warnings.extend(items.iter().filter_map(|i| i.warning.clone()));

        let mut steps: Vec<&Step> = items.iter().flat_map(|i| i.steps.iter()).collect();
        // Stable: clauses of one table keep the order `alter::diff` gave them.
        steps.sort_by_key(|s| (s.phase, s.rank));
        let mut statements: Vec<(Phase, String)> = Vec::new();
        let mut at = 0;
        while at < steps.len() {
            let s = steps[at];
            if s.phase == Phase::Alter {
                let run = steps[at..]
                    .iter()
                    .take_while(|n| n.phase == Phase::Alter && n.rank == s.rank)
                    .count();
                let clauses: Vec<&str> =
                    steps[at..at + run].iter().map(|n| n.sql.as_str()).collect();
                statements.extend(
                    alter::alter_statement(&self.database, &s.table, &clauses)
                        .map(|sql| (Phase::Alter, sql)),
                );
                at += run;
            } else {
                statements.push((s.phase, s.sql.clone()));
                at += 1;
            }
        }
        // A view's body names its tables without a qualifier when they are in the view's own
        // database, a default names its sequence so too, and a statement reads those in the
        // current one.
        if let Some(first) = statements
            .iter()
            .position(|(p, sql)| *p == Phase::CreateView || sql.contains("nextval("))
        {
            let phase = statements[first].0;
            statements.insert(
                first,
                (phase, format!("USE {};", quote_ident(&self.database))),
            );
        }
        if self.cyclic {
            // The drops and the creates each get their own pair, so the ALTERs between them
            // keep the checks.
            let mut wrapped = false;
            for phase in [Phase::CreateTable, Phase::DropTable] {
                let (Some(first), Some(last)) = (
                    statements.iter().position(|p| p.0 == phase),
                    statements.iter().rposition(|p| p.0 == phase),
                ) else {
                    continue;
                };
                statements.insert(last + 1, (phase, "SET FOREIGN_KEY_CHECKS = 1;".into()));
                statements.insert(first, (phase, "SET FOREIGN_KEY_CHECKS = 0;".into()));
                wrapped = true;
            }
            if wrapped {
                warnings.push(
                    "Foreign keys between the tables to create or drop form a cycle, so foreign \
                     key checks are off while they run."
                        .into(),
                );
            }
        }
        (
            warnings,
            statements.into_iter().map(|(_, sql)| sql).collect(),
        )
    }

    /// The script for the items with these ids: statements in the order they can run, warnings
    /// and notes as comments above them.
    pub fn script(&self, selected: &[String]) -> String {
        let (warnings, mut statements) = self.statements(selected);
        if statements.is_empty() {
            statements.push(
                if !self.items.is_empty() {
                    "-- Nothing selected."
                } else if self.notes.is_empty() {
                    "-- Already identical: nothing to sync."
                } else {
                    "-- Nothing else to sync."
                }
                .into(),
            );
        }
        alter::script(&warnings, &statements)
    }
}

#[cfg(test)]
mod tests {
    use super::alter::{ColumnDef, ColumnDefault, IndexColumn, IndexDef, IndexKind, TableOptions};
    use super::*;

    fn col(name: &str, column_type: &str) -> ColumnDef {
        ColumnDef {
            name: name.into(),
            renamed_from: None,
            column_type: column_type.into(),
            nullable: true,
            default: ColumnDefault::Null,
            auto_increment: false,
            on_update: None,
            invisible: false,
            generated: None,
            comment: String::new(),
            collation: None,
            srid: None,
            check: None,
        }
    }

    fn table(name: &str, columns: Vec<ColumnDef>) -> TableSchema {
        TableSchema {
            name: name.into(),
            def: TableDef {
                columns,
                primary_key: Vec::new(),
                indexes: Vec::new(),
                options: TableOptions {
                    engine: Some("InnoDB".into()),
                    collation: Some("utf8mb4_0900_ai_ci".into()),
                    comment: String::new(),
                    auto_increment: None,
                    convert: false,
                },
            },
            foreign_keys: Vec::new(),
            create_sql: format!("CREATE TABLE `{name}` (\n  `id` int\n) ENGINE=InnoDB"),
            checks: Vec::new(),
        }
    }

    fn with_fk(mut t: TableSchema, fk: ForeignKeyDef) -> TableSchema {
        t.foreign_keys.push(fk);
        t
    }

    fn fk(name: &str, columns: &[&str], ref_table: &str, ref_columns: &[&str]) -> ForeignKeyDef {
        let names = |l: &[&str]| l.iter().map(|n| n.to_string()).collect();
        ForeignKeyDef {
            name: name.into(),
            columns: names(columns),
            ref_schema: None,
            ref_table: ref_table.into(),
            ref_columns: names(ref_columns),
            on_update: "NO ACTION".into(),
            on_delete: "CASCADE".into(),
        }
    }

    fn view(db: &str, name: &str, body: &str) -> ViewSchema {
        ViewSchema {
            name: name.into(),
            create_sql: format!(
                "CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `{db}`.`{name}` AS {body}"
            ),
        }
    }

    fn defs(db: &str, tables: Vec<TableSchema>, views: Vec<ViewSchema>) -> SchemaDefs {
        SchemaDefs {
            database: db.into(),
            tables,
            views,
            sequences: Vec::new(),
            skipped: Vec::new(),
            collations: Vec::new(),
            srids: true,
            desc_indexes: true,
            mariadb: true,
        }
    }

    fn make(a: &SchemaDefs, b: &SchemaDefs) -> SyncPlan {
        plan(a, b, &SyncOptions::default()).unwrap()
    }

    fn ids(plan: &SyncPlan) -> Vec<String> {
        plan.items.iter().map(|i| i.id.clone()).collect()
    }

    /// The script for everything that is not destructive: what the dialog starts with.
    fn safe(plan: &SyncPlan) -> String {
        let ids: Vec<String> = plan
            .items
            .iter()
            .filter(|i| !i.destructive)
            .map(|i| i.id.clone())
            .collect();
        plan.script(&ids)
    }

    fn all(plan: &SyncPlan) -> String {
        plan.script(&ids(plan))
    }

    /// Where `needle` is in `script`; fails the test when it is not there.
    fn at(script: &str, needle: &str) -> usize {
        script
            .find(needle)
            .unwrap_or_else(|| panic!("{needle:?} is not in\n{script}"))
    }

    #[test]
    fn identical_databases_give_an_empty_script() {
        let t = table("t", vec![col("id", "int"), col("name", "varchar(50)")]);
        let mut changed_counter = t.clone();
        // The next AUTO_INCREMENT value is data, not structure.
        changed_counter.def.options.auto_increment = Some(500);
        let plan = make(
            &defs("a", vec![changed_counter], Vec::new()),
            &defs("b", vec![t], Vec::new()),
        );
        assert!(plan.items.is_empty() && plan.renames.is_empty());
        assert_eq!(plan.script(&[]), "-- Already identical: nothing to sync.");
    }

    #[test]
    fn tables_only_on_one_side_are_created_or_dropped_and_drops_start_unchecked() {
        let a = defs(
            "a",
            vec![table("fresh", vec![col("id", "int")])],
            Vec::new(),
        );
        let b = defs(
            "b",
            vec![table("stale", vec![col("id", "int")])],
            Vec::new(),
        );
        let plan = make(&a, &b);
        let by_id = |id: &str| plan.items.iter().find(|i| i.id == id).unwrap();
        assert!(!by_id("create:fresh").destructive);
        assert!(by_id("drop:stale").destructive);

        let kept = safe(&plan);
        assert!(kept.contains("CREATE TABLE `b`.`fresh` (\n  `id` int\n) ENGINE=InnoDB;"));
        assert!(!kept.contains("DROP"), "{kept}");
        let everything = all(&plan);
        assert!(everything.contains("DROP TABLE `b`.`stale`;"));
        assert!(everything.contains("-- WARNING: Dropping table stale deletes its data."));
        // Only what was picked.
        assert_eq!(
            plan.script(&["drop:stale".into()]),
            "-- WARNING: Dropping table stale deletes its data.\n\nDROP TABLE `b`.`stale`;"
        );
        assert_eq!(plan.script(&[]), "-- Nothing selected.");
    }

    #[test]
    fn nothing_selected_runs_no_statements_not_even_the_placeholder_comment() {
        let a = defs(
            "a",
            vec![table("fresh", vec![col("id", "int")])],
            Vec::new(),
        );
        let b = defs("b", Vec::new(), Vec::new());
        let plan = make(&a, &b);
        assert_eq!(plan.script(&[]), "-- Nothing selected.");
        let (warnings, statements) = plan.statements(&[]);
        assert!(warnings.is_empty() && statements.is_empty());
        let (_, statements) = plan.statements(&ids(&plan));
        assert_eq!(statements.len(), 1);
        assert!(statements[0].starts_with("CREATE TABLE `b`.`fresh`"));
    }

    #[test]
    fn statements_run_in_dependency_order() {
        let a = defs(
            "a",
            vec![
                // Created after b_parent although its name comes first.
                with_fk(
                    table("a_child", vec![col("id", "int"), col("pid", "int")]),
                    fk("fk_ac", &["pid"], "b_parent", &["id"]),
                ),
                table("b_parent", vec![col("id", "int")]),
                with_fk(
                    table(
                        "m",
                        vec![col("id", "int"), col("owner", "int"), col("note", "text")],
                    ),
                    fk("fk_m_new", &["owner"], "b_parent", &["id"]),
                ),
            ],
            vec![view("a", "v_new", "select 1 AS `x`")],
        );
        let b = defs(
            "b",
            vec![
                table("a_old", vec![col("id", "int")]),
                // Dropped before a_old, which it points at.
                with_fk(
                    table("b_old_child", vec![col("id", "int"), col("pid", "int")]),
                    fk("fk_old", &["pid"], "a_old", &["id"]),
                ),
                with_fk(
                    table("m", vec![col("id", "int"), col("owner", "int")]),
                    fk("fk_m_old", &["owner"], "a_old", &["id"]),
                ),
            ],
            vec![view("b", "v_old", "select 2 AS `x`")],
        );
        let script = all(&make(&a, &b));
        let order = [
            "DROP VIEW `b`.`v_old`;",
            "DROP FOREIGN KEY `fk_m_old`",
            "DROP TABLE `b`.`b_old_child`;",
            "DROP TABLE `b`.`a_old`;",
            // Before the creates: a new table's inline key may point at a column it adds.
            "ALTER TABLE `b`.`m`\n  ADD COLUMN `note` text",
            "CREATE TABLE `b`.`b_parent`",
            "CREATE TABLE `b`.`a_child`",
            "ADD CONSTRAINT `fk_m_new` FOREIGN KEY (`owner`) REFERENCES `b`.`b_parent` (`id`) ON DELETE CASCADE;",
            "CREATE OR REPLACE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `b`.`v_new` AS select 1 AS `x`;",
        ];
        let places: Vec<usize> = order.iter().map(|n| at(&script, n)).collect();
        assert!(
            places.windows(2).all(|w| w[0] < w[1]),
            "{places:?} in\n{script}"
        );
    }

    #[test]
    fn tables_that_point_at_each_other_are_created_with_the_checks_off() {
        let a = defs(
            "a",
            vec![
                with_fk(
                    table("x", vec![col("id", "int")]),
                    fk("fk_x", &["id"], "y", &["id"]),
                ),
                with_fk(
                    table("y", vec![col("id", "int")]),
                    fk("fk_y", &["id"], "x", &["id"]),
                ),
                // A table pointing at itself is no cycle.
                with_fk(
                    table("z", vec![col("id", "int")]),
                    fk("fk_z", &["id"], "z", &["id"]),
                ),
                // Changed in place: its ALTER keeps the checks on.
                table("w", vec![col("id", "int"), col("note", "text")]),
            ],
            Vec::new(),
        );
        let b = defs("b", vec![table("w", vec![col("id", "int")])], Vec::new());
        let plan = make(&a, &b);
        let script = all(&plan);
        let off = at(&script, "SET FOREIGN_KEY_CHECKS = 0;");
        let on = at(&script, "SET FOREIGN_KEY_CHECKS = 1;");
        assert!(
            off < at(&script, "CREATE TABLE `b`.`x`") && at(&script, "CREATE TABLE `b`.`z`") < on
        );
        assert!(at(&script, "ALTER TABLE `b`.`w`") < off, "{script}");
        assert!(script.contains("form a cycle"));

        let a = defs(
            "a",
            vec![with_fk(
                table("z", vec![col("id", "int")]),
                fk("fk_z", &["id"], "z", &["id"]),
            )],
            Vec::new(),
        );
        assert!(!all(&make(&a, &defs("b", Vec::new(), Vec::new()))).contains("FOREIGN_KEY_CHECKS"));
    }

    #[test]
    fn only_the_chosen_clauses_reach_the_alter() {
        let a = defs(
            "a",
            vec![table(
                "m",
                vec![
                    col("id", "int"),
                    col("name", "varchar(50)"),
                    col("note", "text"),
                ],
            )],
            Vec::new(),
        );
        let b = defs(
            "b",
            vec![table(
                "m",
                vec![
                    col("id", "int"),
                    col("name", "varchar(20)"),
                    col("qty", "int"),
                ],
            )],
            Vec::new(),
        );
        let plan = make(&a, &b);
        let flag = |needle: &str| {
            plan.items
                .iter()
                .find(|i| i.label.contains(needle))
                .map(|i| i.destructive)
                .unwrap_or_else(|| panic!("no item {needle}"))
        };
        assert!(flag("DROP COLUMN `qty`"));
        assert!(!flag("MODIFY COLUMN `name`"), "widening loses nothing");
        assert!(!flag("ADD COLUMN `note`"));

        let kept = safe(&plan);
        assert_eq!(kept.matches("ALTER TABLE").count(), 1, "{kept}");
        assert!(
            kept.contains("MODIFY COLUMN `name` varchar(50)") && kept.contains("ADD COLUMN `note`")
        );
        assert!(
            !kept.contains("DROP COLUMN") && !kept.contains("WARNING"),
            "{kept}"
        );
        let dropped = plan.script(&[ids(&plan)
            .into_iter()
            .find(|i| i.contains("DROP COLUMN"))
            .unwrap()]);
        assert!(dropped.starts_with("-- WARNING: m: Dropping column qty deletes its data."));

        // The other way round the same column narrows: that is a loss.
        let narrowed = make(&b, &a);
        assert!(
            narrowed
                .items
                .iter()
                .any(|i| i.label.contains("MODIFY COLUMN `name` varchar(20)") && i.destructive)
        );
    }

    #[test]
    fn a_dropped_and_added_column_can_be_paired_as_a_rename() {
        let a = defs(
            "a",
            vec![table(
                "m",
                vec![col("id", "int"), col("full_name", "varchar(50)")],
            )],
            Vec::new(),
        );
        let b = defs(
            "b",
            vec![table(
                "m",
                vec![col("id", "int"), col("name", "varchar(50)")],
            )],
            Vec::new(),
        );
        let unpaired = make(&a, &b);
        assert_eq!(unpaired.items.len(), 2);
        assert!(
            unpaired
                .items
                .iter()
                .any(|i| i.label == "DROP COLUMN `name`" && i.destructive)
        );
        let choices = &unpaired.renames[0];
        assert_eq!(choices.table, "m");
        assert_eq!(choices.only_a[0].name, "full_name");
        assert_eq!(choices.only_b[0].name, "name");
        assert_eq!(choices.only_b[0].column_type, "varchar(50)");

        let options = SyncOptions {
            pair: None,
            renames: vec![ColumnPair {
                table: "m".into(),
                from: "name".into(),
                to: "full_name".into(),
            }],
        };
        let paired = plan(&a, &b, &options).unwrap();
        assert_eq!(paired.items.len(), 1, "{:?}", ids(&paired));
        assert!(!paired.items[0].destructive);
        let script = safe(&paired);
        assert!(script.contains("CHANGE COLUMN `name` `full_name`") && !script.contains("DROP"));
        // The pairing stays on offer once made.
        assert_eq!(paired.renames.len(), 1);

        // A pairing the tables cannot honour leaves the table out with a note.
        let bad = SyncOptions {
            pair: None,
            renames: vec![ColumnPair {
                table: "m".into(),
                from: "name".into(),
                to: "nope".into(),
            }],
        };
        let skipped = plan(&a, &b, &bad).unwrap();
        assert!(skipped.items.is_empty() && skipped.notes[0].contains("nope"));
    }

    #[test]
    fn foreign_keys_are_dropped_before_and_added_after_the_table_changes() {
        let parent = |ty: &str| table("parent", vec![col("id", ty)]);
        let child = |ty: &str, fk: ForeignKeyDef| {
            with_fk(table("child", vec![col("id", "int"), col("pid", ty)]), fk)
        };
        let other = |fk: ForeignKeyDef| {
            with_fk(
                table("other", vec![col("id", "int"), col("ref_id", "int")]),
                fk,
            )
        };
        // `parent.id` and `child.pid` are widened; `other.ref_id` is not, but points at `parent.id`.
        let a = defs(
            "a",
            vec![
                child("bigint", fk("fk_child", &["pid"], "parent", &["id"])),
                other(fk("fk_other", &["ref_id"], "parent", &["id"])),
                parent("bigint"),
            ],
            Vec::new(),
        );
        let b = defs(
            "b",
            vec![
                child("int", fk("fk_child", &["pid"], "parent", &["id"])),
                other(fk("fk_other", &["ref_id"], "parent", &["id"])),
                parent("int"),
            ],
            Vec::new(),
        );
        let plan = make(&a, &b);
        let rebuilt: Vec<&str> = plan
            .items
            .iter()
            .filter(|i| i.id.starts_with("fk:"))
            .map(|i| i.id.as_str())
            .collect();
        assert_eq!(
            rebuilt,
            ["fk:child:change:fk_child", "fk:other:change:fk_other"]
        );
        assert!(plan.items.iter().all(|i| !i.destructive));
        let script = all(&plan);
        let last_drop = script.rfind("DROP FOREIGN KEY").unwrap();
        let first_alter = at(&script, "MODIFY COLUMN");
        let first_add = at(&script, "ADD CONSTRAINT");
        assert!(
            last_drop < first_alter && script.rfind("MODIFY COLUMN").unwrap() < first_add,
            "{script}"
        );
    }

    #[test]
    fn foreign_keys_that_say_the_same_make_no_change_and_others_are_replaced() {
        let child = |fk: ForeignKeyDef| {
            with_fk(
                table("child", vec![col("id", "int"), col("pid", "int")]),
                fk,
            )
        };
        let parent = table("parent", vec![col("id", "int")]);
        let mut same = fk("fk", &["pid"], "parent", &["id"]);
        let b = defs("b", vec![child(same.clone()), parent.clone()], Vec::new());
        // RESTRICT and NO ACTION are one thing to InnoDB.
        same.on_delete = "CASCADE".into();
        same.on_update = "RESTRICT".into();
        let a = defs("a", vec![child(same.clone()), parent.clone()], Vec::new());
        assert!(make(&a, &b).items.is_empty());

        // Another rule: dropped and added again, not left alone, and not unchecked.
        same.on_delete = "SET NULL".into();
        let a = defs("a", vec![child(same.clone()), parent.clone()], Vec::new());
        let plan = make(&a, &b);
        assert_eq!(plan.items.len(), 1);
        assert!(!plan.items[0].destructive);
        let script = all(&plan);
        assert!(
            at(&script, "DROP FOREIGN KEY `fk`")
                < at(&script, "ON DELETE SET NULL ON UPDATE RESTRICT;")
        );

        // Only the name differs: still one replacement.
        let mut renamed = fk("fk_new", &["pid"], "parent", &["id"]);
        renamed.on_update = "NO ACTION".into();
        let a = defs("a", vec![child(renamed), parent.clone()], Vec::new());
        let plan = make(&a, &b);
        assert_eq!(plan.items.len(), 1, "{:?}", ids(&plan));
        assert!(
            plan.items[0]
                .label
                .starts_with("RENAME FOREIGN KEY `fk_new`")
        );

        // A key only B has goes, unchecked; one only A has comes.
        let a = defs(
            "a",
            vec![
                table("child", vec![col("id", "int"), col("pid", "int")]),
                parent.clone(),
            ],
            Vec::new(),
        );
        let plan = make(&a, &b);
        assert!(plan.items.len() == 1 && plan.items[0].destructive);
        assert_eq!(safe(&plan), "-- Nothing selected.");
        // The other way round the key is new, and `a` is the target database.
        let plan = make(&b, &a);
        assert!(plan.items.len() == 1 && !plan.items[0].destructive);
        assert!(safe(&plan).contains(
            "ADD CONSTRAINT `fk` FOREIGN KEY (`pid`) REFERENCES `a`.`parent` (`id`) ON DELETE CASCADE;"
        ));
    }

    #[test]
    fn a_foreign_key_follows_the_column_it_stands_on_when_that_is_renamed() {
        let a = defs(
            "a",
            vec![
                with_fk(
                    table("child", vec![col("id", "int"), col("owner_id", "int")]),
                    fk("fk", &["owner_id"], "parent", &["id"]),
                ),
                table("parent", vec![col("id", "int")]),
            ],
            Vec::new(),
        );
        let b = defs(
            "b",
            vec![
                with_fk(
                    table("child", vec![col("id", "int"), col("parent_id", "int")]),
                    fk("fk", &["parent_id"], "parent", &["id"]),
                ),
                table("parent", vec![col("id", "int")]),
            ],
            Vec::new(),
        );
        let options = SyncOptions {
            pair: None,
            renames: vec![ColumnPair {
                table: "child".into(),
                from: "parent_id".into(),
                to: "owner_id".into(),
            }],
        };
        let paired = plan(&a, &b, &options).unwrap();
        assert_eq!(ids(&paired).len(), 1, "{:?}", ids(&paired));
        assert!(paired.items[0].label.starts_with("CHANGE COLUMN"));
        // Without the pairing the key is replaced along with the column.
        assert!(
            make(&a, &b)
                .items
                .iter()
                .any(|i| i.id.starts_with("fk:child:"))
        );
    }

    #[test]
    fn views_are_replaced_when_they_differ_and_read_from_the_target_database() {
        let body = "select `a`.`t`.`id` AS `id` from `a`.`t`";
        let a = defs(
            "a",
            vec![],
            vec![view("a", "v", body), view("a", "w", "select 1 AS `x`")],
        );
        let same = view("b", "v", "select `b`.`t`.`id` AS `id` from `b`.`t`");
        let b = defs(
            "b",
            vec![],
            vec![same.clone(), view("b", "w", "select 2 AS `x`")],
        );
        let plan = make(&a, &b);
        assert_eq!(
            ids(&plan),
            ["replace-view:w"],
            "v reads the same once its database is B's"
        );
        assert!(!plan.items[0].destructive && plan.items[0].view);
        assert!(safe(&plan).contains(
            "CREATE OR REPLACE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `b`.`w` AS select 1 AS `x`;"
        ));

        // A new view is written for B's database too.
        let b = defs("b", vec![], Vec::new());
        let created = safe(&make(&a, &b));
        assert!(
            created.contains("VIEW `b`.`v` AS select `b`.`t`.`id` AS `id` from `b`.`t`;"),
            "{created}"
        );
        assert!(
            at(&created, "VIEW `b`.`v`") < at(&created, "VIEW `b`.`w`"),
            "A's creation order"
        );

        // A view only B has is dropped, unchecked.
        let plan = make(
            &defs("a", vec![], Vec::new()),
            &defs("b", vec![], vec![same]),
        );
        assert!(plan.items[0].destructive);
        assert_eq!(
            plan.script(&ids(&plan)),
            "-- WARNING: Dropping view v.\n\nDROP VIEW `b`.`v`;"
        );
    }

    #[test]
    fn views_without_qualifiers_are_compared_and_created_in_the_target_database() {
        // MySQL 8 leaves the database off the tables of the view's own database.
        let plain = |name: &str, body: &str| ViewSchema {
            name: name.into(),
            create_sql: format!(
                "CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `{name}` AS {body}"
            ),
        };
        let body = "select `t`.`id` AS `id` from `t`";
        let a = defs("a", vec![], vec![plain("v", body)]);
        assert!(
            make(&a, &defs("b", vec![], vec![plain("v", body)]))
                .items
                .is_empty()
        );

        let b = defs("b", vec![], vec![plain("v", "select 1 AS `id`")]);
        let script = safe(&make(&a, &b));
        // Read in B, so the bare `t` is B's table: the statement says so first.
        assert!(
            at(&script, "USE `b`;") < at(&script, "CREATE OR REPLACE"),
            "{script}"
        );
        assert!(
            script.contains("VIEW `b`.`v` AS select `t`.`id` AS `id` from `t`;"),
            "{script}"
        );
        // No view, no USE.
        assert!(
            !safe(&make(
                &defs("a", vec![], vec![]),
                &defs("b", vec![], vec![plain("v", body)])
            ))
            .contains("USE")
        );
    }

    #[test]
    fn a_table_and_a_view_with_one_name_are_left_out() {
        let a = defs("a", vec![table("x", vec![col("id", "int")])], Vec::new());
        let b = defs("b", vec![], vec![view("b", "x", "select 1 AS `id`")]);
        let plan = make(&a, &b);
        assert!(plan.items.is_empty());
        assert!(plan.notes[0].contains("table in A but a view in B"));
        assert!(plan.script(&[]).starts_with("-- WARNING:"));
    }

    #[test]
    fn checks_of_columns_stay_between_mariadbs_and_never_reach_mysql() {
        let checked = |check: Option<&str>, comment: &str| {
            let mut c = col("n", "int");
            c.check = check.map(str::to_string);
            c.comment = comment.into();
            table("t", vec![c])
        };
        let mut a = defs("a", vec![checked(Some("`n` > 0"), "x")], Vec::new());
        let mut b = defs("b", vec![checked(None, "")], Vec::new());
        assert!(make(&a, &b).items[0].sql.contains("CHECK (`n` > 0)"));

        // B is MySQL: said, not written.
        b.mariadb = false;
        let plan = make(&a, &b);
        assert!(!plan.items[0].sql.contains("CHECK"));
        assert!(plan.notes[0].contains("n."), "{:?}", plan.notes);

        // A is MySQL: B's check is not A's to drop.
        a.mariadb = false;
        a.tables = vec![checked(None, "x")];
        b.mariadb = true;
        b.tables = vec![checked(Some("`n` > 0"), "")];
        assert!(make(&a, &b).items[0].sql.contains("CHECK (`n` > 0)"));

        // The table's own are compared and left alone.
        a.mariadb = true;
        a.tables = b.tables.clone();
        a.tables[0].checks = vec![("k".into(), "`n` < 9".into())];
        let plan = make(&a, &b);
        assert!(plan.items.is_empty());
        assert!(plan.notes[0].contains("k."), "{:?}", plan.notes);
    }

    fn sequence(name: &str, increment: u32, engine: &str) -> SequenceSchema {
        SequenceSchema {
            name: name.into(),
            create_sql: format!(
                "CREATE SEQUENCE `{name}` start with 1 minvalue 1 maxvalue 99 increment by \
                 {increment} cache 1000 nocycle ENGINE={engine}"
            ),
        }
    }

    /// A table whose id comes from sequence `s`.
    fn numbered(name: &str) -> TableSchema {
        let mut id = col("id", "int");
        id.default = ColumnDefault::Expr("nextval(`s`)".into());
        let mut t = table(name, vec![id]);
        t.create_sql =
            format!("CREATE TABLE `{name}` (\n  `id` int DEFAULT nextval(`s`)\n) ENGINE=InnoDB");
        t
    }

    #[test]
    fn a_sequence_b_lacks_is_created_before_the_tables_that_use_it() {
        let mut a = defs("a", vec![numbered("n")], Vec::new());
        a.sequences = vec![sequence("s", 1, "InnoDB")];
        let mut b = defs("b", vec![], Vec::new());
        let plan = make(&a, &b);
        assert!(plan.items.iter().all(|i| !i.blocked && !i.destructive));
        let script = safe(&plan);
        let created = at(&script, "CREATE SEQUENCE `b`.`s` start with 1");
        // The default names its sequence without a database.
        let used = at(&script, "USE `b`;");
        assert!(created < used && used < at(&script, "CREATE TABLE `b`.`n`"));
        assert!(script.contains("-- WARNING: Sequence s begins at its start value"));

        // MySQL has none.
        b.mariadb = false;
        assert!(make(&a, &b).items[0].blocked);
    }

    #[test]
    fn sequences_both_have_or_only_b_has_are_left_alone() {
        let with = |db: &str, sequences: Vec<SequenceSchema>| SchemaDefs {
            sequences,
            ..defs(db, vec![], Vec::new())
        };
        let a = with("a", vec![sequence("s", 1, "InnoDB")]);
        let same = make(&a, &with("b", vec![sequence("s", 1, "Aria")]));
        assert_eq!(same.script(&[]), "-- Already identical: nothing to sync.");
        for (b, note) in [
            (
                vec![sequence("s", 5, "InnoDB")],
                "s has other settings in B",
            ),
            (
                vec![sequence("s", 1, "InnoDB"), sequence("t", 1, "InnoDB")],
                "t is only in B",
            ),
        ] {
            let plan = make(&a, &with("b", b));
            assert!(plan.items.is_empty(), "{:?}", ids(&plan));
            assert!(plan.notes[0].contains(note), "{:?}", plan.notes);
        }
    }

    #[test]
    fn a_name_that_is_a_sequence_on_one_side_only_is_left_out() {
        let mut one = defs("a", vec![], Vec::new());
        one.sequences = vec![sequence("x", 1, "InnoDB")];
        let other = defs("b", vec![table("x", vec![col("id", "int")])], Vec::new());
        for plan in [make(&one, &other), make(&other, &one)] {
            assert!(plan.items.is_empty(), "{:?}", ids(&plan));
            assert!(plan.notes[0].contains("x is a sequence in"));
            assert_eq!(plan.notes.len(), 1, "{:?}", plan.notes);
        }
    }

    #[test]
    fn a_table_pair_says_which_sequence_b_lacks() {
        let mut a = defs("a", vec![numbered("n")], Vec::new());
        a.sequences = ["s", "unused"]
            .map(|name| SequenceSchema {
                name: name.into(),
                create_sql: String::new(),
            })
            .into();
        let mut b = defs("b", vec![table("n", vec![col("id", "int")])], Vec::new());
        let pair = |x: &str| SyncOptions {
            pair: Some((x.into(), "n".into())),
            ..SyncOptions::default()
        };
        let notes = plan(&a, &b, &pair("n")).unwrap().notes;
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("sequence s, which B lacks"));
        b.sequences = a.sequences.clone();
        assert!(plan(&a, &b, &pair("n")).unwrap().notes.is_empty());
        let refused = plan(&a, &b, &pair("s")).unwrap_err().to_string();
        assert!(refused.contains("s is a sequence"), "{refused}");
    }

    #[test]
    fn tables_that_could_not_be_read_are_not_dropped_or_created() {
        let a = defs("a", vec![table("kept", vec![col("id", "int")])], Vec::new());
        let mut b = defs("b", vec![table("kept", vec![col("id", "int")])], Vec::new());
        b.skipped.push(Skipped {
            name: "odd".into(),
            reason: "prefix key".into(),
        });
        let mut a2 = a.clone();
        a2.tables.push(table("odd", vec![col("id", "int")]));
        let plan = make(&a2, &b);
        assert!(plan.items.is_empty(), "{:?}", ids(&plan));
        assert!(
            plan.script(&[])
                .contains("Table odd was left out: prefix key")
        );
        // B is not "identical": a table was left out.
        assert!(plan.script(&[]).ends_with("-- Nothing else to sync."));
    }

    #[test]
    fn a_view_keeps_strings_that_look_like_a_qualifier() {
        let body = "select `a`.`t`.`id` AS `id`,'`a`.x' AS `s`,\"it\\\"s `a`.\" AS `q` \
                    from `a`.`t` /* `a`.t */ where `a``b`.`n` = 1";
        let a = defs("a", vec![], vec![view("a", "v", body)]);
        let script = safe(&make(&a, &defs("b", vec![], Vec::new())));
        assert!(
            script.contains(
                "select `b`.`t`.`id` AS `id`,'`a`.x' AS `s`,\"it\\\"s `a`.\" AS `q` \
                 from `b`.`t` /* `a`.t */ where `a``b`.`n` = 1;"
            ),
            "{script}"
        );
    }

    #[test]
    fn what_b_cannot_have_is_noted_or_unchecked_not_asked_for() {
        assert_eq!(
            collations_in(
                "x COLLATE=utf8mb4_bin, y collate  Latin1_Swedish_CI, collated, x_collate z"
            ),
            ["utf8mb4_bin", "latin1_swedish_ci"]
        );
        // A's table and column collation do not exist on B: B's stay, with a note.
        let mut at = table("t", vec![col("name", "varchar(20)")]);
        at.def.columns[0].collation = Some("utf8mb4_0900_ai_ci".into());
        let mut bt = table("t", vec![col("name", "varchar(20)")]);
        bt.def.options.collation = Some("utf8mb4_general_ci".into());
        bt.def.columns[0].collation = Some("utf8mb4_general_ci".into());
        let mut created = table("n", vec![col("id", "int")]);
        created.create_sql = "CREATE TABLE `n` (\n  `id` int\n) ENGINE=InnoDB \
                              DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci"
            .into();
        let a = defs("a", vec![at, created], Vec::new());
        let mut b = defs("b", vec![bt], Vec::new());
        b.collations = vec!["utf8mb4_general_ci".into(), "utf8mb4_bin".into()];
        let plan = make(&a, &b);
        assert_eq!(ids(&plan), ["create:n"]);
        // A new table that names one would be refused: unchecked, with why.
        assert!(plan.items[0].blocked && !plan.items[0].destructive);
        assert!(
            plan.items[0]
                .warning
                .as_ref()
                .unwrap()
                .contains("utf8mb4_0900_ai_ci")
        );
        assert_eq!(
            plan.notes,
            ["Table t: B has no collation utf8mb4_0900_ai_ci, so B's collation stays."]
        );

        // A server that keeps no column SRIDs is not asked for one.
        let mut sa = table("p", vec![col("at", "point")]);
        sa.def.columns[0].srid = Some(4326);
        let a = defs("a", vec![sa], Vec::new());
        let mut b = defs("b", vec![table("p", vec![col("at", "point")])], Vec::new());
        assert!(safe(&make(&a, &b)).contains("SRID 4326"));
        b.srids = false;
        let plan = make(&a, &b);
        assert!(plan.items.is_empty());
        assert!(plan.notes[0].contains("SRID"), "{:?}", plan.notes);

        // Nor for a DESC index part it would store ascending, so the plan settles.
        let mut sa = table("d", vec![col("x", "int")]);
        sa.def.indexes.push(IndexDef {
            name: "ix".into(),
            kind: IndexKind::Index,
            columns: vec![IndexColumn {
                name: "x".into(),
                prefix: None,
                desc: true,
                expression: None,
            }],
            comment: String::new(),
        });
        let mut sb = table("d", vec![col("x", "int")]);
        sb.def.indexes = sa.def.indexes.clone();
        sb.def.indexes[0].columns[0].desc = false;
        let a = defs("a", vec![sa], Vec::new());
        let mut b = defs("b", vec![sb], Vec::new());
        assert!(!make(&a, &b).items.is_empty());
        b.desc_indexes = false;
        let plan = make(&a, &b);
        assert!(plan.items.is_empty(), "{:?}", plan.items);
        assert!(plan.notes[0].contains("ascending"), "{:?}", plan.notes);
    }

    #[test]
    fn two_tables_with_different_names_are_synced_by_pair() {
        let a = defs(
            "a",
            vec![with_fk(
                table(
                    "users",
                    vec![col("id", "int"), col("boss", "int"), col("email", "text")],
                ),
                fk("fk_boss", &["boss"], "users", &["id"]),
            )],
            Vec::new(),
        );
        let b = defs(
            "b",
            vec![with_fk(
                table("users_v2", vec![col("id", "int"), col("boss", "int")]),
                fk("fk_boss", &["boss"], "users_v2", &["id"]),
            )],
            Vec::new(),
        );
        let options = SyncOptions {
            pair: Some(("users".into(), "users_v2".into())),
            renames: Vec::new(),
        };
        let plan = plan(&a, &b, &options).unwrap();
        // The key points at its own table on both sides, so it is the same key.
        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].table, "users_v2");
        assert!(safe(&plan).starts_with("ALTER TABLE `b`.`users_v2`\n  ADD COLUMN `email` text"));

        // A new key on a self-referencing table points at B's table.
        let mut no_fk = b.clone();
        no_fk.tables[0].foreign_keys.clear();
        let plan = super::plan(&a, &no_fk, &options).unwrap();
        assert!(safe(&plan).contains("REFERENCES `b`.`users_v2` (`id`)"));
    }

    #[test]
    fn a_view_pair_replaces_the_view_and_a_table_view_pair_is_refused() {
        let a = defs(
            "a",
            vec![table("t", vec![col("id", "int")])],
            vec![view("a", "va", "select 1 AS `x`")],
        );
        let b = defs(
            "b",
            vec![table("t", vec![col("id", "int")])],
            vec![view("b", "vb", "select 2 AS `x`")],
        );
        let pair = |x: &str, y: &str| SyncOptions {
            pair: Some((x.into(), y.into())),
            renames: Vec::new(),
        };
        let plan = plan(&a, &b, &pair("va", "vb")).unwrap();
        assert!(safe(&plan).contains("VIEW `b`.`vb` AS select 1 AS `x`;"));
        assert!(super::plan(&a, &b, &pair("t", "vb")).is_err());
        assert!(matches!(
            super::plan(&a, &b, &pair("nope", "vb")),
            Err(AppError::NotFound(_))
        ));
    }

    #[test]
    fn create_text_is_qualified_without_touching_odd_names() {
        assert_eq!(
            qualify_create(
                "TABLE",
                "CREATE TABLE `we``ird` (\n  `id` int\n) ENGINE=InnoDB",
                "b`d",
                "we`ird"
            )
            .unwrap(),
            "CREATE TABLE `b``d`.`we``ird` (\n  `id` int\n) ENGINE=InnoDB;"
        );
        assert!(qualify_create("TABLE", "", "b", "t").is_err());
        assert_eq!(
            view_statement(
                "CREATE VIEW `a`.`v` AS select `a`.`t`.`x` AS `x` from `a`.`t` where `x` = '`a`.'",
                "a",
                "b",
                "w"
            )
            .unwrap(),
            "CREATE VIEW `b`.`w` AS select `b`.`t`.`x` AS `x` from `b`.`t` where `x` = '`a`.'"
        );
    }
}
