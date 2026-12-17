//! Applying the edits of a result grid. `preview_sql` writes the statements for the
//! review dialog (literals, text for the human only); `apply` builds the same statements with `?`
//! placeholders and runs them in one transaction.

use mysql_async::prelude::*;
use mysql_async::{Params, Pool, Transaction, TxOpts, Value as MyValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::sql::{literal, table_ref};
use crate::db::mysql::{ColumnKind, exec_row, get_conn, quote_ident};
use crate::error::{AppError, Result};

/// One cell of a row's primary key, as the result showed it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyValue {
    pub column: String,
    #[serde(default)]
    pub kind: ColumnKind,
    pub value: Value,
}

/// A column's new value.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub column: String,
    #[serde(default)]
    pub kind: ColumnKind,
    /// Text the server converts to the column's type (`0x…` for binary columns); `None` is NULL.
    pub value: Option<String>,
}

/// One row to update or delete, found by the original values of its key.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RowEdit {
    pub key: Vec<KeyValue>,
    /// Delete the row; `set` is ignored then.
    #[serde(default)]
    pub delete: bool,
    #[serde(default)]
    pub set: Vec<Change>,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditReport {
    pub updated: u64,
    pub deleted: u64,
}

/// A binary cell is `0x` and an even number of hex digits.
pub(crate) fn hex_bytes(s: &str) -> Option<Vec<u8>> {
    let hex = s.strip_prefix("0x")?.as_bytes();
    if hex.len() % 2 != 0 {
        return None;
    }
    let digit = |b: u8| {
        char::from(b)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
    };
    hex.chunks(2)
        .map(|pair| Some((digit(pair[0])? << 4) | digit(pair[1])?))
        .collect()
}

/// Refuses what cannot be a sound edit. Rows are numbered from 1 in messages, as the user counts.
pub fn validate(edits: &[RowEdit]) -> Result<()> {
    if edits.is_empty() {
        return Err(AppError::Invalid("There are no changes to apply".into()));
    }
    for (i, row) in edits.iter().enumerate() {
        check_row(row).map_err(|why| AppError::Invalid(format!("Row {}: {why}", i + 1)))?;
    }
    Ok(())
}

fn check_row(row: &RowEdit) -> std::result::Result<(), String> {
    if row.key.is_empty() {
        return Err("it has no key columns".into());
    }
    for k in &row.key {
        if k.value.is_null() {
            return Err(format!("key column {} is NULL", k.column));
        }
        check_cell(&k.column, k.kind, k.value.as_str())?;
    }
    if row.delete {
        return Ok(());
    }
    if row.set.is_empty() {
        return Err("it has nothing to change".into());
    }
    row.set
        .iter()
        .try_for_each(|c| check_cell(&c.column, c.kind, c.value.as_deref()))
}

fn check_cell(
    column: &str,
    kind: ColumnKind,
    text: Option<&str>,
) -> std::result::Result<(), String> {
    if column.is_empty() {
        return Err("a column name is empty".into());
    }
    if kind == ColumnKind::Binary && text.is_some_and(|s| hex_bytes(s).is_none()) {
        return Err(format!(
            "column {column} is binary; write its value as 0x followed by hex digits"
        ));
    }
    Ok(())
}

/// Renders one value of a statement: a literal for the preview, `?` plus a bound value to apply.
type Slot<'a> = &'a mut dyn FnMut(&Value, ColumnKind) -> String;

/// `` WHERE `k1` = … AND `k2` = … `` over the row's original key.
fn where_clause(row: &RowEdit, slot: Slot<'_>) -> String {
    let terms: Vec<String> = row
        .key
        .iter()
        .map(|k| format!("{} = {}", quote_ident(&k.column), slot(&k.value, k.kind)))
        .collect();
    format!(" WHERE {}", terms.join(" AND "))
}

/// The row's `UPDATE` or `DELETE`, without the closing `;`. Deleting wins over editing.
fn statement(db: &str, table: &str, row: &RowEdit, slot: Slot<'_>) -> String {
    let target = table_ref(Some(db), table);
    let head = if row.delete {
        format!("DELETE FROM {target}")
    } else {
        let sets: Vec<String> = row
            .set
            .iter()
            .map(|c| {
                let value = c.value.as_deref().map_or(Value::Null, Value::from);
                format!("{} = {}", quote_ident(&c.column), slot(&value, c.kind))
            })
            .collect();
        format!("UPDATE {target} SET {}", sets.join(", "))
    };
    head + &where_clause(row, slot)
}

/// The statements `apply` runs, one per row, with values written as SQL literals. For the human
/// to read: nothing here is ever executed.
pub fn preview_sql(db: &str, table: &str, edits: &[RowEdit]) -> String {
    edits
        .iter()
        .map(|row| format!("{};", statement(db, table, row, &mut literal)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A cell as a bound parameter: NULL as NULL, binary cells (`0x…`) as bytes, integers exactly,
/// the rest as text the server converts to the column's type. `validate` has refused binary
/// cells that are not hex, so the fallback only keeps this total.
fn param(value: &Value, kind: ColumnKind) -> MyValue {
    let text = |s: &str| MyValue::Bytes(s.as_bytes().to_vec());
    match (value, kind) {
        (Value::Null, _) => MyValue::NULL,
        (Value::Bool(b), _) => MyValue::Int(i64::from(*b)),
        (Value::Number(n), _) => n
            .as_i64()
            .map(MyValue::Int)
            .or_else(|| n.as_u64().map(MyValue::UInt))
            .unwrap_or_else(|| n.as_f64().into()),
        (Value::String(s), ColumnKind::Binary) => {
            hex_bytes(s).map_or_else(|| text(s), MyValue::Bytes)
        }
        // Integers beyond 2^53 arrive as strings; bound as numbers they compare exactly.
        (Value::String(s), ColumnKind::Number) => s
            .parse::<i64>()
            .map(MyValue::Int)
            .or_else(|_| s.parse::<u64>().map(MyValue::UInt))
            .unwrap_or_else(|_| text(s)),
        (Value::String(s), ColumnKind::Text) => text(s),
        (other, _) => text(&other.to_string()),
    }
}

/// A statement with `?` for each value, and the values in order.
fn bound(build: impl FnOnce(Slot<'_>) -> String) -> (String, Params) {
    let mut values = Vec::new();
    let sql = build(&mut |value, kind| {
        values.push(param(value, kind));
        "?".into()
    });
    (sql, Params::Positional(values))
}

/// Runs every edit in one transaction: each row's key must still match exactly one row (counted
/// under a lock, so nobody changes it in between), then its `UPDATE` or `DELETE` runs. The first
/// failure rolls everything back and names the row (1-based, in payload order).
pub async fn apply(pool: &Pool, db: &str, table: &str, edits: &[RowEdit]) -> Result<EditReport> {
    validate(edits)?;
    let mut c = get_conn(pool).await?;
    let mut tx = c
        .start_transaction(TxOpts::default())
        .await
        .map_err(AppError::query)?;
    match run(&mut tx, db, table, edits).await {
        Ok(report) => {
            tx.commit().await.map_err(AppError::query)?;
            Ok(report)
        }
        Err(e) => {
            let _ = tx.rollback().await;
            Err(e)
        }
    }
}

async fn run(
    tx: &mut Transaction<'_>,
    db: &str,
    table: &str,
    edits: &[RowEdit],
) -> Result<EditReport> {
    let target = table_ref(Some(db), table);
    let mut report = EditReport::default();
    for (i, row) in edits.iter().enumerate() {
        let n = i + 1;
        let server = |e: mysql_async::Error| AppError::Query(format!("Row {n}: {e}"));
        let (count, key) = bound(|slot| {
            format!(
                "SELECT COUNT(*) FROM {target}{} FOR UPDATE",
                where_clause(row, slot)
            )
        });
        match exec_row::<u64, _, _>(tx, count, key)
            .await
            .map_err(|e| AppError::Query(format!("Row {n}: {e}")))?
        {
            Some(1) => {}
            Some(0) | None => {
                return Err(AppError::Query(format!(
                    "Row {n}: no row matches its primary key any more"
                )));
            }
            Some(_) => {
                return Err(AppError::Query(format!(
                    "Row {n}: its primary key matches several rows"
                )));
            }
        }
        let (sql, values) = bound(|slot| statement(db, table, row, slot));
        tx.exec_drop(sql, values).await.map_err(&server)?;
        if row.delete {
            report.deleted += 1;
        } else {
            report.updated += 1;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn key(column: &str, kind: ColumnKind, value: Value) -> KeyValue {
        KeyValue {
            column: column.into(),
            kind,
            value,
        }
    }

    fn set(column: &str, kind: ColumnKind, value: Option<&str>) -> Change {
        Change {
            column: column.into(),
            kind,
            value: value.map(str::to_string),
        }
    }

    fn update(key: Vec<KeyValue>, set: Vec<Change>) -> RowEdit {
        RowEdit {
            key,
            delete: false,
            set,
        }
    }

    #[test]
    fn update_writes_changed_columns_and_the_original_key() {
        let row = update(
            vec![key("id", ColumnKind::Number, json!(7))],
            vec![
                set("name", ColumnKind::Text, Some("O'Brien \\ \n")),
                set("note", ColumnKind::Text, None),
                set("qty", ColumnKind::Number, Some("12")),
                set("price", ColumnKind::Number, Some("9.50")),
                set("pic", ColumnKind::Binary, Some("0xdeadBEEF")),
            ],
        );
        assert_eq!(
            preview_sql("shop", "items", &[row]),
            "UPDATE `shop`.`items` SET `name` = 'O\\'Brien \\\\ \\n', `note` = NULL, `qty` = 12, \
             `price` = 9.50, `pic` = X'deadBEEF' WHERE `id` = 7;"
        );
    }

    #[test]
    fn identifiers_are_quoted_and_text_is_quoted_even_when_it_looks_like_a_number() {
        let row = update(
            vec![key("we`ird", ColumnKind::Text, json!("0x10"))],
            vec![set("a`b", ColumnKind::Text, Some("12"))],
        );
        assert_eq!(
            preview_sql("d`b", "t`1", &[row]),
            "UPDATE `d``b`.`t``1` SET `a``b` = '12' WHERE `we``ird` = '0x10';"
        );
    }

    #[test]
    fn a_composite_key_matches_on_every_column() {
        let keys = || {
            vec![
                key("a", ColumnKind::Number, json!("9007199254740993")),
                key("b", ColumnKind::Text, json!("x")),
                key("c", ColumnKind::Binary, json!("0x00ff")),
            ]
        };
        let rows = [
            update(keys(), vec![set("v", ColumnKind::Text, Some("new"))]),
            RowEdit {
                key: keys(),
                delete: true,
                set: vec![],
            },
        ];
        assert_eq!(
            preview_sql("d", "t", &rows),
            "UPDATE `d`.`t` SET `v` = 'new' WHERE `a` = 9007199254740993 AND `b` = 'x' AND `c` = X'00ff';\n\
             DELETE FROM `d`.`t` WHERE `a` = 9007199254740993 AND `b` = 'x' AND `c` = X'00ff';"
        );
    }

    #[test]
    fn delete_wins_over_edits_of_the_same_row() {
        let row = RowEdit {
            key: vec![key("id", ColumnKind::Number, json!(1))],
            delete: true,
            set: vec![set("name", ColumnKind::Text, Some("ignored"))],
        };
        assert_eq!(
            preview_sql("d", "t", std::slice::from_ref(&row)),
            "DELETE FROM `d`.`t` WHERE `id` = 1;"
        );
        validate(&[row]).unwrap();
    }

    #[test]
    fn parameters_follow_the_placeholders() {
        let row = update(
            vec![
                key("id", ColumnKind::Number, json!("18446744073709551615")),
                key("b", ColumnKind::Binary, json!("0x01ff")),
            ],
            vec![
                set("n", ColumnKind::Text, None),
                set("t", ColumnKind::Text, Some("0x41")),
                set("d", ColumnKind::Number, Some("1.5")),
                set("i", ColumnKind::Number, Some("-3")),
                set("x", ColumnKind::Binary, Some("0x")),
            ],
        );
        let (sql, params) = bound(|slot| statement("d", "t", &row, slot));
        assert_eq!(
            sql,
            "UPDATE `d`.`t` SET `n` = ?, `t` = ?, `d` = ?, `i` = ?, `x` = ? WHERE `id` = ? AND `b` = ?"
        );
        let Params::Positional(values) = params else {
            panic!("positional parameters expected");
        };
        assert_eq!(
            values,
            vec![
                MyValue::NULL,
                MyValue::Bytes(b"0x41".to_vec()),
                MyValue::Bytes(b"1.5".to_vec()),
                MyValue::Int(-3),
                MyValue::Bytes(vec![]),
                MyValue::UInt(u64::MAX),
                MyValue::Bytes(vec![1, 0xff]),
            ]
        );
    }

    #[test]
    fn validate_refuses_unsound_edits() {
        let ok = || {
            update(
                vec![key("id", ColumnKind::Number, json!(1))],
                vec![set("a", ColumnKind::Text, None)],
            )
        };
        validate(&[ok()]).unwrap();
        let reason = |row: RowEdit| validate(&[ok(), row]).unwrap_err().to_string();

        assert!(validate(&[]).is_err());
        let mut no_key = ok();
        no_key.key.clear();
        assert_eq!(reason(no_key), "Row 2: it has no key columns");
        let mut no_set = ok();
        no_set.set.clear();
        assert_eq!(reason(no_set), "Row 2: it has nothing to change");
        let mut null_key = ok();
        null_key.key[0].value = Value::Null;
        assert_eq!(reason(null_key), "Row 2: key column id is NULL");
        let mut unnamed = ok();
        unnamed.set[0].column.clear();
        assert_eq!(reason(unnamed), "Row 2: a column name is empty");
        for bad in ["abc", "0x1", "0xzz", "", "0x1é"] {
            let mut binary = ok();
            binary.set = vec![set("pic", ColumnKind::Binary, Some(bad))];
            assert!(
                reason(binary).starts_with("Row 2: column pic is binary"),
                "{bad}"
            );
        }
        let mut binary_key = ok();
        binary_key.key = vec![key("b", ColumnKind::Binary, json!("nope"))];
        assert!(reason(binary_key).contains("column b is binary"));
    }

    #[test]
    fn hex_bytes_reads_only_whole_bytes() {
        assert_eq!(hex_bytes("0x"), Some(vec![]));
        assert_eq!(hex_bytes("0x00Ff"), Some(vec![0, 255]));
        for bad in ["", "00", "0x0", "0xg0", "0X00", "0x+1", "0x é"] {
            assert_eq!(hex_bytes(bad), None, "{bad}");
        }
    }
}
