//! Editing a table's structure. `diff` turns the table as it is (`current`) and as
//! the user wants it (`desired`) into `ALTER TABLE` clauses. It is pure and unit tested, and the
//! schema sync (`sync`) uses it the same way: diff table B against table A to get the
//! `ALTER` that makes B like A. `table_def` reads a `TableDef` from information_schema (`load_many`
//! reads a whole database in a few queries); `preview` and `apply` are what the commands run.
//!
//! Everything the desired side puts in a statement is checked first: identifiers are quoted,
//! types and default expressions must pass a conservative scanner, literals go through
//! `quote_str`. The current side only supplies names, which are quoted.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use mysql_async::prelude::*;
use mysql_async::{Conn, Params, Pool, Row, Value};
use serde::{Deserialize, Serialize};

use super::sql::{quote_str, table_ref};
use super::{SCAN_LIMIT_MS, fresh_stats};
use crate::db::mysql::{
    MariaDefault, SYSTEM_SCHEMAS, exec_row, exec_rows, get_conn, is_mariadb, mariadb_default,
    query_row, quote_ident,
};
use crate::error::{AppError, Result};

/// Estimated rows from which the preview warns that the `ALTER` may take a while.
const BIG_TABLE_ROWS: u64 = 1_000_000;
/// Longest identifier MySQL accepts, in characters.
const IDENT_MAX: usize = 64;

// --- Model ---

/// What a column's `DEFAULT` clause says. `Absent` and `Null` are the same on a nullable column.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum ColumnDefault {
    /// No `DEFAULT` clause.
    #[serde(rename = "none")]
    Absent,
    /// `DEFAULT NULL`.
    Null,
    /// A string literal (an empty string is a value); the server converts it to the column type.
    Literal(String),
    /// A function or expression, written without quotes: `CURRENT_TIMESTAMP`, `UUID()`, `(1+1)`.
    Expr(String),
}

/// A generated column's expression.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Generated {
    pub expression: String,
    pub stored: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnDef {
    pub name: String,
    /// Desired side only: the name the column has now, when it is renamed. A desired column
    /// without it is matched to the current column of the same name, or is new.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed_from: Option<String>,
    /// As `COLUMN_TYPE` spells it: `varchar(255)`, `int unsigned`, `enum('a','b')`.
    pub column_type: String,
    pub nullable: bool,
    pub default: ColumnDefault,
    #[serde(default)]
    pub auto_increment: bool,
    /// `CURRENT_TIMESTAMP[(n)]` of `ON UPDATE`.
    #[serde(default)]
    pub on_update: Option<String>,
    #[serde(default)]
    pub invisible: bool,
    #[serde(default)]
    pub generated: Option<Generated>,
    #[serde(default)]
    pub comment: String,
    /// Character columns only. A new column without one takes the table's collation.
    #[serde(default)]
    pub collation: Option<String>,
    /// Spatial columns only: the SRID every value must have (MySQL 8.0 `SRID`, MariaDB
    /// `REF_SYSTEM_ID`). `None` takes any.
    #[serde(default)]
    pub srid: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IndexKind {
    Index,
    Unique,
    Fulltext,
    Spatial,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexColumn {
    /// Empty for a functional part, which has an `expression` instead.
    pub name: String,
    /// Characters (bytes for binary columns) of a prefix index.
    #[serde(default)]
    pub prefix: Option<u32>,
    #[serde(default)]
    pub desc: bool,
    #[serde(default)]
    pub expression: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexDef {
    pub name: String,
    pub kind: IndexKind,
    pub columns: Vec<IndexColumn>,
    #[serde(default)]
    pub comment: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableOptions {
    pub engine: Option<String>,
    /// The table's default collation; its character set is the part before the first `_`.
    pub collation: Option<String>,
    #[serde(default)]
    pub comment: String,
    /// The next value. Desired `None` leaves it alone; it is no part of the structure.
    #[serde(default)]
    pub auto_increment: Option<u64>,
    /// Desired side only: change `collation` with `CONVERT TO CHARACTER SET`, which rewrites every
    /// text column and its data, instead of changing the default for new columns only.
    #[serde(default)]
    pub convert: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableDef {
    /// In table order.
    pub columns: Vec<ColumnDef>,
    /// Column names in key order; empty for no primary key.
    pub primary_key: Vec<String>,
    /// Every index but the primary key.
    pub indexes: Vec<IndexDef>,
    pub options: TableOptions,
}

impl TableDef {
    /// Equal in everything an `ALTER` can change; the next AUTO_INCREMENT value moves with every
    /// insert, so it does not count.
    pub fn same_structure(&self, other: &Self) -> bool {
        self.columns == other.columns
            && self.primary_key == other.primary_key
            && self.indexes == other.indexes
            && self.options.engine == other.options.engine
            && self.options.collation == other.options.collation
            && self.options.comment == other.options.comment
    }
}

// --- Checks ---

fn invalid(why: impl std::fmt::Display) -> AppError {
    AppError::invalid(why)
}

/// Case-insensitive key: MySQL compares column and index names that way.
fn key(name: &str) -> String {
    name.to_lowercase()
}

fn check_ident(what: &str, name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(invalid(format!("A {what} needs a name")));
    }
    if name.chars().count() > IDENT_MAX || name.ends_with(' ') || name.contains('\0') {
        return Err(invalid(format!("{what} name {name:?} is not valid")));
    }
    Ok(())
}

/// An engine or collation name: letters, digits and `_` only.
fn check_word(what: &str, word: &str) -> Result<()> {
    if word.is_empty() || !word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(invalid(format!("{what} {word:?} is not valid")));
    }
    Ok(())
}

fn charset_of(collation: &str) -> &str {
    collation.split('_').next().unwrap_or(collation)
}

/// Lower-cases and trims text outside quotes, so spellings of one type or expression compare
/// equal. Quoted text (enum values, string literals) is kept as written. With `keep_spaces` words
/// stay one space apart (`int unsigned`); without it all spaces go.
fn squash(t: &str, keep_spaces: bool) -> String {
    let mut out = String::with_capacity(t.len());
    let mut quote: Option<char> = None;
    let mut gap = false;
    let mut chars = t.trim().chars();
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            out.push(ch);
            if ch == '\\' && q != '`' {
                out.extend(chars.next());
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        if ch.is_whitespace() {
            gap = true;
            continue;
        }
        if gap && keep_spaces && !out.ends_with(['(', ',']) && !matches!(ch, '(' | ')' | ',') {
            out.push(' ');
        }
        gap = false;
        if matches!(ch, '\'' | '"' | '`') {
            quote = Some(ch);
            out.push(ch);
        } else {
            out.extend(ch.to_lowercase());
        }
    }
    out
}

/// information_schema prints expressions as if they sat inside a single-quoted string: `\'` for
/// `'` and `\\` for `\`. This undoes that, giving back text the server reads as the expression.
fn unescape_catalog(e: &str) -> String {
    let mut out = String::with_capacity(e.len());
    let mut chars = e.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(n @ ('\'' | '"' | '\\')) => out.push(n),
            Some(n) => {
                out.push('\\');
                out.push(n);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Parses the arguments of a type, after its `(`; returns the index after the `)`.
fn type_args(t: &[char], mut i: usize, values: bool) -> std::result::Result<usize, &'static str> {
    let skip_space = |mut i: usize| {
        while t.get(i).is_some_and(|c| c.is_whitespace()) {
            i += 1;
        }
        i
    };
    if !values {
        let start = i;
        while t
            .get(i)
            .is_some_and(|c| c.is_ascii_digit() || *c == ',' || *c == ' ')
        {
            i += 1;
        }
        let digits = t[start..i].iter().any(char::is_ascii_digit);
        return if digits && t.get(i) == Some(&')') {
            Ok(i + 1)
        } else {
            Err("expected a size such as (10,2)")
        };
    }
    // enum and set: quoted values. A backslash would read differently under NO_BACKSLASH_ESCAPES,
    // so there are none.
    loop {
        i = skip_space(i);
        if t.get(i) != Some(&'\'') {
            return Err("expected a quoted value");
        }
        i += 1;
        loop {
            match t.get(i) {
                None => return Err("a quoted value is not closed"),
                Some('\\') => return Err("backslashes in values are not supported"),
                Some(c) if c.is_control() => return Err("control characters in values"),
                Some('\'') if t.get(i + 1) == Some(&'\'') => i += 2,
                Some('\'') => {
                    i += 1;
                    break;
                }
                Some(_) => i += 1,
            }
        }
        i = skip_space(i);
        match t.get(i) {
            Some(',') => i += 1,
            Some(')') => return Ok(i + 1),
            _ => return Err("expected , or )"),
        }
    }
}

/// Only letters, digits, parentheses, commas, spaces, quoted enum/set values, `unsigned`,
/// `zerofill` and a character set or collation pass: nothing that could end the type early.
fn check_type(raw: &str) -> Result<()> {
    let bad = |why: &str| invalid(format!("Column type {raw:?} is not accepted: {why}"));
    let t: Vec<char> = raw.trim().chars().collect();
    if t.is_empty() {
        return Err(bad("it is empty"));
    }
    let mut words: Vec<String> = Vec::new();
    let mut i = 0;
    while i < t.len() {
        if t[i].is_whitespace() {
            i += 1;
            continue;
        }
        if !t[i].is_ascii_alphabetic() {
            return Err(bad("unexpected character"));
        }
        let start = i;
        while i < t.len() && (t[i].is_ascii_alphanumeric() || t[i] == '_') {
            i += 1;
        }
        let word = t[start..i].iter().collect::<String>().to_ascii_lowercase();
        if t.get(i) == Some(&'(') {
            if !words.is_empty() {
                return Err(bad("arguments belong after the type name"));
            }
            let values = word == "enum" || word == "set";
            i = type_args(&t, i + 1, values).map_err(bad)?;
        }
        words.push(word);
    }
    let mut name_next = false;
    for (n, word) in words.iter().enumerate().skip(1) {
        if name_next {
            name_next = false;
            continue;
        }
        match word.as_str() {
            "unsigned" | "signed" | "zerofill" | "precision" | "varying" | "binary" | "ascii"
            | "unicode" | "character" => {}
            "set" if words[n - 1] == "character" => name_next = true,
            "charset" | "collate" => name_next = true,
            other => return Err(bad(&format!("unexpected word {other}"))),
        }
    }
    if name_next {
        return Err(bad("a name is missing"));
    }
    Ok(())
}

/// Checks that `e` can sit inside parentheses without getting out of them: quotes close,
/// parentheses balance and never close early, and there is no `;`, comment starter or backslash
/// outside a string. Inside a string a backslash escapes the next character, as MySQL reads it
/// unless `NO_BACKSLASH_ESCAPES` is set; the review shows the statement before it runs.
/// Returns whether one pair of parentheses wraps all of it.
fn check_expression(e: &str) -> Result<bool> {
    let bad = |why: &str| invalid(format!("Expression {e:?} is not accepted: {why}"));
    let c: Vec<char> = e.trim().chars().collect();
    if c.is_empty() {
        return Err(bad("it is empty"));
    }
    let mut wrapped = c[0] == '(';
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch.is_control() {
            return Err(bad("control characters are not supported"));
        }
        if let Some(q) = quote {
            if ch == '\\' && q != '`' {
                // The escaped character cannot close the string.
                i += 1;
            } else if ch == q {
                // A doubled quote closes and reopens, which comes out right.
                quote = None;
            }
            i += 1;
            continue;
        }
        match ch {
            '\'' | '"' | '`' => quote = Some(ch),
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1).ok_or_else(|| bad("unbalanced )"))?;
                if depth == 0 && i + 1 < c.len() {
                    wrapped = false;
                }
            }
            ';' | '#' => return Err(bad("; and # are not allowed")),
            '\\' => return Err(bad("a backslash outside a string")),
            '-' if c.get(i + 1) == Some(&'-') => return Err(bad("comments are not allowed")),
            '/' if c.get(i + 1) == Some(&'*') => return Err(bad("comments are not allowed")),
            _ => {}
        }
        i += 1;
    }
    if quote.is_some() || depth != 0 {
        return Err(bad("quotes or parentheses are not closed"));
    }
    Ok(wrapped)
}

/// `CURRENT_TIMESTAMP`, `NOW()`, `LOCALTIME(3)` and friends: written bare, as a default and in
/// `ON UPDATE`.
fn is_time_fn(e: &str) -> bool {
    let e = e.trim().to_ascii_lowercase();
    let (name, args) = match e.split_once('(') {
        Some((name, rest)) => (name.trim_end(), rest.strip_suffix(')').map(str::trim)),
        None => (e.as_str(), Some("")),
    };
    matches!(
        name,
        "current_timestamp" | "now" | "localtime" | "localtimestamp"
    ) && args.is_some_and(|a| {
        a.is_empty() || (a.len() == 1 && a.bytes().all(|b| (b'0'..=b'6').contains(&b)))
    })
}

/// A default expression as SQL: a time function bare, anything else in parentheses (MySQL 8.0.13+).
fn expr_default(e: &str) -> Result<String> {
    let e = e.trim();
    if is_time_fn(e) {
        return Ok(e.to_ascii_uppercase());
    }
    Ok(if check_expression(e)? {
        e.to_string()
    } else {
        format!("({e})")
    })
}

fn base_of(column_type: &str) -> String {
    squash(column_type, true)
        .split(['(', ' '])
        .next()
        .unwrap_or_default()
        .to_string()
}

fn is_text_type(column_type: &str) -> bool {
    matches!(
        base_of(column_type).as_str(),
        "char" | "varchar" | "tinytext" | "text" | "mediumtext" | "longtext" | "enum" | "set"
    )
}

fn is_spatial_type(column_type: &str) -> bool {
    matches!(
        base_of(column_type).as_str(),
        "geometry"
            | "point"
            | "linestring"
            | "polygon"
            | "multipoint"
            | "multilinestring"
            | "multipolygon"
            | "geometrycollection"
            | "geomcollection"
    )
}

/// A BIT default as the server reports it: `b'101'`.
fn is_bit_literal(v: &str) -> bool {
    v.strip_prefix("b'")
        .and_then(|r| r.strip_suffix('\''))
        .is_some_and(|bits| bits.bytes().all(|b| b == b'0' || b == b'1'))
}

// --- Rendering one column or index ---

fn default_sql(c: &ColumnDef) -> Result<Option<String>> {
    Ok(match &c.default {
        ColumnDefault::Absent => None,
        ColumnDefault::Null if !c.nullable => {
            return Err(invalid(format!(
                "Column {} is NOT NULL, so its default cannot be NULL",
                c.name
            )));
        }
        ColumnDefault::Null => Some("DEFAULT NULL".into()),
        ColumnDefault::Literal(v) if base_of(&c.column_type) == "bit" && is_bit_literal(v) => {
            Some(format!("DEFAULT {v}"))
        }
        ColumnDefault::Literal(v) => Some(format!("DEFAULT {}", quote_str(v))),
        ColumnDefault::Expr(e) => Some(format!("DEFAULT {}", expr_default(e)?)),
    })
}

/// `` `name` type … ``, the part after `ADD COLUMN`, `MODIFY COLUMN` or `CHANGE COLUMN `old``.
fn column_sql(c: &ColumnDef, table_collation: Option<&str>) -> Result<String> {
    check_ident("column", &c.name)?;
    check_type(&c.column_type)?;
    let mut s = format!("{} {}", quote_ident(&c.name), c.column_type.trim());
    let typed = squash(&c.column_type, true);
    let spelled = typed.contains(" collate ")
        || typed.contains(" character set ")
        || typed.contains(" charset ");
    // A collation equal to the table default is left out: spelling it makes MySQL record it as
    // explicit, and `SHOW CREATE TABLE` (and so schema compare) then differs from a fresh table.
    if is_text_type(&c.column_type)
        && !spelled
        && let Some(collation) = c.collation.as_deref()
        && table_collation.is_none_or(|t| !t.eq_ignore_ascii_case(collation))
    {
        check_word("Collation", collation)?;
        let _ = write!(s, " COLLATE {collation}");
    }
    if let Some(srid) = c.srid {
        if !is_spatial_type(&c.column_type) {
            return Err(invalid(format!(
                "Column {} is not spatial; only spatial columns take an SRID",
                c.name
            )));
        }
        // MySQL 8.0 and MariaDB spell it differently; each runs only the comment meant for it
        // (MySQL 5.7 runs neither and keeps no column SRID).
        let _ = write!(
            s,
            " /*!80003 SRID {srid} */ /*M!100102 REF_SYSTEM_ID={srid} */"
        );
    }
    if let Some(g) = &c.generated {
        check_expression(&g.expression)?;
        let _ = write!(
            s,
            " GENERATED ALWAYS AS ({}) {}",
            g.expression.trim(),
            if g.stored { "STORED" } else { "VIRTUAL" }
        );
    }
    s.push_str(if c.nullable { " NULL" } else { " NOT NULL" });
    if c.generated.is_none() {
        if let Some(d) = default_sql(c)? {
            s.push(' ');
            s.push_str(&d);
        }
        if let Some(e) = &c.on_update {
            if !is_time_fn(e) {
                return Err(invalid(format!("ON UPDATE {e:?} is not accepted")));
            }
            let _ = write!(s, " ON UPDATE {}", e.trim().to_ascii_uppercase());
        }
    }
    if c.invisible {
        s.push_str(" INVISIBLE");
    }
    if c.auto_increment && c.generated.is_none() {
        s.push_str(" AUTO_INCREMENT");
    }
    if !c.comment.is_empty() {
        let _ = write!(s, " COMMENT {}", quote_str(&c.comment));
    }
    Ok(s)
}

fn index_part(c: &IndexColumn) -> Result<String> {
    let mut s = match &c.expression {
        Some(e) => {
            check_expression(e)?;
            format!("({})", e.trim())
        }
        None => quote_ident(&c.name),
    };
    if let Some(n) = c.prefix {
        let _ = write!(s, "({n})");
    }
    if c.desc {
        s.push_str(" DESC");
    }
    Ok(s)
}

/// `UNIQUE INDEX `n` (parts)` with `word` as `INDEX` or `KEY`, the part after `ADD` in an ALTER and
/// a line of its own in a `CREATE TABLE`. A unique key is written as the named constraint it is
/// (`CONSTRAINT `n` UNIQUE KEY (parts)`); the server names the index after the constraint.
fn index_sql(i: &IndexDef, word: &str) -> Result<String> {
    let parts = i
        .columns
        .iter()
        .map(index_part)
        .collect::<Result<Vec<_>>>()?;
    let name = quote_ident(&i.name);
    let parts = parts.join(", ");
    let mut s = match i.kind {
        IndexKind::Index => format!("{word} {name} ({parts})"),
        IndexKind::Unique => format!("CONSTRAINT {name} UNIQUE {word} ({parts})"),
        IndexKind::Fulltext => format!("FULLTEXT {word} {name} ({parts})"),
        IndexKind::Spatial => format!("SPATIAL {word} {name} ({parts})"),
    };
    if !i.comment.is_empty() {
        let _ = write!(s, " COMMENT {}", quote_str(&i.comment));
    }
    Ok(s)
}

fn add_index_sql(i: &IndexDef) -> Result<String> {
    Ok(format!("ADD {}", index_sql(i, "INDEX")?))
}

fn quoted_list(names: &[String]) -> String {
    names
        .iter()
        .map(|n| quote_ident(n))
        .collect::<Vec<_>>()
        .join(", ")
}

// --- Validating the desired table ---

fn check(t: &TableDef) -> Result<()> {
    if t.columns.is_empty() {
        return Err(invalid("A table needs at least one column"));
    }
    let mut names = HashSet::new();
    for c in &t.columns {
        check_ident("column", &c.name)?;
        if !names.insert(key(&c.name)) {
            return Err(invalid(format!("Column {} appears twice", c.name)));
        }
    }
    let mut in_key = HashSet::new();
    for name in &t.primary_key {
        let Some(c) = t.columns.iter().find(|c| key(&c.name) == key(name)) else {
            return Err(invalid(format!("Primary key column {name} does not exist")));
        };
        if c.nullable {
            return Err(invalid(format!("Primary key column {name} cannot be NULL")));
        }
        if !in_key.insert(key(name)) {
            return Err(invalid(format!("Primary key column {name} appears twice")));
        }
    }
    let mut index_names = HashSet::new();
    for i in &t.indexes {
        check_ident("index", &i.name)?;
        if key(&i.name) == "primary" || !index_names.insert(key(&i.name)) {
            return Err(invalid(format!(
                "Index name {} is used twice or reserved",
                i.name
            )));
        }
        if i.columns.is_empty() {
            return Err(invalid(format!("Index {} has no columns", i.name)));
        }
        for part in &i.columns {
            if part.expression.is_none() && !names.contains(&key(&part.name)) {
                return Err(invalid(format!(
                    "Index {} uses column {}, which the table does not have",
                    i.name, part.name
                )));
            }
            if part.prefix == Some(0) {
                return Err(invalid(format!(
                    "Index {} has a prefix length of 0",
                    i.name
                )));
            }
            if matches!(i.kind, IndexKind::Fulltext | IndexKind::Spatial)
                && (part.prefix.is_some() || part.desc)
            {
                return Err(invalid(format!(
                    "Index {} cannot have prefix lengths or DESC columns",
                    i.name
                )));
            }
        }
    }
    if let Some(e) = &t.options.engine {
        check_word("Engine", e)?;
    }
    if let Some(c) = &t.options.collation {
        check_word("Collation", c)?;
    }
    Ok(())
}

// --- Comparing ---

/// A column's default with the spellings that mean the same folded together.
fn norm_default(c: &ColumnDef) -> ColumnDefault {
    if c.generated.is_some() || c.auto_increment {
        return ColumnDefault::Absent;
    }
    match &c.default {
        ColumnDefault::Absent if c.nullable => ColumnDefault::Null,
        ColumnDefault::Expr(e) => {
            let mut e = squash(e, false);
            while e.starts_with('(') && check_expression(&e).is_ok_and(|wrapped| wrapped) {
                e = e[1..e.len() - 1].to_string();
            }
            if is_time_fn(&e) {
                // `now()`, `current_timestamp()` and `current_timestamp` are one thing.
                let fsp = e
                    .split_once('(')
                    .map_or("", |(_, r)| r.trim_end_matches(')'));
                e = if fsp.is_empty() {
                    "current_timestamp".into()
                } else {
                    format!("current_timestamp({fsp})")
                };
            }
            ColumnDefault::Expr(e)
        }
        other => other.clone(),
    }
}

/// Same column apart from its name and place.
fn same_def(a: &ColumnDef, b: &ColumnDef) -> bool {
    let collation_same = !(is_text_type(&a.column_type) && is_text_type(&b.column_type))
        || match (&a.collation, &b.collation) {
            (Some(x), Some(y)) => x.eq_ignore_ascii_case(y),
            _ => true,
        };
    let on_update = |c: &ColumnDef| c.on_update.as_deref().map(|e| squash(e, false));
    let generated = |c: &ColumnDef| {
        c.generated
            .as_ref()
            .map(|g| (squash(&g.expression, false), g.stored))
    };
    type_key(&a.column_type) == type_key(&b.column_type)
        && a.nullable == b.nullable
        && norm_default(a) == norm_default(b)
        && a.auto_increment == b.auto_increment
        && on_update(a) == on_update(b)
        && a.invisible == b.invisible
        && generated(a) == generated(b)
        && a.comment == b.comment
        && collation_same
        && a.srid == b.srid
}

/// A column type as compared: `squash`ed, and an integer type without its display width, which
/// MySQL 8.0.19+ leaves out and 5.7 always prints (`int` vs `int(11)`) and which changes no value.
/// With ZEROFILL the width pads the values, so it stays; so does `tinyint(1)`, which 8.0 keeps
/// too because drivers read it as a boolean.
pub(super) fn type_key(column_type: &str) -> String {
    let s = squash(column_type, true);
    let base = base_of(&s);
    let integer = matches!(
        base.as_str(),
        "tinyint" | "smallint" | "mediumint" | "int" | "integer" | "bigint"
    );
    match s[base.len()..]
        .strip_prefix('(')
        .and_then(|r| r.split_once(')'))
    {
        Some((width, rest))
            if integer && !s.contains("zerofill") && !(base == "tinyint" && width == "1") =>
        {
            format!("{base}{rest}")
        }
        _ => s,
    }
}

fn same_index(a: &IndexDef, b: &IndexDef, renamed: &HashMap<String, String>) -> bool {
    a.kind == b.kind
        && a.comment == b.comment
        && a.columns.len() == b.columns.len()
        && a.columns.iter().zip(&b.columns).all(|(x, y)| {
            let mapped = renamed
                .get(&key(&x.name))
                .cloned()
                .unwrap_or_else(|| key(&x.name));
            mapped == key(&y.name)
                && x.prefix == y.prefix
                && x.desc == y.desc
                && x.expression.as_deref().map(|e| squash(e, false))
                    == y.expression.as_deref().map(|e| squash(e, false))
        })
}

// --- Type change warnings ---

fn parse_type(t: &str) -> (String, Option<String>, bool) {
    let n = squash(t, true);
    let unsigned = n.split(' ').any(|w| w == "unsigned");
    let args = n.find('(').and_then(|o| {
        n.rfind(')')
            .filter(|e| *e > o)
            .map(|e| n[o + 1..e].to_string())
    });
    (base_of(t), args, unsigned)
}

fn int_rank(base: &str) -> Option<u8> {
    match base {
        "tinyint" => Some(1),
        "smallint" => Some(2),
        "mediumint" => Some(3),
        "int" | "integer" => Some(4),
        "bigint" => Some(5),
        _ => None,
    }
}

fn family(base: &str) -> &str {
    match base {
        "tinyint" | "smallint" | "mediumint" | "int" | "integer" | "bigint" | "bool"
        | "boolean" | "decimal" | "numeric" | "dec" | "fixed" | "float" | "double" | "real" => {
            "number"
        }
        "char" | "varchar" | "tinytext" | "text" | "mediumtext" | "longtext" | "enum" | "set" => {
            "text"
        }
        "binary" | "varbinary" | "tinyblob" | "blob" | "mediumblob" | "longblob" => "binary",
        "date" | "datetime" | "timestamp" | "time" | "year" => "time",
        other => other,
    }
}

/// How many characters (bytes) a string type holds, when it says.
fn capacity(base: &str, args: Option<&str>) -> Option<u64> {
    match base {
        "char" | "varchar" | "binary" | "varbinary" => match args {
            Some(a) => a.trim().parse().ok(),
            None => Some(1),
        },
        "tinytext" | "tinyblob" => Some(255),
        "text" | "blob" => Some(65_535),
        "mediumtext" | "mediumblob" => Some(16_777_215),
        "longtext" | "longblob" => Some(4_294_967_295),
        _ => None,
    }
}

fn precision(args: Option<&str>) -> (u32, u32) {
    let mut parts = args.unwrap_or("").split(',').map(|p| p.trim().parse().ok());
    (
        parts.next().flatten().unwrap_or(10),
        parts.next().flatten().unwrap_or(0),
    )
}

fn enum_values(args: Option<&str>) -> Vec<&str> {
    args.map(|a| a.trim_matches('\'').split("','").collect())
        .unwrap_or_default()
}

/// A note when the new type can lose or refuse the values the column holds now.
fn type_warning(old: &str, new: &str) -> Option<String> {
    let (ob, oa, ou) = parse_type(old);
    let (nb, na, nu) = parse_type(new);
    let lossy = |why: &str| Some(format!("Column type changes from {old} to {new}: {why}."));
    if family(&ob) != family(&nb) {
        return lossy("existing values are converted and may be lost or rejected");
    }
    match family(&ob) {
        "number" => {
            if let (Some(or), Some(nr)) = (int_rank(&ob), int_rank(&nb)) {
                if nr < or || (nu && !ou) || (ou && !nu && nr <= or) {
                    return lossy("values outside the new range are rejected or clipped");
                }
            } else if int_rank(&ob).is_none() && int_rank(&nb).is_some() {
                return lossy("fractions are rounded");
            } else if ["decimal", "numeric", "dec", "fixed"].contains(&ob.as_str())
                && ["decimal", "numeric", "dec", "fixed"].contains(&nb.as_str())
            {
                let ((op, os), (np, ns)) = (precision(oa.as_deref()), precision(na.as_deref()));
                if np < op || ns < os {
                    return lossy("digits are rounded or rejected");
                }
            }
            None
        }
        "text" | "binary" => {
            if ob == "enum" || ob == "set" {
                let kept = enum_values(na.as_deref());
                if enum_values(oa.as_deref()).iter().any(|v| !kept.contains(v)) {
                    return lossy(
                        "values that are no longer in the list become empty or are rejected",
                    );
                }
                return None;
            }
            match (capacity(&ob, oa.as_deref()), capacity(&nb, na.as_deref())) {
                (Some(o), Some(n)) if n < o => lossy("longer values are cut off or rejected"),
                (Some(_), None) => lossy("values may not fit"),
                _ => None,
            }
        }
        _ => None,
    }
}

// --- The plan ---

/// One clause of the `ALTER` and what a review should know about it.
#[derive(Debug, Clone, PartialEq)]
pub struct Clause {
    pub sql: String,
    /// Why the clause needs care: data goes away, values may be lost, or the table is rebuilt.
    pub warning: Option<String>,
    /// Drops a column, index or key for good, or narrows a type: the sync leaves it unchecked.
    pub destructive: bool,
}

impl Clause {
    fn plain(sql: impl Into<String>) -> Self {
        Self {
            sql: sql.into(),
            warning: None,
            destructive: false,
        }
    }

    fn noted(sql: impl Into<String>, warning: String) -> Self {
        Self {
            sql: sql.into(),
            warning: Some(warning),
            destructive: false,
        }
    }

    fn risky(sql: impl Into<String>, warning: String) -> Self {
        Self {
            sql: sql.into(),
            warning: Some(warning),
            destructive: true,
        }
    }
}

impl PartialEq<&str> for Clause {
    fn eq(&self, other: &&str) -> bool {
        self.sql == *other
    }
}

/// What turns `current` into `desired`: an optional `CONVERT TO` (its own statement), then ALTER
/// clauses for one more.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// `CONVERT TO CHARACTER SET … COLLATE …`. MySQL gets it as a statement of its own: which
    /// collation a column changed in the same statement ends up with is not clear.
    pub convert: Option<String>,
    pub clauses: Vec<Clause>,
    /// Notes for the review, from the two tables alone.
    pub warnings: Vec<String>,
    /// Drops columns, indexes or the primary key, or rewrites the data.
    pub destructive: bool,
    /// Columns (by current name) that are nullable now and NOT NULL after: the review counts their
    /// NULLs.
    pub not_null: Vec<String>,
    /// Columns (by current name) whose definition changes. A foreign key that uses one has to be
    /// dropped before the `ALTER` and added back after it.
    pub rewritten: Vec<String>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.convert.is_none() && self.clauses.is_empty()
    }

    /// The statements to run, in order, each ending in `;`.
    pub fn statements(&self, db: &str, table: &str) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(convert) = &self.convert {
            out.push(format!(
                "ALTER TABLE {}\n  {convert};",
                table_ref(Some(db), table)
            ));
        }
        let clauses: Vec<&str> = self.clauses.iter().map(|c| c.sql.as_str()).collect();
        out.extend(alter_statement(db, table, &clauses));
        out
    }
}

/// One `ALTER TABLE` holding `clauses`; `None` when there are none.
pub fn alter_statement(db: &str, table: &str, clauses: &[&str]) -> Option<String> {
    (!clauses.is_empty()).then(|| {
        format!(
            "ALTER TABLE {}\n  {};",
            table_ref(Some(db), table),
            clauses.join(",\n  ")
        )
    })
}

/// The `CREATE TABLE` for a new table with this structure, ending in `;`. `renamed_from` and
/// `options.convert` mean nothing for a table that does not exist yet.
pub fn create_statement(db: &str, table: &str, def: &TableDef) -> Result<String> {
    check_ident("table", table)?;
    check(def)?;
    if def.columns.iter().any(|c| c.renamed_from.is_some()) {
        return Err(invalid("A new table has no column to rename"));
    }
    let o = &def.options;
    let mut lines = Vec::new();
    for c in &def.columns {
        lines.push(column_sql(c, o.collation.as_deref())?);
    }
    if !def.primary_key.is_empty() {
        lines.push(format!("PRIMARY KEY ({})", quoted_list(&def.primary_key)));
    }
    for i in &def.indexes {
        lines.push(index_sql(i, "KEY")?);
    }
    let mut s = format!(
        "CREATE TABLE {} (\n  {}\n)",
        table_ref(Some(db), table),
        lines.join(",\n  ")
    );
    if let Some(engine) = &o.engine {
        let _ = write!(s, " ENGINE={engine}");
    }
    if let Some(collation) = &o.collation {
        let _ = write!(
            s,
            " DEFAULT CHARSET={} COLLATE={collation}",
            charset_of(collation)
        );
    }
    if !o.comment.is_empty() {
        let _ = write!(s, " COMMENT={}", quote_str(&o.comment));
    }
    if let Some(next) = o.auto_increment {
        let _ = write!(s, " AUTO_INCREMENT={next}");
    }
    s.push(';');
    Ok(s)
}

/// Longest increasing subsequence of `seq`, as indexes into it.
// ponytail: O(n²); a table has at most 4096 columns, so this is milliseconds. Patience sorting
// if that ever shows up in a profile.
fn longest_increasing(seq: &[usize]) -> Vec<usize> {
    let mut len = vec![1usize; seq.len()];
    let mut prev = vec![usize::MAX; seq.len()];
    for i in 0..seq.len() {
        for j in 0..i {
            if seq[j] < seq[i] && len[j] + 1 > len[i] {
                len[i] = len[j] + 1;
                prev[i] = j;
            }
        }
    }
    let Some(mut at) = (0..seq.len()).max_by_key(|&i| len[i]) else {
        return Vec::new();
    };
    let mut out = vec![at];
    while prev[at] != usize::MAX {
        at = prev[at];
        out.push(at);
    }
    out.reverse();
    out
}

/// After a `CONVERT TO` every character column holds the new collation, so the rest of the diff
/// starts from there and ignores column collations the user never touched.
fn apply_convert(plan: &mut Plan, cur: &mut TableDef, des: &mut TableDef) {
    if !des.options.convert {
        return;
    }
    let (Some(from), Some(to)) = (&cur.options.collation, &des.options.collation) else {
        return;
    };
    if from.eq_ignore_ascii_case(to) {
        return;
    }
    let to = to.clone();
    plan.convert = Some(format!(
        "CONVERT TO CHARACTER SET {} COLLATE {to}",
        charset_of(&to)
    ));
    plan.destructive = true;
    plan.warnings.push(format!(
        "CONVERT TO rewrites the whole table and every text column in {to}. Characters that \
         character set cannot hold are replaced or rejected, and it is slow on big tables."
    ));
    cur.options.collation = Some(to.clone());
    for c in cur.columns.iter_mut().chain(des.columns.iter_mut()) {
        if c.collation.is_some() {
            c.collation = Some(to.clone());
        }
    }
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

/// The `ALTER` that turns `current` into `desired`; empty when they are the same.
pub fn diff(current: &TableDef, desired: &TableDef) -> Result<Plan> {
    check(desired)?;
    let mut plan = Plan::default();
    let (mut cur, mut des) = (current.clone(), desired.clone());
    apply_convert(&mut plan, &mut cur, &mut des);
    let table_collation = des.options.collation.as_deref();

    // Columns.
    let (origin, dropped) = match_columns(&cur, &des)?;
    let mut drop_indexes: Vec<Clause> = Vec::new();
    let mut drop_columns: Vec<Clause> = Vec::new();
    let mut changes: Vec<Clause> = Vec::new();
    let mut add_keys: Vec<Clause> = Vec::new();
    let mut options: Vec<Clause> = Vec::new();

    for &ci in &dropped {
        let name = &cur.columns[ci].name;
        let warning = format!("Dropping column {name} deletes its data.");
        plan.warnings.push(warning.clone());
        drop_columns.push(Clause::risky(
            format!("DROP COLUMN {}", quote_ident(name)),
            warning,
        ));
        plan.destructive = true;
    }

    // Survivors keep the order they have; the longest run of them that is already in the
    // desired order stays put and the others move.
    let mut rank = vec![usize::MAX; cur.columns.len()];
    let survivors = (0..cur.columns.len()).filter(|ci| !dropped.contains(ci));
    for (r, ci) in survivors.enumerate() {
        rank[ci] = r;
    }
    let existing: Vec<usize> = (0..des.columns.len())
        .filter(|&di| origin[di].is_some())
        .collect();
    let ranks: Vec<usize> = existing
        .iter()
        .filter_map(|&di| origin[di].map(|ci| rank[ci]))
        .collect();
    let stay: HashSet<usize> = longest_increasing(&ranks)
        .into_iter()
        .map(|k| existing[k])
        .collect();
    let last_existing = existing.last().copied();

    for (di, d) in des.columns.iter().enumerate() {
        let place = if di == 0 {
            " FIRST".to_string()
        } else {
            format!(" AFTER {}", quote_ident(&des.columns[di - 1].name))
        };
        let Some(ci) = origin[di] else {
            // New. At the end of the table no position is needed.
            let at = if last_existing.is_some_and(|l| l > di) {
                place.as_str()
            } else {
                ""
            };
            changes.push(Clause::plain(format!(
                "ADD COLUMN {}{at}",
                column_sql(d, table_collation)?
            )));
            continue;
        };
        let c = &cur.columns[ci];
        let moved = !stay.contains(&di);
        let renamed = c.name != d.name;
        let changed = !same_def(c, d);
        let mut lossy = None;
        if changed {
            if let Some(w) = type_warning(&c.column_type, &d.column_type) {
                let w = format!("Column {}: {w}", d.name);
                plan.warnings.push(w.clone());
                lossy = Some(w);
            }
            if c.nullable && !d.nullable {
                plan.not_null.push(c.name.clone());
            }
            plan.rewritten.push(c.name.clone());
        }
        let at = if moved { place.as_str() } else { "" };
        let rewrite = |sql: String| match lossy.clone() {
            Some(w) => Clause::risky(sql, w),
            None => Clause::plain(sql),
        };
        match (renamed, changed || moved) {
            (false, false) => {}
            // CHANGE even for a pure rename: MySQL 5.7 has no RENAME COLUMN, and a CHANGE that keeps
            // the definition renames in place all the same.
            (true, _) => changes.push(rewrite(format!(
                "CHANGE COLUMN {} {}{at}",
                quote_ident(&c.name),
                column_sql(d, table_collation)?
            ))),
            (false, true) => changes.push(rewrite(format!(
                "MODIFY COLUMN {}{at}",
                column_sql(d, table_collation)?
            ))),
        }
    }

    // Keys. Names of current columns are mapped to their desired names before comparing, so a
    // renamed column does not count as a changed index.
    let renamed: HashMap<String, String> = origin
        .iter()
        .enumerate()
        .filter_map(|(di, o)| o.map(|ci| (key(&cur.columns[ci].name), key(&des.columns[di].name))))
        .collect();
    let mapped_pk: Vec<String> = cur
        .primary_key
        .iter()
        .map(|n| renamed.get(&key(n)).cloned().unwrap_or_else(|| key(n)))
        .collect();
    let wanted_pk: Vec<String> = des.primary_key.iter().map(|n| key(n)).collect();
    if mapped_pk != wanted_pk {
        if !cur.primary_key.is_empty() {
            let warning = format!(
                "Dropping the primary key ({}); the table is rebuilt.",
                cur.primary_key.join(", ")
            );
            plan.warnings.push(warning.clone());
            // Replacing the key loses nothing; only a key that goes away for good counts.
            let sql = "DROP PRIMARY KEY";
            drop_indexes.push(if des.primary_key.is_empty() {
                Clause::risky(sql, warning)
            } else {
                Clause::noted(sql, warning)
            });
            plan.destructive = true;
        }
        if !des.primary_key.is_empty() {
            add_keys.push(Clause::plain(format!(
                "ADD PRIMARY KEY ({})",
                quoted_list(&des.primary_key)
            )));
        }
    }
    for ci in &cur.indexes {
        let wanted = des.indexes.iter().find(|d| key(&d.name) == key(&ci.name));
        if wanted.is_some_and(|d| same_index(ci, d, &renamed)) {
            continue;
        }
        let warning = format!("Dropping index {}.", ci.name);
        plan.warnings.push(warning.clone());
        let sql = format!("DROP INDEX {}", quote_ident(&ci.name));
        // A changed index is dropped and added again under its name.
        drop_indexes.push(if wanted.is_some() {
            Clause::noted(sql, warning)
        } else {
            Clause::risky(sql, warning)
        });
        plan.destructive = true;
    }
    for di in &des.indexes {
        let kept = cur
            .indexes
            .iter()
            .find(|c| key(&c.name) == key(&di.name))
            .is_some_and(|c| same_index(c, di, &renamed));
        if !kept {
            add_keys.push(Clause::plain(add_index_sql(di)?));
        }
    }

    // Table options.
    if let Some(engine) = &des.options.engine
        && cur
            .options
            .engine
            .as_ref()
            .is_none_or(|e| !e.eq_ignore_ascii_case(engine))
    {
        let warning = format!("Changing the engine to {engine} rebuilds the table.");
        plan.warnings.push(warning.clone());
        options.push(Clause::noted(format!("ENGINE = {engine}"), warning));
    }
    if let Some(collation) = &des.options.collation
        && cur
            .options
            .collation
            .as_ref()
            .is_none_or(|c| !c.eq_ignore_ascii_case(collation))
    {
        let warning = format!(
            "The table's default collation becomes {collation}. Existing columns keep theirs."
        );
        plan.warnings.push(warning.clone());
        options.push(Clause::noted(
            format!(
                "DEFAULT CHARACTER SET {} COLLATE {collation}",
                charset_of(collation)
            ),
            warning,
        ));
    }
    if des.options.comment != cur.options.comment {
        options.push(Clause::plain(format!(
            "COMMENT = {}",
            quote_str(&des.options.comment)
        )));
    }
    if let Some(next) = des.options.auto_increment
        && cur.options.auto_increment != Some(next)
    {
        options.push(Clause::plain(format!("AUTO_INCREMENT = {next}")));
    }

    plan.clauses = [drop_indexes, drop_columns, changes, add_keys, options].concat();
    Ok(plan)
}

/// The text of the review: warnings as SQL comments, then the statements.
pub fn script(warnings: &[String], statements: &[String]) -> String {
    let mut out = String::new();
    for w in warnings {
        out.push_str("-- WARNING: ");
        out.push_str(&w.replace(['\n', '\r'], " "));
        out.push('\n');
    }
    if !warnings.is_empty() {
        out.push('\n');
    }
    out.push_str(&statements.join("\n\n"));
    out
}

// --- Reading a table ---

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlterPreview {
    /// Warnings and statements, to show before applying. Empty when there is nothing to change.
    pub sql: String,
    /// Something is dropped or rewritten: ask for the table's name first.
    pub destructive: bool,
}

pub(super) fn refuse_system(db: &str) -> Result<()> {
    if SYSTEM_SCHEMAS
        .iter()
        .any(|s| s.eq_ignore_ascii_case(db.trim()))
    {
        return Err(invalid(format!(
            "{db} is a system schema; its tables cannot be edited here"
        )));
    }
    Ok(())
}

type ColumnRow = (
    String,
    String,
    String,
    Option<String>,
    String,
    String,
    Option<String>,
    Option<String>,
);

/// `mariadb`: the server reports `COLUMN_DEFAULT` as SQL text (see `mariadb_default`).
fn column_from_row(row: ColumnRow, mariadb: bool) -> ColumnDef {
    let (name, column_type, nullable, default, extra, comment, collation, expression) = row;
    let nullable = nullable == "YES";
    let flags = extra.to_ascii_lowercase();
    let default_generated = flags.contains("default_generated");
    let on_update = flags
        .find("on update ")
        .and_then(|at| extra[at + "on update ".len()..].split_whitespace().next())
        .map(str::to_string);
    let generated = expression
        .filter(|e| !e.is_empty() && flags.contains("generated") && !default_generated)
        .map(|expression| Generated {
            expression: unescape_catalog(&expression),
            stored: flags.contains("stored generated"),
        });
    let time_column = ["datetime", "timestamp"].contains(&base_of(&column_type).as_str());
    let default = match default {
        None if nullable => ColumnDefault::Null,
        None => ColumnDefault::Absent,
        Some(raw) if mariadb => match mariadb_default(&raw) {
            MariaDefault::Null => ColumnDefault::Null,
            MariaDefault::Literal(value) => ColumnDefault::Literal(value),
            MariaDefault::Expr(expression) => ColumnDefault::Expr(expression),
        },
        Some(e) if default_generated => ColumnDefault::Expr(unescape_catalog(&e)),
        Some(e) if time_column && is_time_fn(&e) => ColumnDefault::Expr(e),
        Some(v) => ColumnDefault::Literal(v),
    };
    ColumnDef {
        name,
        renamed_from: None,
        column_type,
        nullable,
        default,
        auto_increment: flags.contains("auto_increment"),
        on_update,
        invisible: flags.contains("invisible"),
        generated,
        comment,
        collation,
        srid: None,
    }
}

/// (name, engine, collation, comment, next AUTO_INCREMENT) of a table.
type TableRow = (String, Option<String>, Option<String>, String, Option<u64>);

/// A row of STATISTICS, its table first.
type IndexRow = (
    String,
    String,
    i64,
    Option<String>,
    Option<u32>,
    Option<String>,
    String,
    String,
    Option<String>,
);

/// The `WHERE` of a query on an information_schema table that names its table in
/// `TABLE_SCHEMA` and `TABLE_NAME` (prefixed with `prefix`): one schema, and either all its tables
/// or just `names`, which must not be empty.
pub(super) fn scope(prefix: &str, db: &str, names: Option<&[String]>) -> (String, Params) {
    let mut params = vec![Value::from(db)];
    let mut sql = format!("{prefix}TABLE_SCHEMA = ?");
    if let Some(names) = names {
        let marks = vec!["?"; names.len()].join(", ");
        let _ = write!(sql, " AND {prefix}TABLE_NAME IN ({marks})");
        params.extend(names.iter().map(|n| Value::from(n.as_str())));
    }
    (sql, Params::Positional(params))
}

/// Columns of the tables in `scope`, each with its table, in table order.
async fn column_rows(
    c: &mut Conn,
    db: &str,
    names: Option<&[String]>,
) -> Result<Vec<(String, ColumnRow)>> {
    let (filter, params) = scope("", db, names);
    type Row9 = (
        String,
        String,
        String,
        Option<String>,
        String,
        String,
        Option<String>,
        Option<String>,
        String,
    );
    let rows: Vec<Row9> = exec_rows(
        c,
        format!(
            "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, EXTRA, \
             COLUMN_COMMENT, COLLATION_NAME, GENERATION_EXPRESSION, TABLE_NAME \
             FROM information_schema.COLUMNS WHERE {filter} \
             ORDER BY TABLE_NAME, ORDINAL_POSITION"
        ),
        params,
    )
    .await?;
    Ok(rows
        .into_iter()
        .map(|(a, b, c, d, e, f, g, h, table)| (table, (a, b, c, d, e, f, g, h)))
        .collect())
}

/// Index parts of the tables in `scope`, in table, then key order (primary key first).
async fn index_rows(c: &mut Conn, db: &str, names: Option<&[String]>) -> Result<Vec<IndexRow>> {
    let (filter, params) = scope("", db, names);
    // EXPRESSION (functional index parts) is MySQL 8.0.13+.
    let query = |expression: &str| {
        format!(
            "SELECT TABLE_NAME, INDEX_NAME, NON_UNIQUE, COLUMN_NAME, SUB_PART, COLLATION, \
             INDEX_TYPE, INDEX_COMMENT, {expression} FROM information_schema.STATISTICS \
             WHERE {filter} ORDER BY TABLE_NAME, INDEX_NAME = 'PRIMARY' DESC, INDEX_NAME, \
             SEQ_IN_INDEX"
        )
    };
    match exec_rows(c, query("EXPRESSION"), params.clone()).await {
        Ok(rows) => Ok(rows),
        // MySQL before 8.0.13 and MariaDB fail on the missing column; any other failure fails the
        // second query too and is reported from there.
        Err(_) => exec_rows(c, query("NULL"), params).await,
    }
}

/// One table's definition from its catalog rows; `srids` are its columns' SRIDs by name.
fn assemble(
    db: &str,
    table: &str,
    columns: Vec<ColumnRow>,
    rows: Vec<IndexRow>,
    options: TableOptions,
    mariadb: bool,
    srids: Option<&HashMap<String, u32>>,
) -> Result<TableDef> {
    let mut primary_key = Vec::new();
    let mut indexes: Vec<IndexDef> = Vec::new();
    for (_, name, non_unique, column, prefix, order, index_type, comment, expression) in rows {
        if name == "PRIMARY" {
            match column {
                Some(column) if prefix.is_none() => primary_key.push(column),
                _ => {
                    return Err(invalid(format!(
                        "The primary key of {db}.{table} uses a prefix or an expression; \
                         its structure cannot be edited here"
                    )));
                }
            }
            continue;
        }
        let part = IndexColumn {
            expression: column
                .is_none()
                .then(|| expression.map(|e| unescape_catalog(&e)))
                .flatten(),
            name: column.unwrap_or_default(),
            prefix,
            desc: order.as_deref() == Some("D"),
        };
        match indexes.last_mut() {
            Some(index) if index.name == name => index.columns.push(part),
            _ => indexes.push(IndexDef {
                name,
                kind: match index_type.as_str() {
                    "FULLTEXT" => IndexKind::Fulltext,
                    "SPATIAL" => IndexKind::Spatial,
                    _ if non_unique == 0 => IndexKind::Unique,
                    _ => IndexKind::Index,
                },
                columns: vec![part],
                comment,
            }),
        }
    }
    Ok(TableDef {
        columns: columns
            .into_iter()
            .map(|row| {
                let mut column = column_from_row(row, mariadb);
                column.srid = srids.and_then(|s| s.get(&column.name)).copied();
                column
            })
            .collect(),
        primary_key,
        indexes,
        options,
    })
}

/// Reads `db.table` from information_schema.
async fn load(c: &mut Conn, db: &str, table: &str) -> Result<TableDef> {
    refuse_system(db)?;
    let (kind, engine, collation, comment, auto_increment) =
        exec_row::<(String, Option<String>, Option<String>, String, Option<u64>), _, _>(
            c,
            "SELECT TABLE_TYPE, ENGINE, TABLE_COLLATION, TABLE_COMMENT, AUTO_INCREMENT \
             FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
            (db, table),
        )
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Table {db}.{table} not found")))?;
    if kind != "BASE TABLE" {
        return Err(invalid(format!(
            "{db}.{table} is a view; only tables can be edited"
        )));
    }
    let only = [table.to_string()];
    let columns = column_rows(c, db, Some(&only))
        .await?
        .into_iter()
        .map(|(_, row)| row)
        .collect();
    let rows = index_rows(c, db, Some(&only)).await?;
    let options = TableOptions {
        engine,
        collation,
        comment,
        auto_increment,
        convert: false,
    };
    let mariadb = is_mariadb(c).await?;
    let srids = srid_columns(c, db, Some(&only), mariadb)
        .await
        .unwrap_or_default();
    assemble(db, table, columns, rows, options, mariadb, srids.get(table))
}

/// Every base table of `db` (or just those of `names`) with its definition, in name order, read
/// with one query per kind of catalog row instead of three per table. A table whose structure
/// cannot be modeled (a primary key on a prefix) comes back as its error, not as a failure of the
/// rest. The flag says whether the server keeps column SRIDs.
pub(super) async fn load_many(
    c: &mut Conn,
    db: &str,
    names: Option<&[String]>,
) -> Result<(Vec<(String, Result<TableDef>)>, bool)> {
    refuse_system(db)?;
    if names.is_some_and(<[String]>::is_empty) {
        return Ok((Vec::new(), true));
    }
    let (filter, params) = scope("", db, names);
    let tables: Vec<TableRow> = exec_rows(
        c,
        format!(
            "SELECT TABLE_NAME, ENGINE, TABLE_COLLATION, TABLE_COMMENT, AUTO_INCREMENT \
             FROM information_schema.TABLES WHERE {filter} AND TABLE_TYPE = 'BASE TABLE' \
             ORDER BY TABLE_NAME"
        ),
        params,
    )
    .await?;
    let mariadb = is_mariadb(c).await?;
    let mut columns: HashMap<String, Vec<ColumnRow>> = HashMap::new();
    for (table, row) in column_rows(c, db, names).await? {
        columns.entry(table).or_default().push(row);
    }
    let mut indexes: HashMap<String, Vec<IndexRow>> = HashMap::new();
    for row in index_rows(c, db, names).await? {
        indexes.entry(row.0.clone()).or_default().push(row);
    }
    let srids = srid_columns(c, db, names, mariadb).await;
    let tables = tables
        .into_iter()
        .map(|(name, engine, collation, comment, auto_increment)| {
            let options = TableOptions {
                engine,
                collation,
                comment,
                auto_increment,
                convert: false,
            };
            let def = assemble(
                db,
                &name,
                columns.remove(&name).unwrap_or_default(),
                indexes.remove(&name).unwrap_or_default(),
                options,
                mariadb,
                srids.as_ref().and_then(|s| s.get(&name)),
            );
            (name, def)
        })
        .collect();
    Ok((tables, srids.is_some()))
}

/// Table → column → SRID of the spatial columns that have one, or `None` when the server keeps no
/// column SRIDs. MySQL 8.0+ has them in `COLUMNS.SRS_ID` (older servers fail on it); MariaDB's
/// `REF_SYSTEM_ID` shows only in GEOMETRY_COLUMNS, with 0 for none. Any other failure fails the
/// next query.
async fn srid_columns(
    c: &mut Conn,
    db: &str,
    names: Option<&[String]>,
    mariadb: bool,
) -> Option<HashMap<String, HashMap<String, u32>>> {
    let (sql, params) = if mariadb {
        let (filter, params) = scope("G_", db, names);
        let sql = format!(
            "SELECT G_TABLE_NAME, G_GEOMETRY_COLUMN, SRID \
             FROM information_schema.GEOMETRY_COLUMNS WHERE {filter} AND SRID <> 0"
        );
        (sql, params)
    } else {
        let (filter, params) = scope("", db, names);
        let sql = format!(
            "SELECT TABLE_NAME, COLUMN_NAME, SRS_ID FROM information_schema.COLUMNS \
             WHERE {filter} AND SRS_ID IS NOT NULL"
        );
        (sql, params)
    };
    let rows: Vec<(String, String, u32)> = exec_rows(c, sql, params).await.ok()?;
    let mut out: HashMap<String, HashMap<String, u32>> = HashMap::new();
    for (table, column, srid) in rows {
        out.entry(table).or_default().insert(column, srid);
    }
    Some(out)
}

/// The table as it is now.
pub async fn table_def(pool: &Pool, db: &str, table: &str) -> Result<TableDef> {
    let mut c = get_conn(pool).await?;
    fresh_stats(&mut c).await;
    load(&mut c, db, table).await
}

/// The review text for the change, with the notes that need the server: how big the table is and
/// whether the columns that become NOT NULL hold NULLs.
pub async fn preview(
    pool: &Pool,
    db: &str,
    table: &str,
    current: &TableDef,
    desired: &TableDef,
) -> Result<AlterPreview> {
    refuse_system(db)?;
    let plan = diff(current, desired)?;
    let statements = plan.statements(db, table);
    if statements.is_empty() {
        return Ok(AlterPreview {
            sql: String::new(),
            destructive: false,
        });
    }
    let mut warnings = plan.warnings.clone();
    let mut c = get_conn(pool).await?;
    fresh_stats(&mut c).await;
    let rows = exec_row::<Option<u64>, _, _>(
        &mut c,
        "SELECT TABLE_ROWS FROM information_schema.TABLES \
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
        (db, table),
    )
    .await?
    .flatten();
    if let Some(rows) = rows.filter(|r| *r >= BIG_TABLE_ROWS) {
        warnings.push(format!(
            "The table has about {rows} rows; the ALTER may take a long time and hold locks."
        ));
    }
    if !plan.not_null.is_empty() {
        let counts = plan
            .not_null
            .iter()
            .map(|n| {
                format!(
                    "CAST(COALESCE(SUM({} IS NULL), 0) AS UNSIGNED)",
                    quote_ident(n)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let counted = query_row::<Row>(
            &mut c,
            format!(
                "SELECT /*+ MAX_EXECUTION_TIME({SCAN_LIMIT_MS}) */ {counts} FROM {}",
                table_ref(Some(db), table)
            ),
        )
        .await;
        match counted {
            Ok(Some(row)) => {
                for (i, name) in plan.not_null.iter().enumerate() {
                    let nulls = row.get_opt::<u64, _>(i).and_then(|v| v.ok()).unwrap_or(0);
                    if nulls > 0 {
                        warnings.push(format!(
                            "Column {name} becomes NOT NULL but {nulls} rows hold NULL: the ALTER \
                             fails or turns them into the type's implicit default, depending on sql_mode."
                        ));
                    }
                }
            }
            Ok(None) => {}
            Err(e) => warnings.push(format!(
                "Could not check whether {} hold NULLs: {e}",
                plan.not_null.join(", ")
            )),
        }
    }
    Ok(AlterPreview {
        sql: script(&warnings, &statements),
        destructive: plan.destructive,
    })
}

/// Runs the change. The table is read again first, and a change by someone else since `current`
/// was read refuses it. DDL cannot be rolled back, so when a later statement fails the error says
/// which earlier ones went in.
pub async fn apply(
    pool: &Pool,
    db: &str,
    table: &str,
    current: &TableDef,
    desired: &TableDef,
) -> Result<()> {
    let plan = diff(current, desired)?;
    let statements = plan.statements(db, table);
    if statements.is_empty() {
        return Err(invalid("There are no changes to apply"));
    }
    let mut c = get_conn(pool).await?;
    fresh_stats(&mut c).await;
    let live = load(&mut c, db, table).await?;
    if !live.same_structure(current) {
        return Err(invalid(
            "The table was changed by someone else after it was loaded. \
             Refresh the panel and make the changes again.",
        ));
    }
    let total = statements.len();
    for (i, statement) in statements.iter().enumerate() {
        c.query_drop(statement).await.map_err(|e| {
            if i == 0 {
                AppError::query(e)
            } else {
                AppError::query(format!(
                    "Statement {} of {total} failed; the {} before it already ran: {e}",
                    i + 1,
                    if i == 1 { "one" } else { "ones" }
                ))
            }
        })?;
    }
    Ok(())
}

/// Creates the table `create_statement` describes. An existing table of that name is the
/// server's error.
pub async fn create(pool: &Pool, db: &str, table: &str, def: &TableDef) -> Result<()> {
    refuse_system(db)?;
    let statement = create_statement(db, table, def)?;
    let mut c = get_conn(pool).await?;
    c.query_drop(statement).await.map_err(AppError::query)
}

#[cfg(test)]
mod tests {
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
        }
    }

    fn not_null(mut c: ColumnDef) -> ColumnDef {
        c.nullable = false;
        c.default = ColumnDefault::Absent;
        c
    }

    fn idx(name: &str, kind: IndexKind, columns: &[&str]) -> IndexDef {
        IndexDef {
            name: name.into(),
            kind,
            columns: columns
                .iter()
                .map(|n| IndexColumn {
                    name: (*n).into(),
                    prefix: None,
                    desc: false,
                    expression: None,
                })
                .collect(),
            comment: String::new(),
        }
    }

    /// `id` (primary key), `name`, `qty`.
    fn base() -> TableDef {
        let mut id = not_null(col("id", "int"));
        id.auto_increment = true;
        TableDef {
            columns: vec![id, col("name", "varchar(50)"), not_null(col("qty", "int"))],
            primary_key: vec!["id".into()],
            indexes: vec![idx("idx_name", IndexKind::Index, &["name"])],
            options: TableOptions {
                engine: Some("InnoDB".into()),
                collation: Some("utf8mb4_0900_ai_ci".into()),
                comment: String::new(),
                auto_increment: Some(10),
                convert: false,
            },
        }
    }

    fn clauses(current: &TableDef, desired: &TableDef) -> Vec<String> {
        let clauses = diff(current, desired).unwrap().clauses;
        clauses.into_iter().map(|c| c.sql).collect()
    }

    #[test]
    fn nothing_changed_means_no_statement() {
        let t = base();
        let plan = diff(&t, &t).unwrap();
        assert!(plan.is_empty());
        assert!(plan.statements("d", "t").is_empty());
        assert!(plan.warnings.is_empty() && !plan.destructive);
    }

    #[test]
    fn spellings_of_the_same_definition_are_no_change() {
        let mut d = base();
        d.columns[1].column_type = "VARCHAR(50)".into();
        d.columns[2].column_type = " int ".into();
        // Nullable: no default and DEFAULT NULL are the same.
        d.columns[1].default = ColumnDefault::Absent;
        d.options.auto_increment = None;
        assert!(diff(&base(), &d).unwrap().is_empty());

        // An integer's display width is no difference (5.7 prints it, 8.0.19+ does not)...
        d.columns[2].column_type = "int(11)".into();
        assert!(diff(&base(), &d).unwrap().is_empty());
        // ...but the type after it is, and with ZEROFILL the width pads the values.
        d.columns[2].column_type = "int(11) unsigned".into();
        assert_eq!(
            clauses(&base(), &d),
            ["MODIFY COLUMN `qty` int(11) unsigned NOT NULL"]
        );
        let mut z = base();
        z.columns[2].column_type = "int(5) unsigned zerofill".into();
        let mut w = z.clone();
        w.columns[2].column_type = "int(8) unsigned zerofill".into();
        assert_eq!(clauses(&z, &w).len(), 1);
        // MySQL 8.0 keeps tinyint(1): drivers read it as a boolean, unlike a tinyint.
        let mut b = base();
        b.columns[2].column_type = "tinyint(1)".into();
        let mut t = b.clone();
        t.columns[2].column_type = "tinyint(4)".into();
        assert_eq!(clauses(&b, &t).len(), 1);
        t.columns[2].column_type = "tinyint".into();
        assert_eq!(clauses(&b, &t).len(), 1);
    }

    #[test]
    fn an_srid_is_written_for_mysql_and_mariadb_and_compared() {
        let mut p = base();
        p.columns.push(not_null(col("at", "point")));
        let mut d = p.clone();
        d.columns[3].srid = Some(4326);
        assert_eq!(
            clauses(&p, &d),
            [
                "MODIFY COLUMN `at` point /*!80003 SRID 4326 */ /*M!100102 REF_SYSTEM_ID=4326 */ NOT NULL"
            ]
        );
        // A rename keeps it: the CHANGE writes the whole definition.
        let mut r = d.clone();
        r.columns[3].name = "loc".into();
        r.columns[3].renamed_from = Some("at".into());
        assert_eq!(
            clauses(&d, &r),
            [
                "CHANGE COLUMN `at` `loc` point /*!80003 SRID 4326 */ /*M!100102 REF_SYSTEM_ID=4326 */ NOT NULL"
            ]
        );
        let mut bad = base();
        bad.columns[2].srid = Some(4326);
        assert!(diff(&base(), &bad).is_err());
    }

    #[test]
    fn adds_a_column_at_the_end_without_a_position() {
        let mut d = base();
        d.columns.push(col("note", "text"));
        assert_eq!(
            clauses(&base(), &d),
            ["ADD COLUMN `note` text NULL DEFAULT NULL"]
        );
    }

    #[test]
    fn adds_a_column_in_the_middle_and_at_the_front() {
        let mut d = base();
        d.columns.insert(1, not_null(col("a", "int")));
        d.columns.insert(0, col("first", "date"));
        assert_eq!(
            clauses(&base(), &d),
            [
                "ADD COLUMN `first` date NULL DEFAULT NULL FIRST",
                "ADD COLUMN `a` int NOT NULL AFTER `id`"
            ]
        );
    }

    #[test]
    fn drops_a_column_with_a_warning() {
        let mut d = base();
        d.columns.remove(2);
        let plan = diff(&base(), &d).unwrap();
        assert_eq!(plan.clauses, ["DROP COLUMN `qty`"]);
        assert!(plan.destructive);
        assert!(plan.warnings[0].contains("qty"));
    }

    #[test]
    fn clauses_say_which_changes_lose_something() {
        // A column that goes, an index that goes, a type that narrows: destructive, with a note.
        let mut d = base();
        d.columns.remove(2);
        d.indexes.clear();
        d.columns[1].column_type = "varchar(10)".into();
        let plan = diff(&base(), &d).unwrap();
        let flags: Vec<(&str, bool)> = plan
            .clauses
            .iter()
            .map(|c| (c.sql.as_str(), c.destructive && c.warning.is_some()))
            .collect();
        assert_eq!(
            flags,
            [
                ("DROP INDEX `idx_name`", true),
                ("DROP COLUMN `qty`", true),
                ("MODIFY COLUMN `name` varchar(10) NULL DEFAULT NULL", true),
            ]
        );

        // An index that is replaced, a type that widens, a new column: nothing is lost.
        let mut d = base();
        d.indexes[0] = idx("idx_name", IndexKind::Unique, &["name"]);
        d.columns[1].column_type = "varchar(80)".into();
        d.columns.push(col("note", "text"));
        let plan = diff(&base(), &d).unwrap();
        assert!(plan.clauses.iter().all(|c| !c.destructive), "{plan:?}");
        // The drop of the replaced index still carries the note, for the review.
        let drop = &plan.clauses[0];
        assert_eq!(drop.sql, "DROP INDEX `idx_name`");
        assert!(drop.warning.is_some());
    }

    #[test]
    fn rewritten_lists_the_columns_whose_definition_changes() {
        let mut d = base();
        d.columns[1].column_type = "varchar(80)".into();
        // Only renamed: the definition is the same.
        d.columns[2].name = "amount".into();
        d.columns[2].renamed_from = Some("qty".into());
        let plan = diff(&base(), &d).unwrap();
        assert_eq!(plan.rewritten, ["name"]);
        assert!(diff(&base(), &base()).unwrap().rewritten.is_empty());
    }

    #[test]
    fn clauses_become_one_alter_statement() {
        assert_eq!(
            alter_statement("d", "t", &["DROP COLUMN `a`", "ADD COLUMN `b` int NULL"]).as_deref(),
            Some("ALTER TABLE `d`.`t`\n  DROP COLUMN `a`,\n  ADD COLUMN `b` int NULL;")
        );
        assert_eq!(alter_statement("d", "t", &[]), None);
    }

    #[test]
    fn modifies_in_place_without_a_position() {
        let mut d = base();
        d.columns[1].column_type = "varchar(100)".into();
        d.columns[1].comment = "who's".into();
        assert_eq!(
            clauses(&base(), &d),
            ["MODIFY COLUMN `name` varchar(100) NULL DEFAULT NULL COMMENT 'who\\'s'"]
        );
    }

    #[test]
    fn keeps_a_columns_own_collation_when_it_changes() {
        let mut cur = base();
        cur.columns[1].collation = Some("utf8mb4_bin".into());
        let mut d = cur.clone();
        d.columns[1].comment = "x".into();
        assert_eq!(
            clauses(&cur, &d),
            ["MODIFY COLUMN `name` varchar(50) COLLATE utf8mb4_bin NULL DEFAULT NULL COMMENT 'x'"]
        );
    }

    #[test]
    fn a_rename_is_a_change_that_keeps_or_changes_the_definition() {
        let mut d = base();
        d.columns[1].name = "title".into();
        d.columns[1].renamed_from = Some("name".into());
        d.indexes[0].columns[0].name = "title".into();
        // The index follows the column: no DROP/ADD.
        assert_eq!(
            clauses(&base(), &d),
            ["CHANGE COLUMN `name` `title` varchar(50) NULL DEFAULT NULL"]
        );

        d.columns[1].comment = "c".into();
        assert_eq!(
            clauses(&base(), &d),
            ["CHANGE COLUMN `name` `title` varchar(50) NULL DEFAULT NULL COMMENT 'c'"]
        );
    }

    #[test]
    fn a_rename_and_a_new_column_may_swap_names() {
        let mut d = base();
        d.columns[1].name = "name_old".into();
        d.columns[1].renamed_from = Some("name".into());
        d.indexes[0].columns[0].name = "name_old".into();
        d.columns.push(col("name", "varchar(9)"));
        let c = clauses(&base(), &d);
        assert!(
            c[0].starts_with("CHANGE COLUMN `name` `name_old` varchar(50)"),
            "{c:?}"
        );
        assert!(c[1].starts_with("ADD COLUMN `name` varchar(9)"), "{c:?}");
    }

    #[test]
    fn reordering_moves_the_fewest_columns() {
        let mut d = base();
        d.columns.swap(1, 2); // id, qty, name
        let c = clauses(&base(), &d);
        assert_eq!(c.len(), 1, "{c:?}");
        // Either `qty` goes up or `name` goes down; both end in the same order.
        assert!(
            c[0].starts_with("MODIFY COLUMN `qty` int NOT NULL AFTER `id`")
                || c[0].starts_with("MODIFY COLUMN `name` varchar(50)")
                    && c[0].ends_with("AFTER `qty`"),
            "{c:?}"
        );

        let mut front = base();
        front.columns.rotate_right(1); // qty, id, name
        let c = clauses(&base(), &front);
        assert_eq!(c.len(), 1, "{c:?}");
        assert!(
            c[0].starts_with("MODIFY COLUMN `qty`") && c[0].ends_with("FIRST"),
            "{c:?}"
        );
    }

    #[test]
    fn changes_the_primary_key() {
        let mut d = base();
        d.primary_key = vec!["id".into(), "qty".into()];
        let plan = diff(&base(), &d).unwrap();
        assert_eq!(
            plan.clauses,
            ["DROP PRIMARY KEY", "ADD PRIMARY KEY (`id`, `qty`)"]
        );
        assert!(plan.destructive);

        let mut none = base();
        none.primary_key.clear();
        none.columns[0].auto_increment = false;
        assert_eq!(clauses(&base(), &none)[0], "DROP PRIMARY KEY");

        // A renamed key column is the same key.
        let mut renamed = base();
        renamed.columns[0].name = "pk".into();
        renamed.columns[0].renamed_from = Some("id".into());
        renamed.primary_key = vec!["pk".into()];
        let c = clauses(&base(), &renamed);
        assert_eq!(c.len(), 1, "{c:?}");
        assert!(c[0].starts_with("CHANGE COLUMN `id` `pk` int"), "{c:?}");
    }

    #[test]
    fn adds_drops_and_changes_indexes() {
        let mut d = base();
        d.indexes.clear();
        let plan = diff(&base(), &d).unwrap();
        assert_eq!(plan.clauses, ["DROP INDEX `idx_name`"]);
        assert!(plan.destructive);

        let mut d = base();
        d.indexes.push(idx("u_qty", IndexKind::Unique, &["qty"]));
        d.indexes.push(IndexDef {
            name: "ft".into(),
            kind: IndexKind::Fulltext,
            columns: vec![IndexColumn {
                name: "name".into(),
                prefix: None,
                desc: false,
                expression: None,
            }],
            comment: "text search".into(),
        });
        let plan = diff(&base(), &d).unwrap();
        assert_eq!(
            plan.clauses,
            [
                "ADD CONSTRAINT `u_qty` UNIQUE INDEX (`qty`)",
                "ADD FULLTEXT INDEX `ft` (`name`) COMMENT 'text search'"
            ]
        );
        assert!(!plan.destructive);

        // Same name, other columns: dropped and added in the same statement.
        let mut d = base();
        d.indexes[0].columns = vec![
            IndexColumn {
                name: "name".into(),
                prefix: Some(10),
                desc: true,
                expression: None,
            },
            IndexColumn {
                name: "qty".into(),
                prefix: None,
                desc: false,
                expression: None,
            },
        ];
        assert_eq!(
            clauses(&base(), &d),
            [
                "DROP INDEX `idx_name`",
                "ADD INDEX `idx_name` (`name`(10) DESC, `qty`)"
            ]
        );
    }

    #[test]
    fn defaults_are_told_apart() {
        let render = |d: ColumnDefault, nullable: bool| {
            let mut c = col("x", "varchar(5)");
            c.nullable = nullable;
            c.default = d;
            column_sql(&c, None).unwrap()
        };
        assert_eq!(
            render(ColumnDefault::Absent, false),
            "`x` varchar(5) NOT NULL"
        );
        assert_eq!(render(ColumnDefault::Absent, true), "`x` varchar(5) NULL");
        assert_eq!(
            render(ColumnDefault::Null, true),
            "`x` varchar(5) NULL DEFAULT NULL"
        );
        assert_eq!(
            render(ColumnDefault::Literal(String::new()), false),
            "`x` varchar(5) NOT NULL DEFAULT ''"
        );
        assert_eq!(
            render(ColumnDefault::Literal("it's\\".into()), false),
            "`x` varchar(5) NOT NULL DEFAULT 'it\\'s\\\\'"
        );
        assert_eq!(
            render(ColumnDefault::Literal("NULL".into()), false),
            "`x` varchar(5) NOT NULL DEFAULT 'NULL'"
        );
        assert_eq!(
            render(ColumnDefault::Expr("current_timestamp".into()), false),
            "`x` varchar(5) NOT NULL DEFAULT CURRENT_TIMESTAMP"
        );
        assert_eq!(
            render(ColumnDefault::Expr("now(3)".into()), false),
            "`x` varchar(5) NOT NULL DEFAULT NOW(3)"
        );
        assert_eq!(
            render(ColumnDefault::Expr("uuid()".into()), false),
            "`x` varchar(5) NOT NULL DEFAULT (uuid())"
        );
        assert_eq!(
            render(ColumnDefault::Expr("(1 + 1)".into()), false),
            "`x` varchar(5) NOT NULL DEFAULT (1 + 1)"
        );
        let mut bit = col("b", "bit(3)");
        bit.default = ColumnDefault::Literal("b'101'".into());
        assert_eq!(
            column_sql(&bit, None).unwrap(),
            "`b` bit(3) NULL DEFAULT b'101'"
        );
        let mut ts = col("t", "timestamp");
        ts.nullable = false;
        ts.default = ColumnDefault::Expr("CURRENT_TIMESTAMP".into());
        ts.on_update = Some("current_timestamp".into());
        assert_eq!(
            column_sql(&ts, None).unwrap(),
            "`t` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP"
        );
        // A NOT NULL column cannot default to NULL.
        let mut c = col("x", "int");
        c.nullable = false;
        c.default = ColumnDefault::Null;
        assert!(column_sql(&c, None).is_err());
    }

    #[test]
    fn a_default_changing_kind_is_a_change() {
        let mut d = base();
        d.columns[2].default = ColumnDefault::Literal(String::new());
        assert_eq!(
            clauses(&base(), &d),
            ["MODIFY COLUMN `qty` int NOT NULL DEFAULT ''"]
        );
        // Equivalent expression spellings are not.
        let mut cur = base();
        cur.columns[1].column_type = "datetime".into();
        cur.columns[1].default = ColumnDefault::Expr("CURRENT_TIMESTAMP".into());
        let mut d = cur.clone();
        d.columns[1].default = ColumnDefault::Expr("now()".into());
        assert!(diff(&cur, &d).unwrap().is_empty());
        d.columns[1].default = ColumnDefault::Expr("now(3)".into());
        assert!(!diff(&cur, &d).unwrap().is_empty());
    }

    #[test]
    fn collation_default_only_or_convert() {
        let mut d = base();
        d.options.collation = Some("utf8mb4_bin".into());
        let plan = diff(&base(), &d).unwrap();
        assert_eq!(
            plan.clauses,
            ["DEFAULT CHARACTER SET utf8mb4 COLLATE utf8mb4_bin"]
        );
        assert!(plan.convert.is_none() && !plan.destructive);

        // Convert: its own statement, and the columns' collations are not touched afterwards.
        let mut cur = base();
        cur.columns[1].collation = Some("utf8mb4_0900_ai_ci".into());
        let mut d = cur.clone();
        d.options.collation = Some("latin1_swedish_ci".into());
        d.options.convert = true;
        d.columns.push(col("extra", "varchar(5)"));
        let plan = diff(&cur, &d).unwrap();
        assert_eq!(
            plan.convert.as_deref(),
            Some("CONVERT TO CHARACTER SET latin1 COLLATE latin1_swedish_ci")
        );
        assert!(plan.destructive);
        assert_eq!(
            plan.clauses,
            ["ADD COLUMN `extra` varchar(5) NULL DEFAULT NULL"]
        );
        let statements = plan.statements("db", "t");
        assert_eq!(
            statements,
            [
                "ALTER TABLE `db`.`t`\n  CONVERT TO CHARACTER SET latin1 COLLATE latin1_swedish_ci;",
                "ALTER TABLE `db`.`t`\n  ADD COLUMN `extra` varchar(5) NULL DEFAULT NULL;"
            ]
        );
        // The same collation needs no conversion.
        d.options.collation = cur.options.collation.clone();
        assert!(diff(&cur, &d).unwrap().convert.is_none());
    }

    #[test]
    fn table_options_and_the_auto_increment_value() {
        let mut d = base();
        d.options.engine = Some("MyISAM".into());
        d.options.comment = "it's".into();
        d.options.auto_increment = Some(500);
        assert_eq!(
            clauses(&base(), &d),
            [
                "ENGINE = MyISAM",
                "COMMENT = 'it\\'s'",
                "AUTO_INCREMENT = 500"
            ]
        );
        // The engine's case is not a change.
        d.options.engine = Some("innodb".into());
        d.options.comment = String::new();
        d.options.auto_increment = None;
        assert!(diff(&base(), &d).unwrap().is_empty());
    }

    #[test]
    fn statements_put_one_clause_per_line() {
        let mut d = base();
        d.columns.remove(2);
        d.columns.push(col("z", "int"));
        let s = diff(&base(), &d).unwrap().statements("sh`op", "or`ders");
        assert_eq!(s.len(), 1);
        assert_eq!(
            s[0],
            "ALTER TABLE `sh``op`.`or``ders`\n  DROP COLUMN `qty`,\n  ADD COLUMN `z` int NULL DEFAULT NULL;"
        );
    }

    #[test]
    fn narrowing_and_not_null_are_flagged() {
        let mut d = base();
        d.columns[1].column_type = "varchar(10)".into();
        d.columns[1].nullable = false;
        d.columns[1].default = ColumnDefault::Absent;
        let plan = diff(&base(), &d).unwrap();
        assert!(
            plan.warnings.iter().any(|w| w.contains("cut off")),
            "{:?}",
            plan.warnings
        );
        assert_eq!(plan.not_null, ["name"]);

        for (old, new, flagged) in [
            ("int", "bigint", false),
            ("bigint", "int", true),
            ("int", "int unsigned", true),
            ("int unsigned", "bigint", false),
            ("varchar(10)", "varchar(20)", false),
            ("varchar(20)", "varchar(10)", true),
            ("varchar(20)", "text", false),
            ("text", "varchar(20)", true),
            ("decimal(10,2)", "decimal(8,2)", true),
            ("decimal(10,2)", "decimal(12,4)", false),
            ("decimal(10,2)", "int", true),
            ("enum('a','b')", "enum('a','b','c')", false),
            ("enum('a','b')", "enum('a')", true),
            ("int", "varchar(11)", true),
            ("date", "datetime", false),
        ] {
            assert_eq!(type_warning(old, new).is_some(), flagged, "{old} -> {new}");
        }
    }

    #[test]
    fn script_shows_warnings_as_comments() {
        let text = script(
            &["Dropping column a.\nreally".into()],
            &["ALTER TABLE `t`\n  DROP COLUMN `a`;".into()],
        );
        assert_eq!(
            text,
            "-- WARNING: Dropping column a. really\n\nALTER TABLE `t`\n  DROP COLUMN `a`;"
        );
        assert_eq!(script(&[], &["S;".into()]), "S;");
    }

    #[test]
    fn types_pass_only_the_conservative_pattern() {
        for ok in [
            "int",
            "INT UNSIGNED ZEROFILL",
            "varchar(255)",
            "decimal(10, 2)",
            "double precision",
            "timestamp(6)",
            "enum('a','b c','it''s')",
            "set('x', 'y')",
            "varchar(10) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin",
            "json",
            "bit(1)",
        ] {
            assert!(check_type(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "int; DROP TABLE t",
            "int) NOT NULL, ADD COLUMN x int --",
            "int NOT NULL",
            "varchar(10) DEFAULT 'x'",
            "varchar()",
            "varchar(a)",
            "enum('a)",
            "enum('a\\')",
            "enum(a)",
            "int(10) (5)",
            "1int",
            "int /* x */",
            "varchar(10) CHARACTER SET",
            "int auto_increment",
        ] {
            assert!(check_type(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn expressions_must_stay_inside_their_parentheses() {
        assert!(!check_expression("a + b").unwrap());
        assert!(check_expression("(a + b)").unwrap());
        assert!(!check_expression("(a) + (b)").unwrap());
        assert!(!check_expression("concat(')', 'x')").unwrap());
        // An escaped quote keeps the string open, as MySQL reads it.
        assert!(!check_expression(r"concat(_utf8mb4'c\'d', `a\`)").unwrap());
        assert_eq!(
            unescape_catalog(r"concat(_utf8mb4\'c\\\'d\')"),
            r"concat(_utf8mb4'c\'d')"
        );
        for bad in [
            "1); DROP TABLE t; (1",
            "1) , DROP COLUMN a, ADD b INT DEFAULT (1",
            "a -- b",
            "a /* b */",
            "a # b",
            "'open",
            "(open",
            "a\\b",
            r"concat('a\')) , DROP COLUMN x, ADD y INT DEFAULT ((1",
            "",
            "a\nb",
        ] {
            assert!(check_expression(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn hostile_definitions_are_refused_before_any_sql_is_made() {
        let mut d = base();
        d.columns[1].column_type = "varchar(10); DROP TABLE x".into();
        assert!(diff(&base(), &d).is_err());

        let mut d = base();
        d.columns[1].default = ColumnDefault::Expr("1) , DROP COLUMN id --".into());
        assert!(diff(&base(), &d).is_err());

        let mut d = base();
        d.options.collation = Some("utf8mb4_bin; DROP".into());
        assert!(diff(&base(), &d).is_err());
        let mut d = base();
        d.options.engine = Some("x y".into());
        assert!(diff(&base(), &d).is_err());

        // Names are quoted, not refused.
        let mut d = base();
        d.columns.push(col("we`ird", "int"));
        assert_eq!(
            clauses(&base(), &d),
            ["ADD COLUMN `we``ird` int NULL DEFAULT NULL"]
        );
    }

    #[test]
    fn inconsistent_tables_are_refused() {
        let expect_err = |f: fn(&mut TableDef)| {
            let mut d = base();
            f(&mut d);
            assert!(diff(&base(), &d).is_err());
        };
        expect_err(|d| d.columns.clear());
        expect_err(|d| d.columns.push(col("NAME", "int"))); // duplicate, case-insensitive
        expect_err(|d| d.columns[1].name = String::new());
        expect_err(|d| d.primary_key = vec!["name".into()]); // nullable
        expect_err(|d| d.primary_key = vec!["nope".into()]);
        expect_err(|d| d.primary_key = vec!["id".into(), "ID".into()]);
        expect_err(|d| d.indexes.push(idx("idx_name", IndexKind::Index, &["qty"])));
        expect_err(|d| d.indexes.push(idx("PRIMARY", IndexKind::Index, &["qty"])));
        expect_err(|d| d.indexes.push(idx("x", IndexKind::Index, &["missing"])));
        expect_err(|d| d.indexes.push(idx("x", IndexKind::Index, &[])));
        expect_err(|d| d.columns[1].renamed_from = Some("missing".into()));
        expect_err(|d| {
            d.columns[1].renamed_from = Some("qty".into());
            d.columns[2].renamed_from = Some("qty".into());
        });
        expect_err(|d| {
            d.indexes[0].kind = IndexKind::Fulltext;
            d.indexes[0].columns[0].prefix = Some(5);
        });
    }

    #[test]
    fn generated_and_invisible_columns_are_written_back() {
        let mut g = col("total", "int");
        g.generated = Some(Generated {
            expression: "`qty` * 2".into(),
            stored: true,
        });
        assert_eq!(
            column_sql(&g, None).unwrap(),
            "`total` int GENERATED ALWAYS AS (`qty` * 2) STORED NULL"
        );
        g.generated = Some(Generated {
            expression: "1); DROP".into(),
            stored: false,
        });
        assert!(column_sql(&g, None).is_err());
        let mut v = col("hidden", "int");
        v.invisible = true;
        v.auto_increment = true;
        assert_eq!(
            column_sql(&v, None).unwrap(),
            "`hidden` int NULL DEFAULT NULL INVISIBLE AUTO_INCREMENT"
        );
    }

    #[test]
    fn rows_become_column_definitions() {
        let row = |default: Option<&str>, extra: &str, nullable: &str| -> ColumnRow {
            (
                "c".into(),
                "datetime".into(),
                nullable.into(),
                default.map(str::to_string),
                extra.into(),
                String::new(),
                None,
                None,
            )
        };
        let c = column_from_row(
            row(
                Some("CURRENT_TIMESTAMP"),
                "DEFAULT_GENERATED on update CURRENT_TIMESTAMP",
                "NO",
            ),
            false,
        );
        assert_eq!(c.default, ColumnDefault::Expr("CURRENT_TIMESTAMP".into()));
        assert_eq!(c.on_update.as_deref(), Some("CURRENT_TIMESTAMP"));
        assert_eq!(
            column_from_row(row(None, "", "YES"), false).default,
            ColumnDefault::Null
        );
        assert_eq!(
            column_from_row(row(None, "", "NO"), false).default,
            ColumnDefault::Absent
        );
        assert_eq!(
            column_from_row(row(Some(""), "", "NO"), false).default,
            ColumnDefault::Literal(String::new())
        );
        // MySQL reports a default as its value, so one that looks like SQL is just text.
        assert_eq!(
            column_from_row(row(Some("'x@y'"), "", "YES"), false).default,
            ColumnDefault::Literal("'x@y'".into())
        );
        let c = column_from_row(row(None, "auto_increment INVISIBLE", "NO"), false);
        assert!(c.auto_increment && c.invisible);
        let mut r = row(None, "STORED GENERATED", "YES");
        r.7 = Some("`a` + 1".into());
        assert_eq!(
            column_from_row(r, false).generated,
            Some(Generated {
                expression: "`a` + 1".into(),
                stored: true
            })
        );
    }

    #[test]
    fn mariadb_defaults_are_sql_text_and_read_back_as_values() {
        let default = |raw: Option<&str>, nullable: &str| {
            let row: ColumnRow = (
                "c".into(),
                "varchar(50)".into(),
                nullable.into(),
                raw.map(str::to_string),
                String::new(),
                String::new(),
                None,
                None,
            );
            column_from_row(row, true).default
        };
        let literal = |v: &str| ColumnDefault::Literal(v.into());
        assert_eq!(default(Some("'x@y'"), "YES"), literal("x@y"));
        assert_eq!(default(Some("''"), "NO"), literal(""));
        assert_eq!(
            default(Some("'it''s \\\\ \"q\"'"), "YES"),
            literal("it's \\ \"q\"")
        );
        assert_eq!(default(Some("'l1\\nl2\\0z'"), "YES"), literal("l1\nl2\0z"));
        // The text NULL is the default NULL; the string 'NULL' is a string.
        assert_eq!(default(Some("NULL"), "YES"), ColumnDefault::Null);
        assert_eq!(default(Some("'NULL'"), "YES"), literal("NULL"));
        assert_eq!(default(None, "NO"), ColumnDefault::Absent);
        assert_eq!(default(Some("0"), "NO"), literal("0"));
        assert_eq!(default(Some("-1.50"), "NO"), literal("-1.50"));
        assert_eq!(default(Some("b'101'"), "YES"), literal("b'101'"));
        // Functions and expressions stay expressions.
        for e in ["current_timestamp()", "uuid()", "(1 + 1)", "curdate()"] {
            assert_eq!(
                default(Some(e), "YES"),
                ColumnDefault::Expr(e.into()),
                "{e}"
            );
        }
    }

    #[test]
    fn same_structure_ignores_the_auto_increment_counter() {
        let a = base();
        let mut b = base();
        b.options.auto_increment = Some(999);
        assert!(a.same_structure(&b));
        b.columns[1].comment = "x".into();
        assert!(!a.same_structure(&b));
    }

    #[test]
    fn the_wire_format_is_tagged() {
        let json = serde_json::to_value(ColumnDefault::Absent).unwrap();
        assert_eq!(json, serde_json::json!({ "kind": "none" }));
        let json = serde_json::to_value(ColumnDefault::Expr("uuid()".into())).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "kind": "expr", "value": "uuid()" })
        );
        let back: ColumnDef = serde_json::from_value(serde_json::json!({
            "name": "a", "columnType": "int", "nullable": false,
            "default": { "kind": "literal", "value": "0" }
        }))
        .unwrap();
        assert_eq!(back.default, ColumnDefault::Literal("0".into()));
        assert!(back.renamed_from.is_none() && !back.auto_increment);
    }

    #[test]
    fn creates_a_table_from_a_definition() {
        let mut t = base();
        t.columns[1].collation = Some("utf8mb4_bin".into());
        t.columns.push(col("body", "text"));
        let mut i = idx("i", IndexKind::Index, &["name"]);
        i.columns[0].prefix = Some(10);
        i.columns[0].desc = true;
        t.indexes = vec![
            idx("u", IndexKind::Unique, &["qty"]),
            i,
            idx("f", IndexKind::Fulltext, &["body"]),
        ];
        t.options.comment = "it's".into();
        t.options.convert = true;
        assert_eq!(
            create_statement("d", "t", &t).unwrap(),
            "CREATE TABLE `d`.`t` (\n  \
             `id` int NOT NULL AUTO_INCREMENT,\n  \
             `name` varchar(50) COLLATE utf8mb4_bin NULL DEFAULT NULL,\n  \
             `qty` int NOT NULL,\n  \
             `body` text NULL DEFAULT NULL,\n  \
             PRIMARY KEY (`id`),\n  \
             CONSTRAINT `u` UNIQUE KEY (`qty`),\n  \
             KEY `i` (`name`(10) DESC),\n  \
             FULLTEXT KEY `f` (`body`)\n\
             ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci \
             COMMENT='it\\'s' AUTO_INCREMENT=10;"
        );

        // Options and keys are left out when there are none.
        let mut bare = base();
        bare.primary_key.clear();
        bare.indexes.clear();
        bare.options = TableOptions {
            engine: None,
            collation: None,
            comment: String::new(),
            auto_increment: None,
            convert: false,
        };
        let sql = create_statement("d", "t", &bare).unwrap();
        assert!(sql.ends_with("`qty` int NOT NULL\n);"), "{sql}");
        assert!(!sql.contains("KEY"), "{sql}");
    }

    #[test]
    fn a_new_table_must_be_a_valid_definition() {
        let mut none = base();
        none.columns.clear();
        none.primary_key.clear();
        none.indexes.clear();
        let mut renamed = base();
        renamed.columns[1].renamed_from = Some("x".into());
        let mut bad_type = base();
        bad_type.columns[1].column_type = "int); DROP TABLE x; --".into();
        let mut bad_key = base();
        bad_key.primary_key = vec!["missing".into()];
        for (table, def) in [
            ("", base()),
            ("t ", base()),
            ("t", none),
            ("t", renamed),
            ("t", bad_type),
            ("t", bad_key),
        ] {
            assert!(
                matches!(
                    create_statement("d", table, &def),
                    Err(AppError::Invalid(_))
                ),
                "{table:?}"
            );
        }
    }
}
