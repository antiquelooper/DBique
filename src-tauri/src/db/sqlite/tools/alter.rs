//! Editing a SQLite table's structure. `diff` turns the table as it is (`current`, read by
//! `apply::load`) and as the user wants it (`desired`) into statements: the ones SQLite runs
//! directly (`DROP INDEX`, `DROP COLUMN`, `RENAME COLUMN`, `ADD COLUMN`, `CREATE INDEX`) when they
//! are enough, otherwise SQLite's documented rebuild: create the new table, copy the rows, drop
//! the old table, rename the new one, recreate its indexes and triggers. It is pure and unit
//! tested; `apply` runs it in one transaction.
//!
//! The rebuild writes the new `CREATE TABLE` from the stored one (`parse`) and changes only what
//! the editor models, so CHECK, foreign keys, generated columns, COLLATE, AUTOINCREMENT, `STRICT`
//! and `WITHOUT ROWID` stay as written. Renames run after it as `RENAME COLUMN`, which SQLite
//! carries into indexes, triggers, views and foreign keys.
//!
//! What the desired side puts in a statement is checked first: names are quoted, declared types
//! and default expressions must pass a conservative scanner, literals are quoted.

pub mod apply;
pub(crate) mod parse;

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::edit::quote_str;
pub use crate::db::mysql::tools::alter::{ColumnDefault, Generated};
use crate::db::postgres::quote_ident;
use crate::db::sqlite::{MAIN, quote_schema};
use crate::error::{AppError, Result};

// --- Model ---

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnDef {
    pub name: String,
    /// Desired side only: the name the column has now, when it is renamed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed_from: Option<String>,
    /// As declared; empty for a column without a type.
    pub column_type: String,
    pub nullable: bool,
    pub default: ColumnDefault,
    /// A generated column, which the editor keeps as written.
    #[serde(default)]
    pub generated: Option<Generated>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexColumn {
    /// None for an expression.
    pub name: Option<String>,
    #[serde(default)]
    pub desc: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexDef {
    pub name: String,
    pub unique: bool,
    pub columns: Vec<IndexColumn>,
    /// A partial index's condition, as written.
    #[serde(default, rename = "where")]
    pub where_clause: Option<String>,
    /// Current side: the stored `CREATE INDEX`, which a rebuild runs again.
    #[serde(default)]
    pub sql: Option<String>,
}

/// Chosen when the table is created; an edit keeps them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableOptions {
    pub strict: bool,
    pub without_rowid: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableDef {
    /// In table order.
    pub columns: Vec<ColumnDef>,
    /// Column names in key order; empty for no primary key.
    pub primary_key: Vec<String>,
    /// The indexes made by `CREATE INDEX`; the ones behind PRIMARY KEY and UNIQUE come with the
    /// table.
    pub indexes: Vec<IndexDef>,
    pub options: TableOptions,
    /// Current side: the stored `CREATE TABLE`.
    #[serde(default)]
    pub sql: String,
    /// Current side: the stored `CREATE TRIGGER` of each of the table's triggers, oldest first.
    #[serde(default)]
    pub triggers: Vec<String>,
}

// --- Checks ---

fn invalid(why: impl std::fmt::Display) -> AppError {
    AppError::invalid(why)
}

/// SQLite compares names without regard to ASCII case.
fn key(name: &str) -> String {
    name.to_ascii_lowercase()
}

fn check_name(what: &str, name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(invalid(format!("A {what} needs a name")));
    }
    if name.contains('\0') {
        return Err(invalid(format!("{what} name {name:?} is not valid")));
    }
    Ok(())
}

pub(crate) fn check_table_name(name: &str) -> Result<()> {
    check_name("table", name)?;
    if name
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("sqlite_"))
    {
        return Err(invalid(format!(
            "{name}: names starting with sqlite_ belong to SQLite"
        )));
    }
    Ok(())
}

/// Letters, digits, `_` and spaces, then at most one size in parentheses of digits, commas and
/// spaces: `INTEGER`, `VARCHAR(255)`, `DECIMAL(10, 2)`, `UNSIGNED BIG INT`. Empty is no type.
fn check_type(raw: &str) -> Result<()> {
    let bad = |why: &str| invalid(format!("Column type {raw:?} is not accepted: {why}"));
    let t = raw.trim();
    if t.is_empty() {
        return Ok(());
    }
    let (words, size) = match t.split_once('(') {
        Some((words, size)) => (words, Some(size)),
        None => (t, None),
    };
    if !words.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return Err(bad("it must start with a letter"));
    }
    if !words
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ' ')
    {
        return Err(bad(
            "only letters, digits, spaces and a size in parentheses",
        ));
    }
    if let Some(size) = size {
        let inner = size
            .strip_suffix(')')
            .ok_or_else(|| bad("the size must end the type"))?;
        if !inner.chars().any(|c| c.is_ascii_digit())
            || !inner
                .chars()
                .all(|c| c.is_ascii_digit() || c == ',' || c == ' ')
        {
            return Err(bad("expected a size such as (10, 2)"));
        }
    }
    Ok(())
}

/// A number SQLite reads as a literal: `0`, `-1.5`, `+2e3`, `0x1F`.
fn is_number(e: &str) -> bool {
    let e = e.strip_prefix(['+', '-']).unwrap_or(e);
    if let Some(hex) = e.strip_prefix("0x").or_else(|| e.strip_prefix("0X")) {
        return !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    let (mantissa, exponent) = match e.find(['e', 'E']) {
        Some(i) => (&e[..i], Some(&e[i + 1..])),
        None => (e, None),
    };
    let digits = mantissa.bytes().filter(u8::is_ascii_digit).count();
    let dots = mantissa.bytes().filter(|&b| b == b'.').count();
    digits > 0
        && dots <= 1
        && digits + dots == mantissa.len()
        && exponent.is_none_or(|x| {
            let x = x.strip_prefix(['+', '-']).unwrap_or(x);
            !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit())
        })
}

/// A default SQLite takes without parentheses and `ADD COLUMN` accepts: a number, TRUE, FALSE or
/// a BLOB literal.
fn is_plain_literal(e: &str) -> bool {
    let blob = e
        .strip_prefix(['x', 'X'])
        .and_then(|r| r.strip_prefix('\''))
        .and_then(|r| r.strip_suffix('\''))
        .is_some_and(|h| h.len() % 2 == 0 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    blob || is_number(e) || e.eq_ignore_ascii_case("true") || e.eq_ignore_ascii_case("false")
}

/// CURRENT_TIME, CURRENT_DATE and CURRENT_TIMESTAMP: bare defaults that `ADD COLUMN` refuses.
fn is_time_keyword(e: &str) -> bool {
    ["current_time", "current_date", "current_timestamp"]
        .iter()
        .any(|k| e.eq_ignore_ascii_case(k))
}

/// Checks that `e` can sit inside parentheses without getting out of them: quotes (`'…'`, `"…"`,
/// `` `…` ``, `[…]`) close, parentheses balance and never close early, and there is no `;` or
/// comment outside a quote. Returns whether one pair of parentheses wraps all of it.
fn check_expression(e: &str) -> Result<bool> {
    let bad = |why: &str| invalid(format!("Expression {e:?} is not accepted: {why}"));
    let c: Vec<char> = e.trim().chars().collect();
    if c.is_empty() {
        return Err(bad("it is empty"));
    }
    let mut wrapped = c[0] == '(';
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    for (i, &ch) in c.iter().enumerate() {
        if ch.is_control() {
            return Err(bad("control characters are not supported"));
        }
        if let Some(q) = quote {
            // A doubled quote closes and reopens, which comes out right.
            if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' | '`' => quote = Some(ch),
            '[' => quote = Some(']'),
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1).ok_or_else(|| bad("unbalanced )"))?;
                if depth == 0 && i + 1 < c.len() {
                    wrapped = false;
                }
            }
            ';' => return Err(bad("; is not allowed")),
            '-' if c.get(i + 1) == Some(&'-') => return Err(bad("comments are not allowed")),
            '/' if c.get(i + 1) == Some(&'*') => return Err(bad("comments are not allowed")),
            _ => {}
        }
    }
    if quote.is_some() || depth != 0 {
        return Err(bad("quotes or parentheses are not closed"));
    }
    Ok(wrapped)
}

/// The default's value as SQL; None for no default. NULL on a nullable column is the same as no
/// default, and SQLite reports it as none, so it is not written.
fn default_value(c: &ColumnDef) -> Result<Option<String>> {
    Ok(match &c.default {
        ColumnDefault::Absent => None,
        ColumnDefault::Null if c.nullable => None,
        ColumnDefault::Null => {
            return Err(invalid(format!(
                "Column {} is NOT NULL, so its default cannot be NULL",
                c.name
            )));
        }
        ColumnDefault::Literal(v) if v.contains('\0') => {
            return Err(invalid(format!("The default of {} holds a NUL", c.name)));
        }
        ColumnDefault::Literal(v) => Some(quote_str(v)),
        ColumnDefault::Expr(e) => {
            let e = e.trim();
            // A literal or time keyword stands bare; an expression needs parentheses.
            if is_plain_literal(e) || is_time_keyword(e) || check_expression(e)? {
                Some(e.to_string())
            } else {
                Some(format!("({e})"))
            }
        }
    })
}

/// Whether `ADD COLUMN` takes the column: no expression or time default, and a NOT NULL one needs
/// a default that is not NULL.
pub(crate) fn addable(c: &ColumnDef) -> bool {
    match &c.default {
        ColumnDefault::Absent | ColumnDefault::Null => c.nullable,
        ColumnDefault::Literal(_) => true,
        ColumnDefault::Expr(e) => is_plain_literal(e.trim()),
    }
}

/// Defaults compare equal when they say the same: on a nullable column no default is NULL.
fn same_default(nullable: bool, a: &ColumnDefault, b: &ColumnDefault) -> bool {
    let norm = |d: &ColumnDefault| match d {
        ColumnDefault::Null if nullable => ColumnDefault::Absent,
        d => d.clone(),
    };
    norm(a) == norm(b)
}

/// `"name" TYPE [NOT NULL] [DEFAULT …]` for a column the editor made.
fn column_sql(name: &str, c: &ColumnDef) -> Result<String> {
    if c.generated.is_some() {
        return Err(invalid(format!(
            "A generated column ({}) cannot be added here",
            c.name
        )));
    }
    check_type(&c.column_type)?;
    let mut s = quote_ident(name);
    let declared = c.column_type.trim();
    if !declared.is_empty() {
        s.push(' ');
        s.push_str(declared);
    }
    if !c.nullable {
        s.push_str(" NOT NULL");
    }
    if let Some(d) = default_value(c)? {
        s.push_str(" DEFAULT ");
        s.push_str(&d);
    }
    Ok(s)
}

fn quoted_list(names: &[&str]) -> String {
    names
        .iter()
        .map(|n| quote_ident(n))
        .collect::<Vec<_>>()
        .join(", ")
}

/// What goes before a name of `schema` in a statement: nothing for `main`, as before files could
/// be attached, else `"schema".`, since a bare name is looked up in every database.
pub(crate) fn prefix(schema: &str) -> String {
    if schema.eq_ignore_ascii_case(MAIN) {
        String::new()
    } else {
        format!("{}.", quote_schema(schema))
    }
}

/// `CREATE [UNIQUE] INDEX` for an index the editor made: named columns only, no `WHERE`. The
/// index goes in the table's database, `prefix`; its `ON` table takes none.
fn index_sql(prefix: &str, table: &str, i: &IndexDef) -> Result<String> {
    if i.where_clause.is_some() {
        return Err(invalid(format!(
            "Index {}: a partial index can only be kept or dropped here",
            i.name
        )));
    }
    let parts = i
        .columns
        .iter()
        .map(|p| {
            let name = p.name.as_deref().ok_or_else(|| {
                invalid(format!(
                    "Index {}: an expression index can only be kept or dropped here",
                    i.name
                ))
            })?;
            Ok(format!(
                "{}{}",
                quote_ident(name),
                if p.desc { " DESC" } else { "" }
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(format!(
        "CREATE {}INDEX {prefix}{} ON {} ({});",
        if i.unique { "UNIQUE " } else { "" },
        quote_ident(&i.name),
        quote_ident(table),
        parts.join(", ")
    ))
}

/// The desired definition must be one SQLite can hold: named, distinct columns, a key and indexes
/// over them.
fn check(t: &TableDef) -> Result<()> {
    if t.columns.is_empty() {
        return Err(invalid("A table needs at least one column"));
    }
    let mut seen = HashSet::new();
    for c in &t.columns {
        check_name("column", &c.name)?;
        if !seen.insert(key(&c.name)) {
            return Err(invalid(format!("Column {} appears twice", c.name)));
        }
    }
    let mut in_key = HashSet::new();
    for k in &t.primary_key {
        if !seen.contains(&key(k)) {
            return Err(invalid(format!(
                "The primary key names {k}, which is not a column"
            )));
        }
        if !in_key.insert(key(k)) {
            return Err(invalid(format!("Column {k} is in the primary key twice")));
        }
    }
    let mut names = HashSet::new();
    for i in &t.indexes {
        check_name("index", &i.name)?;
        if !names.insert(key(&i.name)) {
            return Err(invalid(format!("Index {} appears twice", i.name)));
        }
        if i.columns.is_empty() {
            return Err(invalid(format!("Index {} has no columns", i.name)));
        }
        if let Some(n) = i
            .columns
            .iter()
            .filter_map(|p| p.name.as_deref())
            .find(|n| !seen.contains(&key(n)))
        {
            return Err(invalid(format!(
                "Index {} names {n}, which is not a column",
                i.name
            )));
        }
    }
    Ok(())
}

// --- Plan ---

/// What turns `current` into `desired`.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// The statements inside the transaction, in order, each ending in `;`.
    pub statements: Vec<String>,
    /// The table is rebuilt: foreign keys are off around the transaction and are checked before
    /// it commits.
    pub rebuild: bool,
    /// Notes for the review, from the two definitions alone.
    pub warnings: Vec<String>,
    /// Drops a column.
    pub destructive: bool,
    /// Columns (by current name) that become NOT NULL, and whether a default fills their NULLs:
    /// the review counts the NULLs.
    pub not_null: Vec<(String, bool)>,
}

impl Plan {
    /// Every statement `apply` runs on a table of `schema`, the transaction and the foreign key
    /// switch included, for the review. `foreign_keys`: enforcement is on in the connection.
    pub fn script(&self, schema: &str, foreign_keys: bool) -> Vec<String> {
        let switch = self.rebuild && foreign_keys;
        let mut out = Vec::new();
        if switch {
            out.push("PRAGMA foreign_keys = OFF;".to_string());
        }
        out.push("BEGIN IMMEDIATE;".into());
        out.extend(self.statements.iter().cloned());
        if self.rebuild {
            out.push(format!("PRAGMA {}foreign_key_check;", prefix(schema)));
        }
        out.push("COMMIT;".into());
        if switch {
            out.push("PRAGMA foreign_keys = ON;".into());
        }
        out
    }
}

/// The text of the review: warnings as SQL comments, then the statements.
pub fn script(warnings: &[String], statements: &[String]) -> String {
    crate::db::mysql::tools::alter::script(warnings, statements)
}

/// For each desired column the index of the current column it is, if any, and the current columns
/// that are gone. Renames claim their column first, so a rename and a new column can swap names.
fn match_columns(cur: &TableDef, des: &TableDef) -> Result<(Vec<Option<usize>>, Vec<usize>)> {
    let by_name: HashMap<String, usize> = cur
        .columns
        .iter()
        .enumerate()
        .map(|(i, c)| (key(&c.name), i))
        .collect();
    let mut origin: Vec<Option<usize>> = vec![None; des.columns.len()];
    let mut claimed = HashSet::new();
    for (di, d) in des.columns.iter().enumerate() {
        if let Some(from) = &d.renamed_from {
            let ci = by_name.get(&key(from)).ok_or_else(|| {
                invalid(format!(
                    "Column {from}, which {} is renamed from, does not exist",
                    d.name
                ))
            })?;
            if !claimed.insert(*ci) {
                return Err(invalid(format!("Column {from} is renamed twice")));
            }
            origin[di] = Some(*ci);
        }
    }
    for (di, d) in des.columns.iter().enumerate() {
        if d.renamed_from.is_none()
            && let Some(ci) = by_name.get(&key(&d.name))
            && claimed.insert(*ci)
        {
            origin[di] = Some(*ci);
        }
    }
    let dropped = (0..cur.columns.len())
        .filter(|ci| !claimed.contains(ci))
        .collect();
    Ok((origin, dropped))
}

/// A name for a column on its way to another one, not among `taken`.
fn spare(taken: &HashSet<String>) -> String {
    (1..)
        .map(|n| format!("_dbique_tmp{n}"))
        .find(|n| !taken.contains(&key(n)))
        .unwrap_or_default()
}

/// `RENAME COLUMN` statements on `target`, the table as statements name it, that move each column
/// of `pending` from its first name to its second. `taken` holds the table's column names at the
/// start. Where every target is still
/// held, as when two columns swap names or only the case changes, a column steps aside through a
/// spare name first.
fn renames(
    target: &str,
    mut pending: Vec<(String, String)>,
    mut taken: HashSet<String>,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut rename = |from: &str, to: &str, taken: &mut HashSet<String>| {
        taken.remove(&key(from));
        taken.insert(key(to));
        out.push(format!(
            "ALTER TABLE {target} RENAME COLUMN {} TO {};",
            quote_ident(from),
            quote_ident(to)
        ));
    };
    while !pending.is_empty() {
        if let Some(i) = pending.iter().position(|(_, to)| !taken.contains(&key(to))) {
            let (from, to) = pending.remove(i);
            rename(&from, &to, &mut taken);
        } else {
            let step = spare(&taken);
            let from = std::mem::replace(&mut pending[0].0, step.clone());
            rename(&from, &step, &mut taken);
        }
    }
    out
}

/// Same index once current column names are mapped to desired ones.
fn same_index(a: &IndexDef, b: &IndexDef, renamed: &HashMap<String, String>) -> bool {
    let mapped = |n: &Option<String>| {
        n.as_deref()
            .map(|n| renamed.get(&key(n)).cloned().unwrap_or_else(|| key(n)))
    };
    key(&a.name) == key(&b.name)
        && a.unique == b.unique
        && a.where_clause == b.where_clause
        && a.columns.len() == b.columns.len()
        && a.columns
            .iter()
            .zip(&b.columns)
            .all(|(x, y)| x.desc == y.desc && mapped(&x.name) == y.name.as_deref().map(key))
}

/// The statements that turn `current` (with its stored SQL), a table of `schema`, into `desired`;
/// none when they are the same. `temp` names the new table of a rebuild and must be free.
pub fn diff(
    schema: &str,
    table: &str,
    current: &TableDef,
    desired: &TableDef,
    temp: &str,
) -> Result<Plan> {
    check(desired)?;
    let schema = prefix(schema);
    let target = format!("{schema}{}", quote_ident(table));
    if desired.options != current.options {
        return Err(invalid(
            "STRICT and WITHOUT ROWID are set when a table is created and cannot change here",
        ));
    }
    let parsed = parse::create_table(&current.sql)?;
    let mut plan = Plan::default();
    let (origin, dropped) = match_columns(current, desired)?;

    // Columns.
    let mut must_rebuild = false;
    for (di, d) in desired.columns.iter().enumerate() {
        match origin[di] {
            Some(ci) if current.columns[ci].generated != d.generated => {
                return Err(invalid(format!(
                    "Generated column {} cannot be changed here",
                    d.name
                )));
            }
            Some(_) => {}
            None if d.generated.is_some() => {
                return Err(invalid(format!(
                    "A generated column ({}) cannot be added here",
                    d.name
                )));
            }
            None => must_rebuild |= !addable(d),
        }
    }
    let mut changed = vec![false; desired.columns.len()];
    for (di, d) in desired.columns.iter().enumerate() {
        let Some(ci) = origin[di] else { continue };
        let c = &current.columns[ci];
        let typed = c.column_type.trim() != d.column_type.trim();
        changed[di] = typed
            || c.nullable != d.nullable
            || !same_default(c.nullable && d.nullable, &c.default, &d.default);
        if typed {
            check_type(&d.column_type)?;
            plan.warnings.push(format!(
                "Column {} changes type from {} to {}: values are converted as they are copied.",
                d.name,
                if c.column_type.trim().is_empty() {
                    "none"
                } else {
                    c.column_type.trim()
                },
                if d.column_type.trim().is_empty() {
                    "none"
                } else {
                    d.column_type.trim()
                },
            ));
        }
        if c.nullable && !d.nullable {
            let filled = !matches!(d.default, ColumnDefault::Absent | ColumnDefault::Null);
            plan.not_null.push((c.name.clone(), filled));
        }
    }
    must_rebuild |= changed.iter().any(|&c| c);
    for &ci in &dropped {
        let name = &current.columns[ci].name;
        plan.warnings
            .push(format!("Dropping column {name} deletes its data."));
        plan.destructive = true;
        // DROP COLUMN refuses a key, UNIQUE or foreign key column; the rebuild just leaves it out.
        let text = parsed
            .column(name)
            .ok_or_else(|| invalid(format!("Column {name} is not in the CREATE TABLE text")))?;
        must_rebuild |= text.parts.iter().any(|p| {
            matches!(
                p.kind,
                parse::PartKind::PrimaryKey | parse::PartKind::Unique | parse::PartKind::References
            )
        });
    }
    // ADD COLUMN only appends, and nothing else moves a column.
    let kept: Vec<usize> = origin.iter().flatten().copied().collect();
    let last_kept = origin.iter().rposition(Option::is_some);
    must_rebuild |= kept.windows(2).any(|w| w[0] > w[1])
        || origin
            .iter()
            .enumerate()
            .any(|(di, o)| o.is_none() && last_kept.is_some_and(|l| di < l));

    // Keys, by desired names.
    let renamed: HashMap<String, String> = origin
        .iter()
        .enumerate()
        .filter_map(|(di, o)| {
            o.map(|ci| {
                (
                    key(&current.columns[ci].name),
                    key(&desired.columns[di].name),
                )
            })
        })
        .collect();
    let mapped_pk: Vec<String> = current
        .primary_key
        .iter()
        .map(|n| renamed.get(&key(n)).cloned().unwrap_or_else(|| key(n)))
        .collect();
    let pk_changed = mapped_pk
        != desired
            .primary_key
            .iter()
            .map(|n| key(n))
            .collect::<Vec<_>>();
    must_rebuild |= pk_changed;

    let kept_index = |i: &IndexDef| desired.indexes.iter().any(|d| same_index(i, d, &renamed));
    let new_indexes: Vec<&IndexDef> = desired
        .indexes
        .iter()
        .filter(|d| !current.indexes.iter().any(|i| same_index(i, d, &renamed)))
        .collect();
    for i in &current.indexes {
        if !desired.indexes.iter().any(|d| key(&d.name) == key(&i.name)) {
            plan.warnings.push(format!("Dropping index {}.", i.name));
        }
    }

    // Column renames happen last, in SQLite's own RENAME COLUMN.
    let pending: Vec<(String, String)> = origin
        .iter()
        .enumerate()
        .filter_map(|(di, o)| {
            o.map(|ci| {
                (
                    current.columns[ci].name.clone(),
                    desired.columns[di].name.clone(),
                )
            })
        })
        .filter(|(from, to)| from != to)
        .collect();

    if !must_rebuild {
        for i in &current.indexes {
            if !kept_index(i) {
                plan.statements
                    .push(format!("DROP INDEX {schema}{};", quote_ident(&i.name)));
            }
        }
        for &ci in &dropped {
            plan.statements.push(format!(
                "ALTER TABLE {target} DROP COLUMN {};",
                quote_ident(&current.columns[ci].name)
            ));
        }
        let taken = kept
            .iter()
            .map(|&ci| key(&current.columns[ci].name))
            .collect();
        plan.statements.extend(renames(&target, pending, taken));
        for (di, d) in desired.columns.iter().enumerate() {
            if origin[di].is_none() {
                plan.statements.push(format!(
                    "ALTER TABLE {target} ADD COLUMN {};",
                    column_sql(&d.name, d)?
                ));
            }
        }
        for i in new_indexes {
            plan.statements.push(index_sql(&schema, table, i)?);
        }
        return Ok(plan);
    }

    plan.rebuild = true;
    plan.warnings.push(
        "The table is rebuilt: its rows are copied into a new table, which takes time and room \
         on a big table."
            .into(),
    );
    // Kept columns keep their current names through the rebuild and are renamed after it; a new
    // column whose name one of them still holds steps aside until then.
    let current_names: HashSet<String> = kept
        .iter()
        .map(|&ci| key(&current.columns[ci].name))
        .collect();
    let mut taken = current_names.clone();
    let mut pending = pending;
    let mut build: Vec<String> = Vec::with_capacity(desired.columns.len());
    for (di, d) in desired.columns.iter().enumerate() {
        let name = match origin[di] {
            Some(ci) => current.columns[ci].name.clone(),
            None if current_names.contains(&key(&d.name)) => {
                let step = spare(&taken);
                pending.push((step.clone(), d.name.clone()));
                step
            }
            None => d.name.clone(),
        };
        taken.insert(key(&name));
        build.push(name);
    }

    let sql = current.sql.as_str();
    let mut lines = Vec::new();
    for (di, d) in desired.columns.iter().enumerate() {
        let Some(ci) = origin[di] else {
            lines.push(column_sql(&build[di], d)?);
            continue;
        };
        let c = &current.columns[ci];
        let text = parsed
            .column(&c.name)
            .ok_or_else(|| invalid(format!("Column {} is not in the CREATE TABLE text", c.name)))?;
        let pk_part = |p: &parse::Part| pk_changed && p.kind == parse::PartKind::PrimaryKey;
        for p in text.parts.iter().filter(|p| pk_part(p)) {
            if sql[p.span.clone()]
                .to_ascii_lowercase()
                .contains("autoincrement")
            {
                plan.warnings.push(format!(
                    "Column {} loses AUTOINCREMENT with the primary key.",
                    d.name
                ));
            }
        }
        if !changed[di] && !text.parts.iter().any(pk_part) {
            lines.push(sql[text.span.clone()].to_string());
            continue;
        }
        let null_changed = c.nullable != d.nullable;
        let default_changed = !same_default(c.nullable && d.nullable, &c.default, &d.default);
        let mut s = sql[text.name_span.clone()].to_string();
        let declared = if c.column_type.trim() == d.column_type.trim() {
            text.type_span.clone().map_or("", |r| &sql[r])
        } else {
            d.column_type.trim()
        };
        if !declared.is_empty() {
            s.push(' ');
            s.push_str(declared);
        }
        for p in &text.parts {
            let gone = match p.kind {
                parse::PartKind::NotNull | parse::PartKind::Null => null_changed,
                parse::PartKind::Default => default_changed,
                _ => pk_part(p),
            };
            if !gone {
                s.push(' ');
                s.push_str(&sql[p.span.clone()]);
            }
        }
        if null_changed && !d.nullable {
            s.push_str(" NOT NULL");
        }
        if default_changed && let Some(v) = default_value(d)? {
            s.push_str(" DEFAULT ");
            s.push_str(&v);
        }
        lines.push(s);
    }
    if pk_changed && !desired.primary_key.is_empty() {
        let index_of: HashMap<String, usize> = desired
            .columns
            .iter()
            .enumerate()
            .map(|(di, d)| (key(&d.name), di))
            .collect();
        let names: Vec<&str> = desired
            .primary_key
            .iter()
            .filter_map(|k| index_of.get(&key(k)).map(|&di| build[di].as_str()))
            .collect();
        lines.push(format!("PRIMARY KEY ({})", quoted_list(&names)));
    }
    for k in &parsed.constraints {
        if !(pk_changed && k.primary_key) {
            lines.push(sql[k.span.clone()].to_string());
        }
    }
    let create = format!(
        "CREATE TABLE {schema}{} (\n  {}\n){};",
        quote_ident(temp),
        lines.join(",\n  "),
        sql[parsed.tail.clone()].trim_end()
    );

    // Copy what the columns that stay hold; generated ones compute themselves.
    let mut into = Vec::new();
    let mut from = Vec::new();
    if !current.options.without_rowid
        && let Some(alias) = rowid_name(
            current
                .columns
                .iter()
                .map(|c| c.name.as_str())
                .chain(build.iter().map(String::as_str)),
        )
    {
        into.push(alias.to_string());
        from.push(alias.to_string());
    }
    for (di, d) in desired.columns.iter().enumerate() {
        let Some(ci) = origin[di] else { continue };
        let c = &current.columns[ci];
        if c.generated.is_some() {
            continue;
        }
        into.push(quote_ident(&build[di]));
        let fill = (c.nullable && !d.nullable)
            .then(|| default_value(d))
            .transpose()?
            .flatten();
        from.push(match fill {
            Some(v) => format!("COALESCE({}, {v})", quote_ident(&c.name)),
            None => quote_ident(&c.name),
        });
    }
    plan.statements
        .extend(rebuild(&schema, table, temp, create, &into, &from));
    for i in &current.indexes {
        if kept_index(i) {
            let stored = i
                .sql
                .as_deref()
                .ok_or_else(|| invalid(format!("Index {} has no stored definition", i.name)))?;
            plan.statements
                .push(format!("{};", in_schema(stored, &schema)?));
        }
    }
    for t in &current.triggers {
        plan.statements.push(format!("{};", in_schema(t, &schema)?));
    }
    plan.statements.extend(renames(&target, pending, taken));
    for i in new_indexes {
        plan.statements.push(index_sql(&schema, table, i)?);
    }
    Ok(plan)
}

/// The name a rebuild copies the rowid under, so rows keep it: other tables, full-text indexes and
/// programs may point at it. Goes first in the copy, so an INTEGER PRIMARY KEY column copied after
/// it wins. `None` when columns of the old or new table take all three names. Both tables must be
/// rowid tables.
pub(crate) fn rowid_name<'a>(
    columns: impl Iterator<Item = &'a str> + Clone,
) -> Option<&'static str> {
    ["rowid", "_rowid_", "oid"]
        .into_iter()
        .find(|alias| !columns.clone().any(|c| key(c) == *alias))
}

/// SQLite's rebuild of `table` of the database `prefix` names, once `create` is the statement
/// that makes its new table `temp`: create it, copy the rows (`into` the new columns `from` the
/// old ones), carry the AUTOINCREMENT counter, drop the old table and give the new one its name.
/// Its indexes and triggers are gone with the old table: the caller makes them again.
pub(crate) fn rebuild(
    prefix: &str,
    table: &str,
    temp: &str,
    create: String,
    into: &[String],
    from: &[String],
) -> Vec<String> {
    let target = format!("{prefix}{}", quote_ident(table));
    let autoincrement = parse::tokens(&create)
        .iter()
        .any(|t| t.kind == parse::Kind::Word && t.text == "autoincrement");
    let mut out = vec![create];
    if !into.is_empty() {
        out.push(format!(
            "INSERT INTO {prefix}{} ({})\n  SELECT {} FROM {target};",
            quote_ident(temp),
            into.join(", "),
            from.join(", "),
        ));
    }
    if autoincrement {
        // The copy set the new table's counter to its largest key; the old one may be past it.
        out.push(format!(
            "DELETE FROM {prefix}sqlite_sequence WHERE name = {};",
            quote_str(temp)
        ));
        out.push(format!(
            "INSERT INTO {prefix}sqlite_sequence (name, seq)\n  \
             SELECT {}, seq FROM {prefix}sqlite_sequence WHERE name = {};",
            quote_str(temp),
            quote_str(table)
        ));
    }
    out.push(format!("DROP TABLE {target};"));
    // Views and triggers elsewhere name the table, which does not exist for a moment: the legacy
    // rename neither checks nor rewrites them, and they find the new table under the old name.
    out.push("PRAGMA legacy_alter_table = ON;".into());
    out.push(format!(
        "ALTER TABLE {prefix}{} RENAME TO {};",
        quote_ident(temp),
        quote_ident(table)
    ));
    out.push("PRAGMA legacy_alter_table = OFF;".into());
    out
}

/// A stored `CREATE TABLE`, `INDEX`, `VIEW` or `TRIGGER` that runs in the database `prefix`
/// names: SQLite stores the text without it.
pub(crate) fn in_schema(sql: &str, prefix: &str) -> Result<String> {
    if prefix.is_empty() {
        return Ok(sql.to_string());
    }
    let at = parse::created_name(sql)
        .ok_or_else(|| invalid(format!("Cannot find the name in {sql}")))?;
    Ok(format!("{}{prefix}{}", &sql[..at], &sql[at..]))
}

/// `CREATE TABLE` for a new table of `schema` with this structure, then a `CREATE INDEX` for each
/// index.
pub fn create_statements(schema: &str, table: &str, def: &TableDef) -> Result<Vec<String>> {
    check_table_name(table)?;
    check(def)?;
    if def.columns.iter().any(|c| c.renamed_from.is_some()) {
        return Err(invalid("A new table has no column to rename"));
    }
    if def.options.without_rowid && def.primary_key.is_empty() {
        return Err(invalid("A WITHOUT ROWID table needs a primary key"));
    }
    let mut lines = def
        .columns
        .iter()
        .map(|c| column_sql(&c.name, c))
        .collect::<Result<Vec<_>>>()?;
    if !def.primary_key.is_empty() {
        let names: Vec<&str> = def.primary_key.iter().map(String::as_str).collect();
        lines.push(format!("PRIMARY KEY ({})", quoted_list(&names)));
    }
    let options: Vec<&str> = [
        (def.options.strict, "STRICT"),
        (def.options.without_rowid, "WITHOUT ROWID"),
    ]
    .into_iter()
    .filter_map(|(on, word)| on.then_some(word))
    .collect();
    let schema = prefix(schema);
    let mut out = vec![format!(
        "CREATE TABLE {schema}{} (\n  {}\n){};",
        quote_ident(table),
        lines.join(",\n  "),
        if options.is_empty() {
            String::new()
        } else {
            format!(" {}", options.join(", "))
        }
    )];
    for i in &def.indexes {
        out.push(index_sql(&schema, table, i)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One change to a definition.
    type Change = Box<dyn Fn(&mut TableDef)>;

    fn col(name: &str, column_type: &str) -> ColumnDef {
        ColumnDef {
            name: name.into(),
            renamed_from: None,
            column_type: column_type.into(),
            nullable: true,
            default: ColumnDefault::Absent,
            generated: None,
        }
    }

    fn index(name: &str, columns: &[&str]) -> IndexDef {
        IndexDef {
            name: name.into(),
            unique: false,
            columns: columns
                .iter()
                .map(|c| IndexColumn {
                    name: Some((*c).into()),
                    desc: false,
                })
                .collect(),
            where_clause: None,
            sql: None,
        }
    }

    /// `t` as `sql` declares it: id INTEGER PRIMARY KEY, a TEXT, b INT DEFAULT 0, one index on a.
    fn table() -> TableDef {
        let mut b = col("b", "INT");
        b.default = ColumnDefault::Expr("0".into());
        let mut ix = index("ix_a", &["a"]);
        ix.sql = Some("CREATE INDEX ix_a ON t (a)".into());
        TableDef {
            columns: vec![col("id", "INTEGER"), col("a", "TEXT"), b],
            primary_key: vec!["id".into()],
            indexes: vec![ix],
            options: TableOptions::default(),
            sql: "CREATE TABLE t (id INTEGER PRIMARY KEY AUTOINCREMENT, \
                  a TEXT CHECK (a <> '') COLLATE NOCASE, b INT DEFAULT 0)"
                .into(),
            triggers: vec!["CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END".into()],
        }
    }

    fn plan(desired: &TableDef) -> Plan {
        diff("main", "t", &table(), desired, "_new").unwrap()
    }

    #[test]
    fn the_same_table_needs_nothing() {
        let p = plan(&table());
        assert_eq!(p, Plan::default());
        // NULL and no default are the same on a nullable column.
        let mut d = table();
        d.columns[1].default = ColumnDefault::Null;
        assert!(plan(&d).statements.is_empty());
    }

    #[test]
    fn direct_changes_use_alter_table_and_index_statements() {
        let mut d = table();
        d.columns[1].renamed_from = Some("a".into());
        d.columns[1].name = "title".into();
        d.columns.remove(2);
        let mut added = col("c", "REAL");
        added.default = ColumnDefault::Literal("it's".into());
        added.nullable = false;
        d.columns.push(added);
        d.indexes = vec![IndexDef {
            unique: true,
            ..index("ux", &["title"])
        }];
        d.indexes[0].columns[0].desc = true;
        let p = plan(&d);
        assert!(!p.rebuild);
        assert!(p.destructive);
        assert_eq!(
            p.statements,
            [
                "DROP INDEX \"ix_a\";",
                "ALTER TABLE \"t\" DROP COLUMN \"b\";",
                "ALTER TABLE \"t\" RENAME COLUMN \"a\" TO \"title\";",
                "ALTER TABLE \"t\" ADD COLUMN \"c\" REAL NOT NULL DEFAULT 'it''s';",
                "CREATE UNIQUE INDEX \"ux\" ON \"t\" (\"title\" DESC);",
            ]
        );
        assert_eq!(
            p.script("main", true),
            [
                vec!["BEGIN IMMEDIATE;".to_string()],
                p.statements.clone(),
                vec!["COMMIT;".to_string()]
            ]
            .concat()
        );
        // A renamed column does not change its index.
        let mut d = table();
        d.columns[1].renamed_from = Some("a".into());
        d.columns[1].name = "z".into();
        d.indexes[0].columns[0].name = Some("z".into());
        assert_eq!(
            plan(&d).statements,
            ["ALTER TABLE \"t\" RENAME COLUMN \"a\" TO \"z\";"]
        );
    }

    #[test]
    fn swapped_and_recased_names_go_through_a_spare_name() {
        let mut d = table();
        d.columns[1].renamed_from = Some("a".into());
        d.columns[1].name = "b".into();
        d.columns[2].renamed_from = Some("b".into());
        d.columns[2].name = "a".into();
        d.indexes[0].columns[0].name = Some("b".into());
        assert_eq!(
            plan(&d).statements,
            [
                "ALTER TABLE \"t\" RENAME COLUMN \"a\" TO \"_dbique_tmp1\";",
                "ALTER TABLE \"t\" RENAME COLUMN \"b\" TO \"a\";",
                "ALTER TABLE \"t\" RENAME COLUMN \"_dbique_tmp1\" TO \"b\";",
            ]
        );
        let mut d = table();
        d.columns[1].name = "A".into();
        d.columns[1].renamed_from = Some("a".into());
        d.indexes[0].columns[0].name = Some("A".into());
        assert_eq!(
            plan(&d).statements,
            [
                "ALTER TABLE \"t\" RENAME COLUMN \"a\" TO \"_dbique_tmp1\";",
                "ALTER TABLE \"t\" RENAME COLUMN \"_dbique_tmp1\" TO \"A\";",
            ]
        );
    }

    #[test]
    fn each_change_add_column_cannot_take_rebuilds() {
        let cases: Vec<(&str, Change)> = vec![
            (
                "type",
                Box::new(|d| d.columns[2].column_type = "REAL".into()),
            ),
            ("not null", Box::new(|d| d.columns[1].nullable = false)),
            (
                "default",
                Box::new(|d| d.columns[2].default = ColumnDefault::Expr("1".into())),
            ),
            ("key", Box::new(|d| d.primary_key = vec!["a".into()])),
            ("order", Box::new(|d| d.columns.swap(1, 2))),
            (
                "new first",
                Box::new(|d| d.columns.insert(0, col("n", "INT"))),
            ),
            (
                "new with a time default",
                Box::new(|d| {
                    let mut c = col("n", "TEXT");
                    c.default = ColumnDefault::Expr("CURRENT_TIMESTAMP".into());
                    d.columns.push(c);
                }),
            ),
            (
                "new NOT NULL without default",
                Box::new(|d| {
                    let mut c = col("n", "TEXT");
                    c.nullable = false;
                    d.columns.push(c);
                }),
            ),
            (
                "drop the key column",
                Box::new(|d| {
                    d.columns.remove(0);
                    d.primary_key.clear();
                }),
            ),
        ];
        for (what, change) in cases {
            let mut d = table();
            change(&mut d);
            let p = plan(&d);
            assert!(p.rebuild, "{what}");
            assert_eq!(
                p.statements[0].lines().next(),
                Some("CREATE TABLE \"_new\" ("),
                "{what}"
            );
        }
    }

    #[test]
    fn a_rebuild_keeps_what_the_editor_does_not_model() {
        let mut d = table();
        d.columns[1].column_type = "VARCHAR(20)".into();
        d.columns[1].nullable = false;
        d.columns[1].default = ColumnDefault::Literal("x".into());
        d.columns[2].renamed_from = Some("b".into());
        d.columns[2].name = "a2".into();
        // Takes the name the renamed column leaves.
        d.columns.push(col("b", "INT"));
        let p = plan(&d);
        assert!(p.rebuild);
        assert_eq!(p.not_null, [("a".to_string(), true)]);
        assert_eq!(
            p.statements,
            [
                "CREATE TABLE \"_new\" (\n  id INTEGER PRIMARY KEY AUTOINCREMENT,\n  \
                 a VARCHAR(20) CHECK (a <> '') COLLATE NOCASE NOT NULL DEFAULT 'x',\n  \
                 b INT DEFAULT 0,\n  \"_dbique_tmp1\" INT\n);",
                "INSERT INTO \"_new\" (rowid, \"id\", \"a\", \"b\")\n  \
                 SELECT rowid, \"id\", COALESCE(\"a\", 'x'), \"b\" FROM \"t\";",
                "DELETE FROM sqlite_sequence WHERE name = '_new';",
                "INSERT INTO sqlite_sequence (name, seq)\n  \
                 SELECT '_new', seq FROM sqlite_sequence WHERE name = 't';",
                "DROP TABLE \"t\";",
                "PRAGMA legacy_alter_table = ON;",
                "ALTER TABLE \"_new\" RENAME TO \"t\";",
                "PRAGMA legacy_alter_table = OFF;",
                "CREATE INDEX ix_a ON t (a);",
                "CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END;",
                "ALTER TABLE \"t\" RENAME COLUMN \"b\" TO \"a2\";",
                "ALTER TABLE \"t\" RENAME COLUMN \"_dbique_tmp1\" TO \"b\";",
            ]
        );
        let script = p.script("main", true);
        assert_eq!(
            script.first().map(String::as_str),
            Some("PRAGMA foreign_keys = OFF;")
        );
        assert_eq!(
            &script[script.len() - 3..],
            [
                "PRAGMA foreign_key_check;",
                "COMMIT;",
                "PRAGMA foreign_keys = ON;"
            ]
        );
    }

    #[test]
    fn a_new_key_replaces_the_old_one_and_its_autoincrement() {
        let mut d = table();
        d.primary_key = vec!["id".into(), "a".into()];
        d.columns[1].nullable = false;
        let p = plan(&d);
        assert!(
            p.statements[0].contains("  id INTEGER,\n"),
            "{}",
            p.statements[0]
        );
        assert!(
            p.statements[0].ends_with("PRIMARY KEY (\"id\", \"a\")\n);"),
            "{}",
            p.statements[0]
        );
        assert!(!p.statements.iter().any(|s| s.contains("sqlite_sequence")));
        assert!(p.warnings.iter().any(|w| w.contains("AUTOINCREMENT")));
        assert_eq!(p.not_null, [("a".to_string(), false)]);
    }

    #[test]
    fn dropping_a_unique_or_referencing_column_rebuilds() {
        let mut cur = table();
        cur.sql = "CREATE TABLE t (id INTEGER PRIMARY KEY AUTOINCREMENT, a TEXT UNIQUE, \
                   b INT DEFAULT 0 REFERENCES p (id))"
            .into();
        for gone in [1, 2] {
            let mut d = cur.clone();
            d.columns.remove(gone);
            d.indexes.clear();
            let p = diff("main", "t", &cur, &d, "_new").unwrap();
            assert!(p.rebuild && p.destructive);
        }
        // Without such a constraint it is a plain DROP COLUMN.
        let mut d = table();
        d.columns.remove(2);
        assert_eq!(
            plan(&d).statements,
            ["ALTER TABLE \"t\" DROP COLUMN \"b\";"]
        );
    }

    #[test]
    fn generated_columns_and_table_constraints_survive_a_rebuild() {
        let cur = TableDef {
            columns: vec![
                col("a", "INT"),
                ColumnDef {
                    generated: Some(Generated {
                        expression: "a * 2".into(),
                        stored: true,
                    }),
                    ..col("g", "INT")
                },
            ],
            primary_key: vec![],
            indexes: vec![],
            options: TableOptions {
                strict: true,
                without_rowid: false,
            },
            sql: "CREATE TABLE t (a INT, g INT GENERATED ALWAYS AS (a * 2) STORED, \
                  CHECK (a > 0), FOREIGN KEY (a) REFERENCES p (id)) STRICT"
                .into(),
            triggers: vec![],
        };
        let mut d = cur.clone();
        d.columns[0].nullable = false;
        let p = diff("main", "t", &cur, &d, "_new").unwrap();
        assert_eq!(
            &p.statements[..2],
            [
                "CREATE TABLE \"_new\" (\n  a INT NOT NULL,\n  \
                 g INT GENERATED ALWAYS AS (a * 2) STORED,\n  CHECK (a > 0),\n  \
                 FOREIGN KEY (a) REFERENCES p (id)\n) STRICT;",
                "INSERT INTO \"_new\" (rowid, \"a\")\n  SELECT rowid, \"a\" FROM \"t\";",
            ]
        );
        let mut d = cur.clone();
        d.columns[1].generated = None;
        assert!(diff("main", "t", &cur, &d, "_new").is_err());
        let mut d = cur.clone();
        d.options.strict = false;
        assert!(diff("main", "t", &cur, &d, "_new").is_err());
    }

    #[test]
    fn desired_definitions_are_checked() {
        let bad: Vec<Change> = vec![
            Box::new(|d| d.columns[1].column_type = "TEXT); DROP TABLE x; --".into()),
            Box::new(|d| d.columns[1].column_type = "INT(1))".into()),
            Box::new(|d| d.columns[1].column_type = "1INT".into()),
            Box::new(|d| d.columns[2].default = ColumnDefault::Expr("1); DROP TABLE x".into())),
            Box::new(|d| d.columns[2].default = ColumnDefault::Expr("1 -- x".into())),
            Box::new(|d| d.columns[2].default = ColumnDefault::Expr("(1))".into())),
            Box::new(|d| d.columns[2].default = ColumnDefault::Expr("'a".into())),
            Box::new(|d| {
                d.columns[2].nullable = false;
                d.columns[2].default = ColumnDefault::Null;
            }),
            Box::new(|d| d.columns[2].name = "A".into()),
            Box::new(|d| d.columns[2].name = " ".into()),
            Box::new(|d| d.primary_key = vec!["nope".into()]),
            Box::new(|d| d.indexes.push(index("ix_a", &["b"]))),
            Box::new(|d| d.indexes.push(index("ix_b", &["nope"]))),
            Box::new(|d| d.indexes.push(index("ix_b", &[]))),
            Box::new(|d| {
                let mut i = index("ix_b", &["b"]);
                i.columns[0].name = None;
                d.indexes.push(i);
            }),
            Box::new(|d| {
                let mut i = index("ix_b", &["b"]);
                i.where_clause = Some("b > 0".into());
                d.indexes.push(i);
            }),
            Box::new(|d| d.columns[0].renamed_from = Some("nope".into())),
            Box::new(|d| d.columns.clear()),
        ];
        for (n, change) in bad.into_iter().enumerate() {
            let mut d = table();
            change(&mut d);
            assert!(diff("main", "t", &table(), &d, "_new").is_err(), "case {n}");
        }
        for ok in ["DECIMAL(10, 2)", "UNSIGNED BIG INT", "varchar(255)", ""] {
            assert!(check_type(ok).is_ok(), "{ok}");
        }
        for (e, sql) in [
            ("-1.5e3", "-1.5e3"),
            ("0x1F", "0x1F"),
            ("TRUE", "TRUE"),
            ("X'00ff'", "X'00ff'"),
            ("current_timestamp", "current_timestamp"),
            ("random()", "(random())"),
            ("(1 + 2)", "(1 + 2)"),
            ("'a;b' || [c]", "('a;b' || [c])"),
        ] {
            let mut c = col("c", "");
            c.default = ColumnDefault::Expr(e.into());
            assert_eq!(default_value(&c).unwrap().as_deref(), Some(sql), "{e}");
        }
    }

    #[test]
    fn creates_a_table_with_its_options_and_indexes() {
        let mut id = col("id", "INTEGER");
        id.nullable = false;
        let mut name = col("name", "TEXT");
        name.default = ColumnDefault::Literal("".into());
        let def = TableDef {
            columns: vec![id, name],
            primary_key: vec!["id".into()],
            indexes: vec![index("ix_name", &["name"])],
            options: TableOptions {
                strict: true,
                without_rowid: true,
            },
            sql: String::new(),
            triggers: vec![],
        };
        assert_eq!(
            create_statements("main", "my t", &def).unwrap(),
            [
                "CREATE TABLE \"my t\" (\n  \"id\" INTEGER NOT NULL,\n  \"name\" TEXT DEFAULT '',\n  \
                 PRIMARY KEY (\"id\")\n) STRICT, WITHOUT ROWID;",
                "CREATE INDEX \"ix_name\" ON \"my t\" (\"name\");",
            ]
        );
        assert!(create_statements("main", "sqlite_x", &def).is_err());
        let mut keyless = def.clone();
        keyless.primary_key.clear();
        assert!(create_statements("main", "t", &keyless).is_err());
        let mut renamed = def;
        renamed.columns[0].renamed_from = Some("x".into());
        assert!(create_statements("main", "t", &renamed).is_err());
    }
}
