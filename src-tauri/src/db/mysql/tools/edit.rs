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

/// One row to update or delete, found by the original values of its key, or to insert.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RowEdit {
    pub key: Vec<KeyValue>,
    /// Delete the row; `set` is ignored then.
    #[serde(default)]
    pub delete: bool,
    /// Insert a new row: it has no key, and a column missing from `set` is left to the server.
    #[serde(default)]
    pub insert: bool,
    #[serde(default)]
    pub set: Vec<Change>,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditReport {
    pub updated: u64,
    pub deleted: u64,
    pub inserted: u64,
}

impl EditReport {
    pub(crate) fn count(&mut self, row: &RowEdit) {
        *(if row.insert {
            &mut self.inserted
        } else if row.delete {
            &mut self.deleted
        } else {
            &mut self.updated
        }) += 1;
    }
}

/// What a new row gets in a column its INSERT leaves out.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewCell {
    pub name: String,
    /// The server numbers it: identity, serial, SQLite's rowid.
    pub auto: bool,
    /// The default as the server writes it; `None` when there is none, or it is NULL.
    pub default: Option<String>,
    pub nullable: bool,
}

/// The edits with their places in the payload, in the order they run: deletes, updates, then
/// inserts, so a new row can take a unique value that a deleted row held.
pub(crate) fn in_order(edits: &[RowEdit]) -> impl Iterator<Item = (usize, &RowEdit)> {
    let pick = |keep: fn(&RowEdit) -> bool| edits.iter().enumerate().filter(move |(_, e)| keep(e));
    pick(|e| e.delete)
        .chain(pick(|e| !e.delete && !e.insert))
        .chain(pick(|e| e.insert))
}

/// What messages call the edit at `i` of the payload, from 1 as the user counts: a new row by its
/// place among the new rows, any other by its place in the payload.
pub(crate) fn row_name(edits: &[RowEdit], i: usize) -> String {
    if edits[i].insert {
        let n = edits[..=i].iter().filter(|e| e.insert).count();
        format!("New row {n}")
    } else {
        format!("Row {}", i + 1)
    }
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

/// Refuses what cannot be a sound edit, naming the row.
pub fn validate(edits: &[RowEdit]) -> Result<()> {
    if edits.is_empty() {
        return Err(AppError::Invalid("There are no changes to apply".into()));
    }
    for (i, row) in edits.iter().enumerate() {
        check_row(row)
            .map_err(|why| AppError::Invalid(format!("{}: {why}", row_name(edits, i))))?;
    }
    Ok(())
}

fn check_row(row: &RowEdit) -> std::result::Result<(), String> {
    if row.insert {
        if row.delete || !row.key.is_empty() {
            return Err("a new row has no key and cannot be deleted".into());
        }
        return check_set(row);
    }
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
    check_set(row)
}

fn check_set(row: &RowEdit) -> std::result::Result<(), String> {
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

/// The row's `INSERT`, `UPDATE` or `DELETE`, without the closing `;`. Deleting wins over editing.
fn statement(db: &str, table: &str, row: &RowEdit, slot: Slot<'_>) -> String {
    let target = table_ref(Some(db), table);
    if row.insert {
        let names: Vec<String> = row.set.iter().map(|c| quote_ident(&c.column)).collect();
        let values: Vec<String> = row
            .set
            .iter()
            .map(|c| {
                let value = c.value.as_deref().map_or(Value::Null, Value::from);
                slot(&value, c.kind)
            })
            .collect();
        return format!(
            "INSERT INTO {target} ({}) VALUES ({})",
            names.join(", "),
            values.join(", ")
        );
    }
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

/// The statements `apply` runs, one per row and in its order, with values written as SQL
/// literals. For the human to read: nothing here is ever executed.
pub fn preview_sql(db: &str, table: &str, edits: &[RowEdit]) -> String {
    in_order(edits)
        .map(|(_, row)| format!("{};", statement(db, table, row, &mut literal)))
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

/// Runs every edit in one transaction, in the order of `in_order`: an existing row's key must
/// still match exactly one row (counted under a lock, so nobody changes it in between), then its
/// statement runs. The first failure rolls everything back and names the row (`row_name`).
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
    for (i, row) in in_order(edits) {
        let failed =
            |why: &dyn std::fmt::Display| AppError::Query(format!("{}: {why}", row_name(edits, i)));
        if !row.insert {
            let (count, key) = bound(|slot| {
                format!(
                    "SELECT COUNT(*) FROM {target}{} FOR UPDATE",
                    where_clause(row, slot)
                )
            });
            match exec_row::<u64, _, _>(tx, count, key)
                .await
                .map_err(|e| failed(&e))?
            {
                Some(1) => {}
                Some(0) | None => {
                    return Err(failed(&"no row matches its primary key any more"));
                }
                Some(_) => return Err(failed(&"its primary key matches several rows")),
            }
        }
        let (sql, values) = bound(|slot| statement(db, table, row, slot));
        tx.exec_drop(sql, values).await.map_err(|e| failed(&e))?;
        report.count(row);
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
            set,
            ..RowEdit::default()
        }
    }

    fn insert(set: Vec<Change>) -> RowEdit {
        RowEdit {
            insert: true,
            set,
            ..RowEdit::default()
        }
    }

    #[test]
    fn an_insert_names_only_the_columns_filled_in() {
        let row = insert(vec![
            set("na`me", ColumnKind::Text, Some("")),
            set("note", ColumnKind::Text, None),
            set("pic", ColumnKind::Binary, Some("0x00ff")),
        ]);
        assert_eq!(
            preview_sql("d", "t", &[row, insert(vec![])]),
            "INSERT INTO `d`.`t` (`na``me`, `note`, `pic`) VALUES ('', NULL, X'00ff');\n\
             INSERT INTO `d`.`t` () VALUES ();"
        );
    }

    #[test]
    fn deletes_run_first_and_inserts_last_and_new_rows_are_counted_apart() {
        let id = |n: i32| vec![key("id", ColumnKind::Number, json!(n))];
        let edits = [
            insert(vec![set("a", ColumnKind::Text, Some("x"))]),
            update(id(1), vec![set("a", ColumnKind::Text, Some("y"))]),
            insert(vec![]),
            RowEdit {
                key: id(2),
                delete: true,
                ..RowEdit::default()
            },
        ];
        assert_eq!(
            preview_sql("d", "t", &edits),
            "DELETE FROM `d`.`t` WHERE `id` = 2;\n\
             UPDATE `d`.`t` SET `a` = 'y' WHERE `id` = 1;\n\
             INSERT INTO `d`.`t` (`a`) VALUES ('x');\n\
             INSERT INTO `d`.`t` () VALUES ();"
        );
        let names: Vec<String> = (0..4).map(|i| row_name(&edits, i)).collect();
        assert_eq!(names, ["New row 1", "Row 2", "New row 2", "Row 4"]);
    }

    #[test]
    fn validate_takes_an_empty_new_row_but_not_one_with_a_key() {
        validate(&[insert(vec![])]).unwrap();
        let mut keyed = insert(vec![]);
        keyed.key = vec![key("id", ColumnKind::Number, json!(1))];
        let mut deleted = insert(vec![]);
        deleted.delete = true;
        let bad_hex = insert(vec![set("pic", ColumnKind::Binary, Some("ff"))]);
        for bad in [keyed, deleted, bad_hex] {
            let message = validate(&[insert(vec![]), bad]).unwrap_err().to_string();
            assert!(message.starts_with("New row 2: "), "{message}");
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
                ..RowEdit::default()
            },
        ];
        assert_eq!(
            preview_sql("d", "t", &rows),
            "DELETE FROM `d`.`t` WHERE `a` = 9007199254740993 AND `b` = 'x' AND `c` = X'00ff';\n\
             UPDATE `d`.`t` SET `v` = 'new' WHERE `a` = 9007199254740993 AND `b` = 'x' AND `c` = X'00ff';"
        );
    }

    #[test]
    fn delete_wins_over_edits_of_the_same_row() {
        let row = RowEdit {
            key: vec![key("id", ColumnKind::Number, json!(1))],
            delete: true,
            set: vec![set("name", ColumnKind::Text, Some("ignored"))],
            ..RowEdit::default()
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
