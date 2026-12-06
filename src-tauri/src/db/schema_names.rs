//! Table and column names for editor completion. Names and types only; no row
//! data is read.

use mysql_async::Pool;
use mysql_async::prelude::*;
use serde::Serialize;

use super::mysql::get_conn;
use crate::error::{AppError, Result};

/// Tables of one database that are listed at most.
pub const MAX_TABLES: usize = 2000;
/// Columns of one database that are listed at most.
pub const MAX_COLUMNS: usize = 50_000;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaNames {
    pub tables: Vec<TableNames>,
    /// The database holds more tables or columns than the caps.
    pub truncated: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableNames {
    pub name: String,
    /// `table` or `view`.
    pub kind: &'static str,
    pub columns: Vec<ColumnName>,
}

#[derive(Debug, Serialize)]
pub struct ColumnName {
    pub name: String,
    /// The declared type, e.g. `varchar(255)`.
    #[serde(rename = "type")]
    pub column_type: String,
}

/// The tables, views and columns of `db`, in one `information_schema` query.
pub async fn mysql(pool: &Pool, db: &str) -> Result<SchemaNames> {
    let mut c = get_conn(pool).await?;
    // One row past the column cap tells that more existed.
    let mut result = c
        .exec_iter(
            format!(
                "SELECT t.TABLE_NAME, t.TABLE_TYPE, c.COLUMN_NAME, c.COLUMN_TYPE \
                 FROM information_schema.TABLES t \
                 LEFT JOIN information_schema.COLUMNS c \
                   ON c.TABLE_SCHEMA = t.TABLE_SCHEMA AND c.TABLE_NAME = t.TABLE_NAME \
                 WHERE t.TABLE_SCHEMA = ? \
                 ORDER BY t.TABLE_NAME, c.ORDINAL_POSITION LIMIT {}",
                MAX_COLUMNS + 1
            ),
            (db,),
        )
        .await
        .map_err(AppError::query)?;
    let mut tables: Vec<TableNames> = Vec::new();
    let mut columns = 0;
    let mut truncated = false;
    while let Some(row) = result.next().await.map_err(AppError::query)? {
        let (table, kind, column, column_type): (String, String, Option<String>, Option<String>) =
            mysql_async::from_row_opt(row).map_err(AppError::query)?;
        if tables.last().is_none_or(|t| t.name != table) {
            if tables.len() == MAX_TABLES {
                truncated = true;
                break;
            }
            tables.push(TableNames {
                name: table,
                kind: if kind == "VIEW" { "view" } else { "table" },
                columns: Vec::new(),
            });
        }
        if let (Some(name), Some(column_type), Some(last)) =
            (column, column_type, tables.last_mut())
        {
            if columns == MAX_COLUMNS {
                truncated = true;
                break;
            }
            columns += 1;
            last.columns.push(ColumnName { name, column_type });
        }
    }
    Ok(SchemaNames { tables, truncated })
}
