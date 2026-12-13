//! A table's rows as multi-row `INSERT`s (no `COPY … FROM STDIN`: the dump is plain SQL that any
//! client runs). Rows are read in the text protocol, so every type prints as the server prints it
//! and reads back the same; only numbers go in bare, the rest as strings the server converts to
//! the column's type.

use std::pin::pin;

use futures_util::StreamExt;
use tokio::fs::File;
use tokio::io::{AsyncWriteExt, BufWriter};
use tokio_postgres::types::{Kind, Type};
use tokio_postgres::{Client, SimpleQueryMessage};

use crate::db::mysql::exec::Job;
use crate::db::postgres::{get, pg_error, qualified, quote_ident};
use crate::error::{AppError, Result};

/// One multi-row INSERT is closed once it reaches about this many bytes.
const INSERT_TARGET: usize = 1 << 20;

pub(super) fn write_error(e: std::io::Error) -> AppError {
    AppError::Internal(format!("Cannot write the file: {e}"))
}

pub(super) async fn put(w: &mut BufWriter<File>, data: impl AsRef<[u8]>) -> Result<()> {
    w.write_all(data.as_ref()).await.map_err(write_error)
}

/// Whether a column prints as a number (a domain over one too).
fn is_number(ty: &Type) -> bool {
    match ty.kind() {
        Kind::Domain(base) => is_number(base),
        _ => matches!(
            *ty,
            Type::INT2
                | Type::INT4
                | Type::INT8
                | Type::OID
                | Type::FLOAT4
                | Type::FLOAT8
                | Type::NUMERIC
        ),
    }
}

/// Appends a cell as a SQL literal. `NaN` and `Infinity` are not numbers to the parser, and
/// everything else is a string (`standard_conforming_strings` is on in the file's header, so a
/// backslash is only a backslash).
fn push_literal(out: &mut String, text: Option<&str>, number: bool) {
    match text {
        None => out.push_str("NULL"),
        Some(text)
            if number
                && !text.is_empty()
                && text.bytes().all(|b| {
                    b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E')
                }) =>
        {
            out.push_str(text);
        }
        Some(text) => {
            out.push('\'');
            out.push_str(&text.replace('\'', "''"));
            out.push('\'');
        }
    }
}

/// The columns an INSERT can set: not the generated ones.
async fn columns(c: &Client, schema: &str, table: &str) -> Result<Vec<String>> {
    let rows = c
        .query(
            "SELECT a.attname FROM pg_attribute a \
             WHERE a.attrelid = $1::text::regclass AND a.attnum > 0 \
               AND NOT a.attisdropped AND a.attgenerated = '' ORDER BY a.attnum",
            &[&qualified(schema, table)],
        )
        .await
        .map_err(pg_error)?;
    rows.iter().map(|row| get(row, 0)).collect()
}

/// (column, referenced column) pairs of the table's foreign key to itself, when it has exactly
/// one: more than one cannot be satisfied by one order.
async fn self_reference(c: &Client, target: &str) -> Result<Vec<(String, String)>> {
    let rows = c
        .query(
            "SELECT k.oid::bigint, a.attname, p.attname FROM pg_constraint k \
             CROSS JOIN LATERAL unnest(k.conkey, k.confkey) WITH ORDINALITY AS u(child, parent, n) \
             JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = u.child \
             JOIN pg_attribute p ON p.attrelid = k.confrelid AND p.attnum = u.parent \
             WHERE k.contype = 'f' AND k.conrelid = $1::text::regclass \
               AND k.confrelid = k.conrelid ORDER BY k.oid, u.n",
            &[&target],
        )
        .await
        .map_err(pg_error)?;
    let mut keys = Vec::new();
    let mut ids = Vec::new();
    for row in &rows {
        let id: i64 = get(row, 0)?;
        if !ids.contains(&id) {
            ids.push(id);
        }
        keys.push((get(row, 1)?, get(row, 2)?));
    }
    Ok(if ids.len() == 1 { keys } else { Vec::new() })
}

/// The query for a table's rows. With `refs` (the columns of a foreign key to the table itself)
/// a row comes after the row it refers to: rows are numbered by how many references lead from a
/// row that refers to nothing (or to itself), and a row no chain leads to (a cycle) comes last.
/// An `INSERT` is checked as a whole, so this only decides which of the batches a row falls in.
fn rows_select(target: &str, list: &[String], refs: &[(String, String)]) -> String {
    let cols = |alias: &str| -> String {
        list.iter()
            .map(|name| format!("{alias}.{name}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if refs.is_empty() {
        return format!("SELECT {} FROM ONLY {target} t", cols("t"));
    }
    let col = |alias: &str, name: &str| format!("{alias}.{}", quote_ident(name));
    let join = |parts: Vec<String>, with: &str| parts.join(with);
    let null = join(
        refs.iter()
            .map(|(child, _)| format!("{} IS NULL", col("r", child)))
            .collect(),
        " OR ",
    );
    let itself = join(
        refs.iter()
            .map(|(child, parent)| format!("{} = {}", col("r", child), col("r", parent)))
            .collect(),
        " AND ",
    );
    let keys = |alias: &str| {
        join(
            refs.iter().map(|(_, parent)| col(alias, parent)).collect(),
            ", ",
        )
    };
    let names = join((0..refs.len()).map(|i| format!("k{i}")).collect(), ", ");
    let on = join(
        refs.iter()
            .enumerate()
            .map(|(i, (child, _))| format!("{} = w.k{i}", col("c", child)))
            .collect(),
        " AND ",
    );
    format!(
        "WITH RECURSIVE walk(row_id, depth, {names}) AS (\
           SELECT r.ctid, 0, {} FROM ONLY {target} r WHERE ({null}) OR ({itself}) \
           UNION ALL \
           SELECT c.ctid, w.depth + 1, {} FROM ONLY {target} c JOIN walk w ON {on} \
           WHERE c.ctid <> w.row_id) \
         SELECT {} FROM ONLY {target} t LEFT JOIN walk w ON w.row_id = t.ctid \
         ORDER BY w.depth NULLS LAST",
        keys("r"),
        keys("c"),
        cols("t")
    )
}

/// The rows of one table (not of its partitions or children) as INSERTs, streamed; returns the
/// row count. `overriding` writes identity columns' values as they are. `parent_first` puts the
/// rows a self-referencing table's foreign key leads to before the rows that lead to them, for a
/// file that loads into tables whose keys exist already.
pub(super) async fn dump_rows(
    c: &Client,
    schema: &str,
    table: &str,
    overriding: bool,
    parent_first: bool,
    w: &mut BufWriter<File>,
    job: &Job,
) -> Result<u64> {
    let names = columns(c, schema, table).await?;
    let target = qualified(schema, table);
    let list: Vec<String> = names.iter().map(|name| quote_ident(name)).collect();
    let refs = if parent_first {
        self_reference(c, &target).await?
    } else {
        Vec::new()
    };
    let select = rows_select(&target, &list, &refs);
    let numbers: Vec<bool> = c
        .prepare(&select)
        .await
        .map_err(pg_error)?
        .columns()
        .iter()
        .map(|col| is_number(col.type_()))
        .collect();
    let head = format!(
        "INSERT INTO {target} ({}){} VALUES\n",
        list.join(", "),
        if overriding {
            " OVERRIDING SYSTEM VALUE"
        } else {
            ""
        }
    );
    let mut stream = pin!(c.simple_query_raw(&select).await.map_err(pg_error)?);
    let mut rows = 0;
    // Bytes in the INSERT being written; 0 means none is open.
    let mut open = 0;
    let mut line = String::new();
    while let Some(message) = stream.next().await {
        let SimpleQueryMessage::Row(row) = message.map_err(pg_error)? else {
            continue;
        };
        job.check()?;
        line.clear();
        if names.is_empty() {
            // A table with no columns holds only empty rows.
            line.push_str(&format!("INSERT INTO {target} DEFAULT VALUES;\n"));
        } else {
            line.push_str(if open == 0 { &head } else { ",\n" });
            line.push('(');
            for (i, number) in numbers.iter().enumerate() {
                if i > 0 {
                    line.push_str(", ");
                }
                push_literal(&mut line, row.try_get(i).map_err(pg_error)?, *number);
            }
            line.push(')');
            open += line.len();
            if open >= INSERT_TARGET {
                line.push_str(";\n");
                open = 0;
            }
        }
        rows += 1;
        put(w, &line).await?;
    }
    if open > 0 {
        put(w, ";\n").await?;
    }
    put(w, "\n").await?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn literal(text: Option<&str>, number: bool) -> String {
        let mut out = String::new();
        push_literal(&mut out, text, number);
        out
    }

    #[test]
    fn numbers_go_in_bare_and_everything_else_is_a_string() {
        assert_eq!(literal(Some("42"), true), "42");
        assert_eq!(literal(Some("-1.5e+20"), true), "-1.5e+20");
        assert_eq!(literal(Some("42"), false), "'42'");
        assert_eq!(literal(None, true), "NULL");
        assert_eq!(literal(None, false), "NULL");
    }

    #[test]
    fn what_the_parser_reads_as_a_name_is_quoted_even_in_a_number_column() {
        assert_eq!(literal(Some("NaN"), true), "'NaN'");
        assert_eq!(literal(Some("-Infinity"), true), "'-Infinity'");
        assert_eq!(literal(Some(""), true), "''");
    }

    #[test]
    fn quotes_double_and_backslashes_stay() {
        assert_eq!(literal(Some("it's"), false), "'it''s'");
        assert_eq!(literal(Some("a\\b\nc"), false), "'a\\b\nc'");
        assert_eq!(literal(Some("\\x00ff"), false), "'\\x00ff'");
        assert_eq!(literal(Some("한글 😀"), false), "'한글 😀'");
    }

    #[test]
    fn a_self_referencing_table_is_read_parent_first() {
        let list = [quote_ident("id"), quote_ident("up")];
        assert_eq!(
            rows_select("\"s\".\"t\"", &list, &[]),
            "SELECT t.\"id\", t.\"up\" FROM ONLY \"s\".\"t\" t"
        );
        let sql = rows_select("\"s\".\"t\"", &list, &[("up".into(), "id".into())]);
        assert!(
            sql.contains("WHERE (r.\"up\" IS NULL) OR (r.\"up\" = r.\"id\")"),
            "{sql}"
        );
        assert!(sql.contains("JOIN walk w ON c.\"up\" = w.k0"), "{sql}");
        assert!(sql.ends_with("ORDER BY w.depth NULLS LAST"), "{sql}");
        // Two columns: a row that refers to nothing in either is a root.
        let pairs = [("a".into(), "x".into()), ("b".into(), "y".into())];
        let sql = rows_select("\"s\".\"t\"", &list, &pairs);
        assert!(sql.contains("r.\"a\" IS NULL OR r.\"b\" IS NULL"), "{sql}");
        assert!(sql.contains("c.\"a\" = w.k0 AND c.\"b\" = w.k1"), "{sql}");
    }

    #[test]
    fn a_domain_over_a_number_is_a_number() {
        assert!(is_number(&Type::INT8));
        assert!(is_number(&Type::NUMERIC));
        assert!(!is_number(&Type::TEXT));
        assert!(!is_number(&Type::BYTEA));
        assert!(!is_number(&Type::BOOL));
    }
}
