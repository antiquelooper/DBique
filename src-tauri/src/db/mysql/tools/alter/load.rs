//! Reading a table's definition from information_schema: one table for the edit panel, or a
//! whole database in a few queries for the schema sync.

use std::collections::HashMap;
use std::fmt::Write;

use mysql_async::{Conn, Params, Pool, Value};

use super::{
    ColumnDef, ColumnDefault, Generated, IndexColumn, IndexDef, IndexKind, TableDef, TableOptions,
    base_of, invalid, is_time_fn, refuse_system, unescape_catalog,
};
use crate::db::mysql::tools::fresh_stats;
use crate::db::mysql::tools::sync::unqualify;
use crate::db::mysql::{MariaDefault, exec_row, exec_rows, get_conn, is_mariadb, mariadb_default};
use crate::error::{AppError, Result};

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
        check: None,
    }
}

/// (name, type, engine, collation, comment, next AUTO_INCREMENT) of a table.
type TableRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    Option<u64>,
);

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
pub(in crate::db::mysql::tools) fn scope(
    prefix: &str,
    db: &str,
    names: Option<&[String]>,
) -> (String, Params) {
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

/// One table's definition from its catalog rows; `srids` and `checks` are its columns' by name.
#[allow(clippy::too_many_arguments)]
fn assemble(
    db: &str,
    table: &str,
    columns: Vec<ColumnRow>,
    rows: Vec<IndexRow>,
    options: TableOptions,
    mariadb: bool,
    srids: Option<&HashMap<String, u32>>,
    mut checks: HashMap<String, String>,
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
                if let ColumnDefault::Expr(expression) = &mut column.default {
                    *expression = unqualify(expression, db);
                }
                column.srid = srids.and_then(|s| s.get(&column.name)).copied();
                column.check = checks.remove(&column.name);
                column
            })
            .collect(),
        primary_key,
        indexes,
        options,
    })
}

/// Refuses what is no plain table, saying what it is.
fn editable(db: &str, table: &str, table_type: &str) -> Result<()> {
    let what = match table_type {
        "BASE TABLE" => return Ok(()),
        // An ALTER that does not mention the versioning could drop it from a column or lose history.
        "SYSTEM VERSIONED" => "a system-versioned table; change it with ALTER TABLE in a query tab",
        "SEQUENCE" => "a sequence, not a table",
        _ => "a view; only tables can be edited",
    };
    Err(invalid(format!("{db}.{table} is {what}")))
}

/// Reads `db.table` from information_schema.
pub(super) async fn load(c: &mut Conn, db: &str, table: &str) -> Result<TableDef> {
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
    editable(db, table, &kind)?;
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
    let checks = if mariadb {
        column_checks(checks(c, db, Some(&only)).await?)
    } else {
        HashMap::new()
    };
    assemble(
        db,
        table,
        columns,
        rows,
        options,
        mariadb,
        srids.get(table),
        checks.into_values().next().unwrap_or_default(),
    )
}

/// Every base table of `db` (or just those of `names`) with its definition, in name order, read
/// with one query per kind of catalog row instead of three per table. A table whose structure
/// cannot be modeled (a primary key on a prefix, a system-versioned table) comes back as its
/// error, not as a failure of the rest. The flag says whether the server keeps column SRIDs.
pub(in crate::db::mysql::tools) async fn load_many(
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
            "SELECT TABLE_NAME, TABLE_TYPE, ENGINE, TABLE_COLLATION, TABLE_COMMENT, \
             AUTO_INCREMENT FROM information_schema.TABLES \
             WHERE {filter} AND TABLE_TYPE NOT IN ('VIEW', 'SYSTEM VIEW', 'SEQUENCE') \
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
    let mut checks = if mariadb {
        column_checks(checks(c, db, names).await?)
    } else {
        HashMap::new()
    };
    let tables = tables
        .into_iter()
        .map(|(name, kind, engine, collation, comment, auto_increment)| {
            if let Err(e) = editable(db, &name, &kind) {
                return (name, Err(e));
            }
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
                checks.remove(&name).unwrap_or_default(),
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

/// A `CHECK` of a MariaDB table.
pub(in crate::db::mysql::tools) struct CheckRow {
    pub table: String,
    /// The column's name when it is part of a column.
    pub name: String,
    pub expression: String,
    pub of_column: bool,
}

/// MariaDB only: every `CHECK` of the tables in `scope`.
pub(in crate::db::mysql::tools) async fn checks(
    c: &mut Conn,
    db: &str,
    names: Option<&[String]>,
) -> Result<Vec<CheckRow>> {
    let (filter, params) = scope("", db, names);
    let filter = filter.replacen("TABLE_SCHEMA", "CONSTRAINT_SCHEMA", 1);
    let query = |of_column: &str| {
        format!(
            "SELECT TABLE_NAME, CONSTRAINT_NAME, CHECK_CLAUSE, {of_column} \
             FROM information_schema.CHECK_CONSTRAINTS k WHERE {filter} \
             ORDER BY TABLE_NAME, CONSTRAINT_NAME"
        )
    };
    let rows: Vec<(String, String, String, i64)> =
        match exec_rows(c, query("LEVEL = 'Column'"), params.clone()).await {
            Ok(rows) => rows,
            // LEVEL is 10.5.10+. Before it, a column's check is the one with the column's name.
            Err(_) => {
                let named = "EXISTS (SELECT 1 FROM information_schema.COLUMNS n \
                             WHERE n.TABLE_SCHEMA = k.CONSTRAINT_SCHEMA \
                             AND n.TABLE_NAME = k.TABLE_NAME \
                             AND n.COLUMN_NAME = k.CONSTRAINT_NAME)";
                exec_rows(c, query(named), params).await?
            }
        };
    Ok(rows
        .into_iter()
        .map(|(table, name, expression, of_column)| CheckRow {
            table,
            name,
            expression,
            of_column: of_column != 0,
        })
        .collect())
}

/// Table → column → its `CHECK`.
fn column_checks(rows: Vec<CheckRow>) -> HashMap<String, HashMap<String, String>> {
    let mut out: HashMap<String, HashMap<String, String>> = HashMap::new();
    for row in rows.into_iter().filter(|r| r.of_column) {
        out.entry(row.table)
            .or_default()
            .insert(row.name, row.expression);
    }
    out
}

/// The table as it is now.
pub async fn table_def(pool: &Pool, db: &str, table: &str) -> Result<TableDef> {
    let mut c = get_conn(pool).await?;
    fresh_stats(&mut c).await;
    load(&mut c, db, table).await
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
