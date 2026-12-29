//! Table and column names for editor completion. Names and types only; no row
//! data is read.

use mysql_async::Pool;
use mysql_async::prelude::*;
use serde::Serialize;

use super::get_conn;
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
    /// PostgreSQL: the table's schema.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    pub name: String,
    /// `table` or `view`; MariaDB also `sequence`.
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
    let mut names = Collect::default();
    while let Some(row) = result.next().await.map_err(AppError::query)? {
        let (table, kind, column, column_type): (String, String, Option<String>, Option<String>) =
            mysql_async::from_row_opt(row).map_err(AppError::query)?;
        let kind = match kind.as_str() {
            "VIEW" => "view",
            "SEQUENCE" => "sequence",
            _ => "table",
        };
        let column = column
            .zip(column_type)
            .map(|(name, column_type)| ColumnName { name, column_type });
        if !names.push(None, table, kind, column) {
            break;
        }
    }
    Ok(names.finish())
}

/// `SchemaNames` from rows ordered by table, one per column (or one without a column for a table
/// that has none), up to the caps.
#[derive(Default)]
pub(crate) struct Collect {
    tables: Vec<TableNames>,
    columns: usize,
    truncated: bool,
}

impl Collect {
    /// `false` once a cap is reached: the rest is left out.
    pub(crate) fn push(
        &mut self,
        schema: Option<String>,
        table: String,
        kind: &'static str,
        column: Option<ColumnName>,
    ) -> bool {
        if self
            .tables
            .last()
            .is_none_or(|t| t.name != table || t.schema != schema)
        {
            if self.tables.len() == MAX_TABLES {
                self.truncated = true;
                return false;
            }
            self.tables.push(TableNames {
                schema,
                name: table,
                kind,
                columns: Vec::new(),
            });
        }
        if let (Some(column), Some(last)) = (column, self.tables.last_mut()) {
            if self.columns == MAX_COLUMNS {
                self.truncated = true;
                return false;
            }
            self.columns += 1;
            last.columns.push(column);
        }
        true
    }

    pub(crate) fn finish(self) -> SchemaNames {
        SchemaNames {
            tables: self.tables,
            truncated: self.truncated,
        }
    }
}
