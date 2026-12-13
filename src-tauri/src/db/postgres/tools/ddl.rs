//! `CREATE` statements of tables and views, rebuilt from the catalogs (PostgreSQL has no
//! `SHOW CREATE TABLE`). The table panel shows them; the dump writes them in its own order.
//!
//! The statements carry no trailing `;`. They are written the way pg_dump reads the catalogs:
//! with `search_path = pg_catalog` for the time of the reading, so every type, function and
//! sequence name in them carries its schema and replays on any connection. They need
//! PostgreSQL 13 or newer (`pg_trigger.tgparentid`).
//!
//! shortcut: tablespaces, owners, privileges, row-level security, rules, statistics targets and
//! per-column storage are left out; a partition keeps only its bound and its own constraints.

use std::fmt::Write as _;

use tokio_postgres::Client;

use crate::db::postgres::{get, pg_error, qualified, quote_ident};
use crate::error::{AppError, Result};

/// A table's definition in the parts a dump writes at different times.
pub(crate) struct TableDdl {
    /// `CREATE SEQUENCE` of the sequences owned by the columns' `serial` defaults; before `create`.
    /// An identity column's sequence is part of its column instead.
    pub sequences: Vec<String>,
    /// `CREATE TABLE` with columns, defaults, identity, NOT NULL, primary key, unique and CHECK.
    /// A partition is `CREATE TABLE … PARTITION OF parent …`, so its parent comes first.
    pub create: String,
    /// `ALTER SEQUENCE … OWNED BY schema.table.column`, right after `create`.
    pub owned_by: Vec<String>,
    /// `ALTER TABLE … ADD CONSTRAINT … FOREIGN KEY …` (and the constraints that are `NOT VALID`),
    /// after every table and its rows exist.
    pub foreign_keys: Vec<String>,
    /// `CREATE INDEX` for the indexes no constraint makes.
    pub indexes: Vec<String>,
    /// `CREATE TRIGGER`, then the `ALTER TABLE … DISABLE TRIGGER` of those that are not on.
    pub triggers: Vec<String>,
    /// `COMMENT ON TABLE/COLUMN/INDEX`.
    pub comments: Vec<String>,
}

impl TableDdl {
    /// Every statement in an order that replays on a database that has the tables it refers to,
    /// each ended by `;`.
    pub(crate) fn script(&self) -> String {
        script(
            self.sequences
                .iter()
                .chain([&self.create])
                .chain(&self.owned_by)
                .chain(&self.indexes)
                .chain(&self.foreign_keys)
                .chain(&self.triggers)
                .chain(&self.comments),
        )
    }
}

/// `statements` each ended by `;`, a blank line between them.
pub(crate) fn script<'a>(statements: impl IntoIterator<Item = &'a String>) -> String {
    statements
        .into_iter()
        .map(|s| format!("{s};\n"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A string literal that reads the same whatever `standard_conforming_strings` is.
pub(crate) fn literal(text: &str) -> String {
    let body = text.replace('\'', "''");
    if text.contains('\\') {
        format!("E'{}'", body.replace('\\', "\\\\"))
    } else {
        format!("'{body}'")
    }
}

pub(crate) async fn table_ddl(c: &Client, schema: &str, table: &str) -> Result<TableDdl> {
    let before = pin(c).await?;
    let ddl = build_table(c, schema, table).await;
    unpin(c, &before).await;
    ddl
}

/// `CREATE VIEW` or `CREATE MATERIALIZED VIEW … WITH NO DATA` of `schema.name`.
pub(crate) async fn view_ddl(c: &Client, schema: &str, name: &str) -> Result<String> {
    let before = pin(c).await?;
    let ddl = build_view(c, schema, name).await;
    unpin(c, &before).await;
    ddl
}

/// What goes with a view's `CREATE`: a materialized view's indexes, then the comments.
pub(crate) async fn view_extras(c: &Client, schema: &str, name: &str) -> Result<Vec<String>> {
    let before = pin(c).await?;
    let extras = build_extras(c, schema, name).await;
    unpin(c, &before).await;
    extras
}

/// Makes the server write schema-qualified names into the definitions it prints. Returns the
/// `search_path` to put back.
async fn pin(c: &Client) -> Result<String> {
    let row = c
        .query_one("SELECT current_setting('search_path')", &[])
        .await
        .map_err(pg_error)?;
    c.batch_execute("SET search_path = pg_catalog")
        .await
        .map_err(pg_error)?;
    get(&row, 0)
}

async fn unpin(c: &Client, before: &str) {
    // Fails only in a transaction an error aborted, which the caller rolls back with the setting.
    let _ = c
        .execute("SELECT set_config('search_path', $1, false)", &[&before])
        .await;
}

// --- Relation header ---

struct Header {
    oid: u32,
    /// `pg_class.relkind`: `r`, `p`, `f`, `v` or `m`.
    kind: String,
    unlogged: bool,
    /// `reloptions`: `fillfactor=70`.
    options: Vec<String>,
    partition_key: Option<String>,
    /// `FOR VALUES …` or `DEFAULT`, when the relation is a partition.
    bound: Option<String>,
    /// Quoted and qualified; a partition's only one is the table it belongs to.
    parents: Vec<String>,
    comment: Option<String>,
}

impl Header {
    /// What `COMMENT ON` calls the relation.
    fn noun(&self) -> &'static str {
        match self.kind.as_str() {
            "f" => "FOREIGN TABLE",
            "v" => "VIEW",
            "m" => "MATERIALIZED VIEW",
            _ => "TABLE",
        }
    }
}

async fn header(c: &Client, schema: &str, name: &str, kinds: &[&str]) -> Result<Header> {
    let row = c
        .query_opt(
            "SELECT c.oid, c.relkind::text, c.relpersistence = 'u', c.reloptions, \
             CASE WHEN c.relkind = 'p' THEN pg_get_partkeydef(c.oid) END, \
             pg_get_expr(c.relpartbound, c.oid), \
             ARRAY(SELECT quote_ident(pn.nspname) || '.' || quote_ident(pc.relname) \
                   FROM pg_inherits i JOIN pg_class pc ON pc.oid = i.inhparent \
                   JOIN pg_namespace pn ON pn.oid = pc.relnamespace \
                   WHERE i.inhrelid = c.oid ORDER BY i.inhseqno), \
             obj_description(c.oid, 'pg_class') \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind::text = ANY ($3)",
            &[&schema, &name, &kinds],
        )
        .await
        .map_err(pg_error)?
        .ok_or_else(|| AppError::NotFound(format!("{schema}.{name} not found")))?;
    Ok(Header {
        oid: get(&row, 0)?,
        kind: get(&row, 1)?,
        unlogged: get(&row, 2)?,
        options: get::<Option<Vec<String>>>(&row, 3)?.unwrap_or_default(),
        partition_key: get(&row, 4)?,
        bound: get(&row, 5)?,
        parents: get(&row, 6)?,
        comment: get(&row, 7)?,
    })
}

// --- Sequences ---

/// A sequence tied to a column: by `serial` (the column owns it) or by identity.
struct Sequence {
    column: i16,
    identity: bool,
    schema: String,
    name: String,
    /// `smallint`, `integer` or `bigint`.
    data_type: String,
    start: i64,
    increment: i64,
    max: i64,
    min: i64,
    cache: i64,
    cycle: bool,
}

impl Sequence {
    /// The options that differ from what the server picks for the type and direction when none
    /// is given (`CREATE SEQUENCE` with none starts at 1 and goes up by 1).
    fn options(&self) -> Vec<String> {
        let (type_min, type_max) = match self.data_type.as_str() {
            "smallint" => (i64::from(i16::MIN), i64::from(i16::MAX)),
            "integer" => (i64::from(i32::MIN), i64::from(i32::MAX)),
            _ => (i64::MIN, i64::MAX),
        };
        let up = self.increment > 0;
        let (min, max) = if up { (1, type_max) } else { (type_min, -1) };
        let start = if up { self.min } else { self.max };
        let mut out = Vec::new();
        if self.increment != 1 {
            out.push(format!("INCREMENT BY {}", self.increment));
        }
        if self.min != min {
            out.push(format!("MINVALUE {}", self.min));
        }
        if self.max != max {
            out.push(format!("MAXVALUE {}", self.max));
        }
        if self.start != start {
            out.push(format!("START WITH {}", self.start));
        }
        if self.cache != 1 {
            out.push(format!("CACHE {}", self.cache));
        }
        if self.cycle {
            out.push("CYCLE".into());
        }
        out
    }

    fn create(&self) -> String {
        // `CREATE SEQUENCE` without a type makes a bigint one.
        let mut out = format!("CREATE SEQUENCE {}", qualified(&self.schema, &self.name));
        if self.data_type != "bigint" {
            let _ = write!(out, " AS {}", self.data_type);
        }
        for option in self.options() {
            let _ = write!(out, " {option}");
        }
        out
    }
}

async fn sequences(c: &Client, oid: u32) -> Result<Vec<Sequence>> {
    c.query(
        "SELECT d.refobjsubid::int2, d.deptype = 'i', sn.nspname::text, sc.relname::text, \
         format_type(s.seqtypid, NULL), s.seqstart, s.seqincrement, s.seqmax, s.seqmin, \
         s.seqcache, s.seqcycle \
         FROM pg_depend d \
         JOIN pg_class sc ON sc.oid = d.objid AND sc.relkind = 'S' \
         JOIN pg_namespace sn ON sn.oid = sc.relnamespace \
         JOIN pg_sequence s ON s.seqrelid = sc.oid \
         WHERE d.classid = 'pg_class'::regclass AND d.refclassid = 'pg_class'::regclass \
         AND d.refobjid = $1 AND d.refobjsubid > 0 AND d.deptype IN ('a', 'i') \
         ORDER BY 1",
        &[&oid],
    )
    .await
    .map_err(pg_error)?
    .iter()
    .map(|row| {
        Ok(Sequence {
            column: get(row, 0)?,
            identity: get(row, 1)?,
            schema: get(row, 2)?,
            name: get(row, 3)?,
            data_type: get(row, 4)?,
            start: get(row, 5)?,
            increment: get(row, 6)?,
            max: get(row, 7)?,
            min: get(row, 8)?,
            cache: get(row, 9)?,
            cycle: get(row, 10)?,
        })
    })
    .collect()
}

// --- Columns ---

struct Column {
    number: i16,
    name: String,
    data_type: String,
    not_null: bool,
    /// `a` always, `d` by default, empty: not an identity column.
    identity: String,
    /// `s` stored, `v` virtual, empty: not generated.
    generated: String,
    /// The default, or the expression of a generated column.
    expression: Option<String>,
    /// Quoted and qualified, when it is not the type's own.
    collation: Option<String>,
    /// Not only inherited from a parent.
    local: bool,
    comment: Option<String>,
}

async fn columns(c: &Client, oid: u32) -> Result<Vec<Column>> {
    c.query(
        "SELECT a.attnum, a.attname::text, format_type(a.atttypid, a.atttypmod), a.attnotnull, \
         a.attidentity::text, a.attgenerated::text, pg_get_expr(d.adbin, d.adrelid), \
         CASE WHEN a.attcollation <> t.typcollation THEN \
              (SELECT quote_ident(cn.nspname) || '.' || quote_ident(co.collname) \
               FROM pg_collation co JOIN pg_namespace cn ON cn.oid = co.collnamespace \
               WHERE co.oid = a.attcollation) END, \
         a.attislocal, col_description(a.attrelid, a.attnum) \
         FROM pg_attribute a JOIN pg_type t ON t.oid = a.atttypid \
         LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
         WHERE a.attrelid = $1 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
        &[&oid],
    )
    .await
    .map_err(pg_error)?
    .iter()
    .map(|row| {
        Ok(Column {
            number: get(row, 0)?,
            name: get(row, 1)?,
            data_type: get(row, 2)?,
            not_null: get(row, 3)?,
            identity: get(row, 4)?,
            generated: get(row, 5)?,
            expression: get(row, 6)?,
            collation: get(row, 7)?,
            local: get(row, 8)?,
            comment: get(row, 9)?,
        })
    })
    .collect()
}

/// `"name" type [COLLATE …] [NOT NULL] [DEFAULT … | GENERATED …]`.
fn column_definition(column: &Column, identity: Option<&Sequence>) -> String {
    let mut out = format!("{} {}", quote_ident(&column.name), column.data_type);
    if let Some(collation) = &column.collation {
        let _ = write!(out, " COLLATE {collation}");
    }
    if column.not_null {
        out.push_str(" NOT NULL");
    }
    match (column.identity.as_str(), column.generated.as_str()) {
        (kind @ ("a" | "d"), _) => {
            let always = if kind == "a" { "ALWAYS" } else { "BY DEFAULT" };
            let _ = write!(out, " GENERATED {always} AS IDENTITY");
            if let Some(sequence) = identity {
                // Named, because the server names it `<table>_<column>_seq` otherwise, and a
                // renamed table or column kept its sequence's old name, which a dump's `setval`
                // and anything else that names the sequence still use.
                let mut options = vec![format!(
                    "SEQUENCE NAME {}",
                    qualified(&sequence.schema, &sequence.name)
                )];
                options.extend(sequence.options());
                let _ = write!(out, " ({})", options.join(" "));
            }
        }
        (_, kind @ ("s" | "v")) => {
            let stored = if kind == "s" { "STORED" } else { "VIRTUAL" };
            let _ = write!(
                out,
                " GENERATED ALWAYS AS ({}) {stored}",
                column.expression.as_deref().unwrap_or_default()
            );
        }
        _ => {
            if let Some(default) = &column.expression {
                let _ = write!(out, " DEFAULT {default}");
            }
        }
    }
    out
}

// --- Constraints, indexes, triggers ---

struct Constraint {
    name: String,
    /// `ALTER TABLE … ADD` rather than in the `CREATE TABLE`: foreign keys, and constraints the
    /// server has not checked against the rows (`NOT VALID`, which `CREATE TABLE` cannot say).
    later: bool,
    definition: String,
}

/// The table's own constraints, not the ones it has from a parent table or partitioned table.
async fn constraints(c: &Client, oid: u32) -> Result<Vec<Constraint>> {
    c.query(
        "SELECT con.conname::text, con.contype = 'f' OR NOT con.convalidated, \
         pg_get_constraintdef(con.oid, true) \
         FROM pg_constraint con \
         WHERE con.conrelid = $1 AND con.contype IN ('p', 'u', 'x', 'c', 'f') \
         AND con.conislocal AND con.conparentid = 0 \
         ORDER BY CASE con.contype WHEN 'p' THEN 0 WHEN 'u' THEN 1 WHEN 'x' THEN 2 \
                  WHEN 'c' THEN 3 ELSE 4 END, con.conname",
        &[&oid],
    )
    .await
    .map_err(pg_error)?
    .iter()
    .map(|row| {
        Ok(Constraint {
            name: get(row, 0)?,
            later: get(row, 1)?,
            definition: get(row, 2)?,
        })
    })
    .collect()
}

/// The `CREATE INDEX` of the indexes no constraint makes and no parent index brings along, and
/// their comments.
async fn indexes(c: &Client, header: &Header, schema: &str) -> Result<(Vec<String>, Vec<String>)> {
    let rows = c
        .query(
            "SELECT pg_get_indexdef(i.indexrelid), ic.relname::text, \
             obj_description(i.indexrelid, 'pg_class') \
             FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid \
             WHERE i.indrelid = $1 AND i.indisvalid \
             AND NOT EXISTS (SELECT 1 FROM pg_constraint k \
                             WHERE k.conindid = i.indexrelid AND k.contype IN ('p', 'u', 'x')) \
             AND NOT EXISTS (SELECT 1 FROM pg_inherits h WHERE h.inhrelid = i.indexrelid) \
             ORDER BY ic.relname",
            &[&header.oid],
        )
        .await
        .map_err(pg_error)?;
    let (mut defs, mut comments) = (Vec::new(), Vec::new());
    for row in &rows {
        defs.push(index_definition(
            &get::<String>(row, 0)?,
            header.kind == "p",
        ));
        if let Some(comment) = get::<Option<String>>(row, 2)? {
            comments.push(format!(
                "COMMENT ON INDEX {} IS {}",
                qualified(schema, &get::<String>(row, 1)?),
                literal(&comment)
            ));
        }
    }
    Ok((defs, comments))
}

/// A partitioned table's index is printed `ON ONLY`, which makes an invalid index until every
/// partition's one is attached; without it the server creates and attaches them itself.
fn index_definition(definition: &str, partitioned: bool) -> String {
    if partitioned {
        definition.replacen(" ON ONLY ", " ON ", 1)
    } else {
        definition.to_owned()
    }
}

async fn triggers(c: &Client, oid: u32, table: &str) -> Result<Vec<String>> {
    let rows = c
        .query(
            "SELECT pg_get_triggerdef(t.oid, true), t.tgname::text, t.tgenabled::text \
             FROM pg_trigger t \
             WHERE t.tgrelid = $1 AND NOT t.tgisinternal AND t.tgparentid = 0 \
             ORDER BY t.tgname",
            &[&oid],
        )
        .await
        .map_err(pg_error)?;
    let mut out: Vec<String> = Vec::new();
    let mut switches = Vec::new();
    for row in &rows {
        out.push(get(row, 0)?);
        let how = match get::<String>(row, 2)?.as_str() {
            "D" => "DISABLE",
            "R" => "ENABLE REPLICA",
            "A" => "ENABLE ALWAYS",
            _ => continue,
        };
        switches.push(format!(
            "ALTER TABLE {table} {how} TRIGGER {}",
            quote_ident(&get::<String>(row, 1)?)
        ));
    }
    out.extend(switches);
    Ok(out)
}

fn comments(header: &Header, qualified_name: &str, columns: &[Column]) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(comment) = &header.comment {
        out.push(format!(
            "COMMENT ON {} {qualified_name} IS {}",
            header.noun(),
            literal(comment)
        ));
    }
    for column in columns {
        if let Some(comment) = &column.comment {
            out.push(format!(
                "COMMENT ON COLUMN {qualified_name}.{} IS {}",
                quote_ident(&column.name),
                literal(comment)
            ));
        }
    }
    out
}

// --- Tables ---

async fn build_table(c: &Client, schema: &str, table: &str) -> Result<TableDdl> {
    let header = header(c, schema, table, &["r", "p", "f"]).await?;
    let name = qualified(schema, table);
    let columns = columns(c, header.oid).await?;
    let sequences = sequences(c, header.oid).await?;
    let constraints = constraints(c, header.oid).await?;
    let (indexes, index_comments) = indexes(c, &header, schema).await?;

    let partition = header.bound.is_some();
    let inherits = !partition && !header.parents.is_empty();
    // The lines of the table's parentheses: its columns (a partition has its parent's), and the
    // constraints that are not added later.
    let mut lines: Vec<String> = columns
        .iter()
        .filter(|col| !partition && (!inherits || col.local))
        .map(|col| {
            let identity = sequences
                .iter()
                .find(|s| s.identity && s.column == col.number);
            column_definition(col, identity)
        })
        .collect();
    let mut foreign_keys = Vec::new();
    for constraint in &constraints {
        if constraint.later {
            foreign_keys.push(format!(
                "ALTER TABLE {name} ADD CONSTRAINT {} {}",
                quote_ident(&constraint.name),
                constraint.definition
            ));
        } else {
            lines.push(format!(
                "CONSTRAINT {} {}",
                quote_ident(&constraint.name),
                constraint.definition
            ));
        }
    }

    let mut create = format!(
        "CREATE {}TABLE {name}",
        match (header.kind.as_str(), header.unlogged) {
            ("f", _) => "FOREIGN ",
            (_, true) => "UNLOGGED ",
            _ => "",
        }
    );
    if let (true, Some(parent)) = (partition, header.parents.first()) {
        let _ = write!(create, " PARTITION OF {parent}");
    }
    if !(partition && lines.is_empty()) {
        let _ = write!(create, " (\n    {}\n)", lines.join(",\n    "));
    }
    if let Some(bound) = &header.bound {
        let _ = write!(create, " {bound}");
    }
    if inherits {
        let _ = write!(create, " INHERITS ({})", header.parents.join(", "));
    }
    if let Some(key) = &header.partition_key {
        let _ = write!(create, " PARTITION BY {key}");
    }
    if header.kind == "f" {
        create.push_str(&foreign_server(c, header.oid).await?);
    } else if !header.options.is_empty() {
        let _ = write!(create, " WITH ({})", header.options.join(", "));
    }

    let mut owned_by = Vec::new();
    let mut owned = Vec::new();
    for sequence in sequences.iter().filter(|s| !s.identity) {
        let Some(column) = columns.iter().find(|col| col.number == sequence.column) else {
            continue;
        };
        owned.push(sequence.create());
        owned_by.push(format!(
            "ALTER SEQUENCE {} OWNED BY {name}.{}",
            qualified(&sequence.schema, &sequence.name),
            quote_ident(&column.name)
        ));
    }

    let mut comments = comments(&header, &name, &columns);
    comments.extend(index_comments);
    Ok(TableDdl {
        sequences: owned,
        create,
        owned_by,
        foreign_keys,
        indexes,
        triggers: triggers(c, header.oid, &name).await?,
        comments,
    })
}

/// ` SERVER name OPTIONS (key 'value', …)` of a foreign table.
async fn foreign_server(c: &Client, oid: u32) -> Result<String> {
    let row = c
        .query_one(
            "SELECT s.srvname::text, ft.ftoptions \
             FROM pg_foreign_table ft JOIN pg_foreign_server s ON s.oid = ft.ftserver \
             WHERE ft.ftrelid = $1",
            &[&oid],
        )
        .await
        .map_err(pg_error)?;
    let mut out = format!(" SERVER {}", quote_ident(&get::<String>(&row, 0)?));
    let options = get::<Option<Vec<String>>>(&row, 1)?.unwrap_or_default();
    if !options.is_empty() {
        let list: Vec<String> = options
            .iter()
            .map(|o| {
                let (key, value) = o.split_once('=').unwrap_or((o, ""));
                format!("{} {}", quote_ident(key), literal(value))
            })
            .collect();
        let _ = write!(out, " OPTIONS ({})", list.join(", "));
    }
    Ok(out)
}

// --- Views ---

async fn build_view(c: &Client, schema: &str, name: &str) -> Result<String> {
    let header = header(c, schema, name, &["v", "m"]).await?;
    let definition: String = get(
        &c.query_one("SELECT pg_get_viewdef($1::oid, true)", &[&header.oid])
            .await
            .map_err(pg_error)?,
        0,
    )?;
    let matview = header.kind == "m";
    let mut out = format!(
        "CREATE {}VIEW {}",
        if matview { "MATERIALIZED " } else { "" },
        qualified(schema, name)
    );
    if !header.options.is_empty() {
        let _ = write!(out, " WITH ({})", header.options.join(", "));
    }
    let _ = write!(
        out,
        " AS\n{}",
        definition.trim().trim_end_matches(';').trim_end()
    );
    if matview {
        out.push_str("\nWITH NO DATA");
    }
    Ok(out)
}

async fn build_extras(c: &Client, schema: &str, name: &str) -> Result<Vec<String>> {
    let header = header(c, schema, name, &["v", "m"]).await?;
    let columns = columns(c, header.oid).await?;
    let (mut out, index_comments) = indexes(c, &header, schema).await?;
    out.extend(comments(&header, &qualified(schema, name), &columns));
    out.extend(index_comments);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sequence(data_type: &str, start: i64, increment: i64, min: i64, max: i64) -> Sequence {
        Sequence {
            column: 1,
            identity: false,
            schema: "s".into(),
            name: "t_id_seq".into(),
            data_type: data_type.into(),
            start,
            increment,
            max,
            min,
            cache: 1,
            cycle: false,
        }
    }

    #[test]
    fn a_sequence_names_only_what_differs_from_the_defaults() {
        let plain = sequence("integer", 1, 1, 1, i64::from(i32::MAX));
        assert!(plain.options().is_empty());
        assert_eq!(
            plain.create(),
            r#"CREATE SEQUENCE "s"."t_id_seq" AS integer"#
        );
        // bigint is what `CREATE SEQUENCE` makes without a type.
        assert_eq!(
            sequence("bigint", 1, 1, 1, i64::MAX).create(),
            r#"CREATE SEQUENCE "s"."t_id_seq""#
        );
        let custom = Sequence {
            cache: 20,
            cycle: true,
            ..sequence("bigint", 10, 5, 1, i64::MAX)
        };
        assert_eq!(
            custom.options(),
            ["INCREMENT BY 5", "START WITH 10", "CACHE 20", "CYCLE"]
        );
        // Going down: the defaults are the type's minimum to -1, starting at the top.
        let down = sequence("smallint", -1, -1, i64::from(i16::MIN), -1);
        assert!(down.options().len() == 1 && down.options()[0] == "INCREMENT BY -1");
        let bounded = sequence("integer", 5, 1, 5, 9);
        assert_eq!(bounded.options(), ["MINVALUE 5", "MAXVALUE 9"]);
    }

    fn column(name: &str) -> Column {
        Column {
            number: 1,
            name: name.into(),
            data_type: "integer".into(),
            not_null: true,
            identity: String::new(),
            generated: String::new(),
            expression: None,
            collation: None,
            local: true,
            comment: None,
        }
    }

    #[test]
    fn column_definitions_cover_defaults_identity_generated_and_collation() {
        assert_eq!(
            column_definition(&column("a b"), None),
            r#""a b" integer NOT NULL"#
        );
        let with_default = Column {
            not_null: false,
            expression: Some("nextval('s.t_id_seq'::regclass)".into()),
            ..column("id")
        };
        assert_eq!(
            column_definition(&with_default, None),
            r#""id" integer DEFAULT nextval('s.t_id_seq'::regclass)"#
        );
        let identity = Column {
            identity: "a".into(),
            ..column("id")
        };
        let options = sequence("integer", 100, 5, 1, i64::from(i32::MAX));
        assert_eq!(
            column_definition(&identity, Some(&options)),
            r#""id" integer NOT NULL GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME "s"."t_id_seq" INCREMENT BY 5 START WITH 100)"#
        );
        // The parentheses stay when no option differs from the defaults: the name is in them.
        let by_default = Column {
            identity: "d".into(),
            ..column("id")
        };
        let plain = sequence("integer", 1, 1, 1, i64::from(i32::MAX));
        assert_eq!(
            column_definition(&by_default, Some(&plain)),
            r#""id" integer NOT NULL GENERATED BY DEFAULT AS IDENTITY (SEQUENCE NAME "s"."t_id_seq")"#
        );
        let generated = Column {
            generated: "s".into(),
            expression: Some("(id * 2)".into()),
            collation: Some(r#"pg_catalog."C""#.into()),
            ..column("twice")
        };
        assert_eq!(
            column_definition(&generated, None),
            r#""twice" integer COLLATE pg_catalog."C" NOT NULL GENERATED ALWAYS AS ((id * 2)) STORED"#
        );
    }

    #[test]
    fn literals_and_partitioned_indexes_are_written_for_replay() {
        assert_eq!(literal("it's"), "'it''s'");
        assert_eq!(literal(r"a\b"), r"E'a\\b'");
        let def = "CREATE INDEX i ON ONLY s.t USING btree (d)";
        assert_eq!(
            index_definition(def, true),
            "CREATE INDEX i ON s.t USING btree (d)"
        );
        assert_eq!(index_definition(def, false), def);
    }

    #[test]
    fn a_script_ends_each_statement_and_separates_them() {
        let ddl = TableDdl {
            sequences: vec!["CREATE SEQUENCE a".into()],
            create: "CREATE TABLE t ()".into(),
            owned_by: vec!["ALTER SEQUENCE a OWNED BY t.id".into()],
            foreign_keys: vec!["ALTER TABLE t ADD CONSTRAINT f".into()],
            indexes: vec!["CREATE INDEX i".into()],
            triggers: vec![],
            comments: vec!["COMMENT ON TABLE t IS 'x'".into()],
        };
        assert_eq!(
            ddl.script(),
            "CREATE SEQUENCE a;\n\nCREATE TABLE t ();\n\nALTER SEQUENCE a OWNED BY t.id;\n\n\
             CREATE INDEX i;\n\nALTER TABLE t ADD CONSTRAINT f;\n\nCOMMENT ON TABLE t IS 'x';\n"
        );
    }
}
