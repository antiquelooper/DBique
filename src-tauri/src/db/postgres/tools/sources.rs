//! Where each result column comes from (database, schema, table, column), and the keys of those
//! tables: what the grid menu and result editing build on.

use std::collections::HashMap;

use tokio_postgres::types::{Kind, Type};
use tokio_postgres::{Client, Column};

use crate::db::mysql::ColumnKind;
use crate::db::mysql::ColumnSource;
use crate::db::mysql::tools::{ForeignKeyRef, Referrer, TableKeys};
use crate::db::postgres::{pg_error, text};
use crate::error::{AppError, Result};

/// How a column's cells are written back into SQL, by its type (a domain by its base type):
/// numbers bare, `bytea` (shown as `0x…`) as hex, the rest quoted.
pub fn column_kind(ty: &Type) -> ColumnKind {
    if let Kind::Domain(base) = ty.kind() {
        return column_kind(base);
    }
    match *ty {
        Type::INT2
        | Type::INT4
        | Type::INT8
        | Type::FLOAT4
        | Type::FLOAT8
        | Type::NUMERIC
        | Type::OID => ColumnKind::Number,
        Type::BYTEA => ColumnKind::Binary,
        _ => ColumnKind::Text,
    }
}

/// Schema, table and column of a table column by its table OID and column number.
const ORIGINS: &str = "SELECT o.oid, o.attnum, n.nspname::text, c.relname::text, a.attname::text \
     FROM unnest($1::oid[], $2::int2[]) AS o(oid, attnum) \
     JOIN pg_catalog.pg_attribute a ON a.attrelid = o.oid AND a.attnum = o.attnum \
       AND NOT a.attisdropped \
     JOIN pg_catalog.pg_class c ON c.oid = o.oid \
     JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace";

/// The base column of each of `columns`, or `None` when none can be told. The server reports a
/// column's table OID and number only for plain column references (also through views,
/// subqueries and CTEs, which name the view); an expression has none and stays computed. One
/// catalog query resolves them all. PostgreSQL does not say which use of a table a column is
/// (`alias` stays empty), so editing also checks the statement's shape.
pub async fn column_sources(
    c: &Client,
    database: &str,
    columns: &[Column],
) -> Option<Vec<ColumnSource>> {
    if columns.is_empty() {
        return None;
    }
    let origin = |col: &Column| col.table_oid().zip(col.column_id());
    let (oids, numbers): (Vec<u32>, Vec<i16>) = columns.iter().filter_map(origin).unzip();
    let mut found: HashMap<(u32, i16), [String; 3]> = HashMap::new();
    if !oids.is_empty() {
        for row in c.query(ORIGINS, &[&oids, &numbers]).await.ok()? {
            let key = (row.try_get(0).ok()?, row.try_get(1).ok()?);
            found.insert(
                key,
                [
                    row.try_get(2).ok()?,
                    row.try_get(3).ok()?,
                    row.try_get(4).ok()?,
                ],
            );
        }
    }
    Some(
        columns
            .iter()
            .map(|col| {
                let base = origin(col).and_then(|key| found.get(&key));
                ColumnSource {
                    db: base.map(|_| database.to_owned()),
                    schema: base.map(|[schema, ..]| schema.clone()),
                    table: base.map(|[_, table, _]| table.clone()),
                    alias: None,
                    column: base.map(|[.., column]| column.clone()),
                    kind: column_kind(col.type_()),
                }
            })
            .collect(),
    )
}

/// The columns that identify a row: the primary key, else the smallest unique index whose columns
/// are all `NOT NULL` (plain columns, no `WHERE`, no expression). Empty for a view or a table
/// without one.
pub async fn row_key(c: &Client, schema: &str, table: &str) -> Result<Vec<String>> {
    const KEY: &str = "SELECT array_agg(a.attname::text ORDER BY k.ord) \
         FROM pg_catalog.pg_index i \
         JOIN pg_catalog.pg_class c ON c.oid = i.indrelid \
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         CROSS JOIN LATERAL unnest(i.indkey::int2[]) WITH ORDINALITY AS k(attnum, ord) \
         JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum = k.attnum \
         WHERE n.nspname = $1::text AND c.relname = $2::text \
           AND i.indisunique AND i.indisvalid AND i.indpred IS NULL \
           AND 0 <> ALL (i.indkey::int2[]) AND k.ord <= i.indnkeyatts \
         GROUP BY i.indexrelid, i.indisprimary \
         HAVING bool_and(a.attnotnull) \
         ORDER BY i.indisprimary DESC, count(*), i.indexrelid \
         LIMIT 1";
    let row = c
        .query_opt(KEY, &[&schema, &table])
        .await
        .map_err(pg_error)?;
    Ok(match row {
        Some(row) => row.try_get(0).map_err(AppError::internal)?,
        None => Vec::new(),
    })
}

/// A foreign key's `ON UPDATE`/`ON DELETE` action as SQL words.
const ACTION: &str = "CASE {c} WHEN 'a' THEN 'NO ACTION' WHEN 'r' THEN 'RESTRICT' \
     WHEN 'c' THEN 'CASCADE' WHEN 'n' THEN 'SET NULL' ELSE 'SET DEFAULT' END";

/// Foreign keys of a table (`own`) or pointing at it. Columns come in key order.
fn foreign_keys_sql(own: bool) -> String {
    let columns = |keys: &str, rel: &str| {
        format!(
            "(SELECT array_agg(a.attname::text ORDER BY k.ord) \
             FROM unnest(con.{keys}) WITH ORDINALITY AS k(attnum, ord) \
             JOIN pg_catalog.pg_attribute a ON a.attrelid = con.{rel} AND a.attnum = k.attnum)"
        )
    };
    // `c` is the table the question is about, `o` the other side of the key.
    let (c, o, filter) = if own {
        ("conrelid", "confrelid", "")
    } else {
        // A partitioned table's partitions carry clones of its keys; only the original counts.
        ("confrelid", "conrelid", " AND con.conparentid = 0")
    };
    let (mine, theirs) = if own {
        (
            columns("conkey", "conrelid"),
            columns("confkey", "confrelid"),
        )
    } else {
        (
            columns("confkey", "confrelid"),
            columns("conkey", "conrelid"),
        )
    };
    format!(
        "SELECT con.conname::text, on_.nspname::text, oc.relname::text, {mine}, {theirs}, \
         {}, {} \
         FROM pg_catalog.pg_constraint con \
         JOIN pg_catalog.pg_class c ON c.oid = con.{c} \
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_catalog.pg_class oc ON oc.oid = con.{o} \
         JOIN pg_catalog.pg_namespace on_ ON on_.oid = oc.relnamespace \
         WHERE con.contype = 'f' AND n.nspname = $1::text AND c.relname = $2::text{filter} \
         ORDER BY on_.nspname, oc.relname, con.conname",
        ACTION.replace("{c}", "con.confupdtype"),
        ACTION.replace("{c}", "con.confdeltype"),
    )
}

type KeyRow = (
    String,
    String,
    String,
    Vec<String>,
    Vec<String>,
    String,
    String,
);

async fn key_rows(c: &Client, own: bool, schema: &str, table: &str) -> Result<Vec<KeyRow>> {
    c.query(&foreign_keys_sql(own), &[&schema, &table])
        .await
        .map_err(pg_error)?
        .iter()
        .map(|row| {
            Ok((
                text(row, 0)?,
                text(row, 1)?,
                text(row, 2)?,
                row.try_get(3).map_err(AppError::internal)?,
                row.try_get(4).map_err(AppError::internal)?,
                text(row, 5)?,
                text(row, 6)?,
            ))
        })
        .collect()
}

/// What the grid menu needs to follow keys from a cell: the row key (`primary_key`: the primary
/// key, else a unique not-null one) and both directions of foreign keys.
pub async fn table_keys(c: &Client, schema: &str, table: &str) -> Result<TableKeys> {
    let foreign_keys = key_rows(c, true, schema, table)
        .await?
        .into_iter()
        .map(
            |(name, ref_schema, ref_table, columns, ref_columns, on_update, on_delete)| {
                ForeignKeyRef {
                    name,
                    columns,
                    ref_schema,
                    ref_table,
                    ref_columns,
                    on_update,
                    on_delete,
                }
            },
        )
        .collect();
    // Seen from the referenced table: `columns` are the referencing table's, as `Referrer` says.
    let referenced_by = key_rows(c, false, schema, table)
        .await?
        .into_iter()
        .map(
            |(name, schema, table, ref_columns, columns, on_update, on_delete)| Referrer {
                name,
                schema,
                table,
                columns,
                ref_columns,
                on_update,
                on_delete,
            },
        )
        .collect();
    Ok(TableKeys {
        primary_key: row_key(c, schema, table).await?,
        foreign_keys,
        referenced_by,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_are_written_back_by_their_type() {
        assert_eq!(column_kind(&Type::INT8), ColumnKind::Number);
        assert_eq!(column_kind(&Type::NUMERIC), ColumnKind::Number);
        assert_eq!(column_kind(&Type::BYTEA), ColumnKind::Binary);
        for ty in [
            Type::TEXT,
            Type::BOOL,
            Type::JSONB,
            Type::TIMESTAMPTZ,
            Type::INT4_ARRAY,
        ] {
            assert_eq!(column_kind(&ty), ColumnKind::Text, "{ty}");
        }
    }
}
