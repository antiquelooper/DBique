//! Pure SQL text for the MySQL tools: literals, statement templates and row statements.
//! Nothing here talks to the server, so all of it is unit tested.

use serde::Deserialize;
use serde_json::Value;

use crate::db::mysql::dump::push_quoted;
use crate::db::mysql::{ColumnKind, quote_ident};
use crate::error::{AppError, Result};

/// Rows a starter SELECT asks for.
const SELECT_LIMIT: usize = 100;

/// A single-quoted string literal with the backslash escapes MySQL reads back verbatim.
pub fn quote_str(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len() + 2);
    push_quoted(&mut out, s.as_bytes());
    // Only ASCII escapes were added to valid UTF-8, so nothing is replaced.
    String::from_utf8_lossy(&out).into_owned()
}

/// `` `schema`.`table` `` or just `` `table` `` when there is no schema.
pub fn table_ref(schema: Option<&str>, table: &str) -> String {
    match schema {
        Some(schema) => format!("{}.{}", quote_ident(schema), quote_ident(table)),
        None => quote_ident(table),
    }
}

/// `'user'@'host'`.
pub fn account(user: &str, host: &str) -> String {
    format!("{}@{}", quote_str(user), quote_str(host))
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// A plain decimal number as MySQL reads it (`-12`, `3.50`, `.5`, `1e-3`); not `inf` or `NaN`.
pub(crate) fn is_number(s: &str) -> bool {
    let s = s.strip_prefix(['-', '+']).unwrap_or(s);
    let (mantissa, exponent) = match s.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e)),
        None => (s, None),
    };
    let mantissa_ok = match mantissa.split_once('.') {
        Some((int, frac)) => {
            (int.is_empty() || digits(int))
                && (frac.is_empty() || digits(frac))
                && !(int.is_empty() && frac.is_empty())
        }
        None => digits(mantissa),
    };
    mantissa_ok && exponent.is_none_or(|e| digits(e.strip_prefix(['-', '+']).unwrap_or(e)))
}

/// A result cell as a SQL literal. `kind` says how the cell was rendered: numbers beyond 2^53
/// and DECIMALs arrive as strings but stay bare; binary cells (`0x…`) become `X'…'`; dates,
/// JSON and everything else are quoted.
pub fn literal(value: &Value, kind: ColumnKind) -> String {
    match value {
        Value::Null => "NULL".into(),
        Value::Bool(b) => u8::from(*b).to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => match kind {
            ColumnKind::Number if is_number(s) => s.clone(),
            ColumnKind::Binary => match s.strip_prefix("0x") {
                Some(hex) if hex.len() % 2 == 0 && hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
                    format!("X'{hex}'")
                }
                _ => quote_str(s),
            },
            _ => quote_str(s),
        },
        other => quote_str(&other.to_string()),
    }
}

/// `` `col` = 1 ``, `` `col` IS NULL ``, or their negations.
fn condition(column: &str, value: &Value, kind: ColumnKind, negate: bool) -> String {
    let name = quote_ident(column);
    match (value.is_null(), negate) {
        (true, false) => format!("{name} IS NULL"),
        (true, true) => format!("{name} IS NOT NULL"),
        (false, false) => format!("{name} = {}", literal(value, kind)),
        (false, true) => format!("{name} <> {}", literal(value, kind)),
    }
}

/// A result column as the row builders need it: the base table's column name and cell kind.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RowColumn {
    pub name: String,
    #[serde(default)]
    pub kind: ColumnKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Statement {
    Insert,
    Update,
    Delete,
}

/// The primary key columns of `pk`, as indexes into `columns`, when all of them are there.
fn key_indexes(columns: &[RowColumn], pk: &[String]) -> Option<Vec<usize>> {
    let found: Vec<usize> = pk
        .iter()
        .filter_map(|k| columns.iter().position(|c| c.name.eq_ignore_ascii_case(k)))
        .collect();
    (!pk.is_empty() && found.len() == pk.len()).then_some(found)
}

/// Statements for the given result rows. INSERT is one statement with a tuple per row; UPDATE
/// and DELETE one per row, matched on the primary key, or, when the result does not hold the
/// whole key, on every column with `LIMIT 1` (and a comment saying so).
pub fn row_sql(
    statement: Statement,
    schema: Option<&str>,
    table: &str,
    columns: &[RowColumn],
    rows: &[Vec<Value>],
    pk: &[String],
) -> Result<String> {
    if columns.is_empty() || rows.is_empty() {
        return Err(AppError::Invalid("Select at least one row".into()));
    }
    if rows.iter().any(|row| row.len() != columns.len()) {
        return Err(AppError::Invalid(
            "A row does not have as many cells as there are columns".into(),
        ));
    }
    let target = table_ref(schema, table);
    let names: Vec<String> = columns.iter().map(|c| quote_ident(&c.name)).collect();
    let cell = |row: &[Value], i: usize| literal(&row[i], columns[i].kind);
    if statement == Statement::Insert {
        let tuples: Vec<String> = rows
            .iter()
            .map(|row| {
                let cells: Vec<String> = (0..columns.len()).map(|i| cell(row, i)).collect();
                format!("({})", cells.join(", "))
            })
            .collect();
        return Ok(format!(
            "INSERT INTO {target} ({})\nVALUES\n  {};\n",
            names.join(", "),
            tuples.join(",\n  ")
        ));
    }

    let keyed = key_indexes(columns, pk);
    let all: Vec<usize> = (0..columns.len()).collect();
    let (key, limit) = match &keyed {
        Some(key) => (key, ""),
        None => (&all, "\nLIMIT 1"),
    };
    let mut out = String::new();
    if keyed.is_none() {
        out.push_str(&if pk.is_empty() {
            format!("-- {table} has no primary key: rows are matched on every selected column, one at a time.\n")
        } else {
            format!(
                "-- The primary key ({}) is not selected in full: rows are matched on every selected column, one at a time.\n",
                pk.join(", ")
            )
        });
    }
    // Key columns are not updated; if nothing else was selected, update everything.
    let mut set: Vec<usize> = all.iter().copied().filter(|i| !key.contains(i)).collect();
    if set.is_empty() || keyed.is_none() {
        set.clone_from(&all);
    }
    for row in rows {
        let wheres: Vec<String> = key
            .iter()
            .map(|&i| condition(&columns[i].name, &row[i], columns[i].kind, false))
            .collect();
        let wheres = wheres.join("\n  AND ");
        if statement == Statement::Update {
            let sets: Vec<String> = set
                .iter()
                .map(|&i| format!("{} = {}", names[i], cell(row, i)))
                .collect();
            out.push_str(&format!(
                "UPDATE {target}\nSET {}\nWHERE {wheres}{limit};\n",
                sets.join(",\n    ")
            ));
        } else {
            out.push_str(&format!("DELETE FROM {target}\nWHERE {wheres}{limit};\n"));
        }
    }
    Ok(out)
}

/// One `WHERE` term of `select_where`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Condition {
    pub column: String,
    #[serde(default)]
    pub kind: ColumnKind,
    pub value: Value,
    /// `<>` / `IS NOT NULL` instead of `=` / `IS NULL`.
    #[serde(default)]
    pub negate: bool,
}

/// ``SELECT * FROM `db`.`table` WHERE … LIMIT n;`` for filters and foreign key lookups.
pub fn select_where(
    schema: Option<&str>,
    table: &str,
    conditions: &[Condition],
    limit: usize,
) -> Result<String> {
    if conditions.is_empty() {
        return Err(AppError::Invalid("A condition is required".into()));
    }
    let wheres: Vec<String> = conditions
        .iter()
        .map(|c| condition(&c.column, &c.value, c.kind, c.negate))
        .collect();
    Ok(format!(
        "SELECT * FROM {} WHERE {} LIMIT {};",
        table_ref(schema, table),
        wheres.join(" AND "),
        limit.clamp(1, crate::db::ROW_LIMIT)
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Template {
    Select,
    Insert,
    Update,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableColumn {
    pub name: String,
    /// Generated columns cannot be written.
    pub generated: bool,
}

/// A statement skeleton for a table: `?` stands where a value goes. `?` is a syntax error when
/// run as it is, so a template never executes before it is filled in.
pub fn template_sql(
    template: Template,
    schema: &str,
    table: &str,
    columns: &[TableColumn],
    pk: &[String],
) -> Result<String> {
    let target = table_ref(Some(schema), table);
    let writable: Vec<&TableColumn> = columns.iter().filter(|c| !c.generated).collect();
    let list = |cols: &[&TableColumn]| {
        cols.iter()
            .map(|c| quote_ident(&c.name))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match template {
        Template::Select => {
            let names: Vec<String> = columns
                .iter()
                .map(|c| format!("  {}", quote_ident(&c.name)))
                .collect();
            Ok(format!(
                "SELECT\n{}\nFROM {target}\nLIMIT {SELECT_LIMIT};\n",
                names.join(",\n")
            ))
        }
        Template::Insert => {
            if writable.is_empty() {
                return Err(AppError::Invalid(
                    "The table has no writable columns".into(),
                ));
            }
            let marks = vec!["?"; writable.len()].join(", ");
            Ok(format!(
                "INSERT INTO {target} ({})\nVALUES ({marks});\n",
                list(&writable)
            ))
        }
        Template::Update | Template::Delete => {
            let keyed = !pk.is_empty()
                && pk
                    .iter()
                    .all(|k| columns.iter().any(|c| c.name.eq_ignore_ascii_case(k)));
            let key: Vec<String> = if keyed {
                pk.to_vec()
            } else {
                columns.iter().map(|c| c.name.clone()).collect()
            };
            let wheres: Vec<String> = key
                .iter()
                .map(|k| format!("{} = ?", quote_ident(k)))
                .collect();
            let (note, limit) = if keyed {
                ("", "")
            } else {
                (
                    "-- No primary key: rows are matched on every column, one at a time.\n",
                    "\nLIMIT 1",
                )
            };
            let wheres = wheres.join("\n  AND ");
            if template == Template::Delete {
                return Ok(format!(
                    "{note}DELETE FROM {target}\nWHERE {wheres}{limit};\n"
                ));
            }
            let mut set: Vec<&TableColumn> = writable
                .iter()
                .copied()
                .filter(|c| !keyed || !pk.iter().any(|k| k.eq_ignore_ascii_case(&c.name)))
                .collect();
            if set.is_empty() {
                set.clone_from(&writable);
            }
            if set.is_empty() {
                return Err(AppError::Invalid(
                    "The table has no writable columns".into(),
                ));
            }
            let sets: Vec<String> = set
                .iter()
                .map(|c| format!("{} = ?", quote_ident(&c.name)))
                .collect();
            Ok(format!(
                "{note}UPDATE {target}\nSET {}\nWHERE {wheres}{limit};\n",
                sets.join(",\n    ")
            ))
        }
    }
}

fn is_word(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `CREATE DATABASE` for the prompt's values. Character set and collation names are plain words,
/// and a collation belongs to the character set it starts with.
pub fn create_database_sql(
    name: &str,
    charset: Option<&str>,
    collation: Option<&str>,
) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(AppError::Invalid("Database name is required".into()));
    }
    fn pick(v: Option<&str>) -> Option<&str> {
        v.map(str::trim).filter(|v| !v.is_empty())
    }
    let (charset, collation) = (pick(charset), pick(collation));
    for (what, value) in [("Character set", charset), ("Collation", collation)] {
        if value.is_some_and(|v| !is_word(v)) {
            return Err(AppError::Invalid(format!("{what} is not a valid name")));
        }
    }
    if let (Some(cs), Some(co)) = (charset, collation)
        && !co
            .to_ascii_lowercase()
            .starts_with(&format!("{}_", cs.to_ascii_lowercase()))
    {
        return Err(AppError::Invalid(format!(
            "Collation {co} does not belong to character set {cs}"
        )));
    }
    let mut sql = format!("CREATE DATABASE {}", quote_ident(name));
    if let Some(cs) = charset {
        sql.push_str(&format!(" CHARACTER SET {cs}"));
    }
    if let Some(co) = collation {
        sql.push_str(&format!(" COLLATE {co}"));
    }
    Ok(sql)
}

/// A `SHOW GRANTS` line without the credential it can carry. MariaDB (and MySQL 5.7) put the
/// account's password hash into its `GRANT USAGE` line: `IDENTIFIED BY PASSWORD '*…'`,
/// `IDENTIFIED VIA plugin USING '…'`. What follows the clause (`REQUIRE`, `WITH GRANT OPTION`)
/// stays. Quoted names and strings are skipped, so an account that is called `IDENTIFIED` is safe.
pub fn without_credentials(grant: &str) -> String {
    let b = grant.as_bytes();
    let (mut i, mut start, mut end, mut words) = (0, None, grant.len(), 0);
    while i < b.len() {
        match b[i] {
            quote @ (b'\'' | b'`' | b'"') => {
                i += 1;
                while let Some(&c) = b.get(i) {
                    // A backslash escapes in strings, not in identifiers; a doubled quote is one.
                    if (c == b'\\' && quote != b'`') || (c == quote && b.get(i + 1) == Some(&quote))
                    {
                        i += 2;
                    } else if c == quote {
                        break;
                    } else {
                        i += 1;
                    }
                }
                i += 1;
                if start.is_some() {
                    words += 1;
                }
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let from = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                let word = &grant[from..i];
                if start.is_none() {
                    if word.eq_ignore_ascii_case("IDENTIFIED") {
                        start = Some(from);
                    }
                } else if words > 0
                    && (word.eq_ignore_ascii_case("REQUIRE") || word.eq_ignore_ascii_case("WITH"))
                {
                    end = from;
                    break;
                } else {
                    words += 1;
                }
            }
            _ => i += 1,
        }
    }
    let Some(start) = start else {
        return grant.to_string();
    };
    let (head, tail) = (grant[..start].trim_end(), grant[end..].trim_start());
    if tail.is_empty() {
        head.to_string()
    } else {
        format!("{head} {tail}")
    }
}

/// A `CREATE USER` (or `CREATE ROLE`) + `GRANT` template for an existing account, whose `name` is
/// quoted as the server takes it. The password is a placeholder:
/// the stored hash is neither shown nor needed, so `grants` must come through
/// `without_credentials`.
pub fn user_script(name: &str, role: bool, grants: &[String]) -> String {
    let mut script = if role {
        format!("-- Template: review the privileges before running.\nCREATE ROLE {name};\n")
    } else {
        format!(
            "-- Template: set a password and review the privileges before running.\nCREATE USER {name} IDENTIFIED BY '<password>';\n"
        )
    };
    for grant in grants {
        script.push_str(grant);
        script.push_str(";\n");
    }
    script
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn col(name: &str, kind: ColumnKind) -> RowColumn {
        RowColumn {
            name: name.into(),
            kind,
        }
    }

    fn tcol(name: &str, generated: bool) -> TableColumn {
        TableColumn {
            name: name.into(),
            generated,
        }
    }

    #[test]
    fn quotes_strings_with_the_escapes_mysql_reads_back() {
        assert_eq!(quote_str("it's"), r"'it\'s'");
        assert_eq!(quote_str("a\\b"), r"'a\\b'");
        assert_eq!(quote_str("l1\nl2\r\0\u{1a}"), r"'l1\nl2\r\0\Z'");
        assert_eq!(quote_str("김민준 😀"), "'김민준 😀'");
        assert_eq!(account("o'brien", "%"), r"'o\'brien'@'%'");
    }

    #[test]
    fn quotes_table_references() {
        assert_eq!(table_ref(Some("sh`op"), "or`ders"), "`sh``op`.`or``ders`");
        assert_eq!(table_ref(None, "t"), "`t`");
    }

    #[test]
    fn literal_renders_each_kind() {
        use ColumnKind::*;
        assert_eq!(literal(&Value::Null, Text), "NULL");
        assert_eq!(literal(&json!(42), Number), "42");
        assert_eq!(literal(&json!(-1.5), Number), "-1.5");
        assert_eq!(literal(&json!(true), Text), "1");
        // Past 2^53 and DECIMAL arrive as strings but stay numbers.
        assert_eq!(
            literal(&json!("18446744073709551615"), Number),
            "18446744073709551615"
        );
        assert_eq!(literal(&json!("12.30"), Number), "12.30");
        assert_eq!(literal(&json!("1e-3"), Number), "1e-3");
        // …but only if they are numbers: NaN from a float column is text.
        assert_eq!(literal(&json!("NaN"), Number), "'NaN'");
        assert_eq!(
            literal(&json!("1; DROP TABLE t"), Number),
            "'1; DROP TABLE t'"
        );
        // A text column that holds digits stays a string.
        assert_eq!(literal(&json!("007"), Text), "'007'");
        assert_eq!(literal(&json!("0x6162"), Binary), "X'6162'");
        assert_eq!(literal(&json!("0x"), Binary), "X''");
        assert_eq!(literal(&json!("0x6162"), Text), "'0x6162'");
        assert_eq!(literal(&json!("0xZZ"), Binary), "'0xZZ'");
        assert_eq!(
            literal(&json!("2024-01-02T03:04:05"), Text),
            "'2024-01-02T03:04:05'"
        );
        assert_eq!(literal(&json!({"a": "it's"}), Text), r#"'{"a":"it\'s"}'"#);
    }

    #[test]
    fn number_check_is_strict() {
        for ok in ["0", "-1", "+1", "3.5", ".5", "5.", "1e5", "1E-5", "-0.0e+2"] {
            assert!(is_number(ok), "{ok}");
        }
        for bad in [
            "", "-", ".", "e5", "1e", "1.2.3", "0x10", "1 ", " 1", "inf", "NaN", "1e5.5",
        ] {
            assert!(!is_number(bad), "{bad}");
        }
    }

    #[test]
    fn insert_rows_share_one_statement() {
        let cols = [
            col("id", ColumnKind::Number),
            col("name", ColumnKind::Text),
            col("img", ColumnKind::Binary),
        ];
        let rows = vec![
            vec![json!(1), json!("a'b"), json!("0xff")],
            vec![json!(2), Value::Null, Value::Null],
        ];
        assert_eq!(
            row_sql(Statement::Insert, Some("shop"), "users", &cols, &rows, &[]).unwrap(),
            "INSERT INTO `shop`.`users` (`id`, `name`, `img`)\nVALUES\n  (1, 'a\\'b', X'ff'),\n  (2, NULL, NULL);\n"
        );
        // Without a base table the statement still builds, against a placeholder name.
        assert!(
            row_sql(Statement::Insert, None, "table", &cols, &rows, &[])
                .unwrap()
                .starts_with("INSERT INTO `table` (")
        );
    }

    #[test]
    fn update_and_delete_use_the_primary_key() {
        let cols = [col("id", ColumnKind::Number), col("name", ColumnKind::Text)];
        let rows = vec![vec![json!(7), json!("x")], vec![json!(8), Value::Null]];
        let pk = vec!["id".to_string()];
        assert_eq!(
            row_sql(Statement::Update, Some("shop"), "users", &cols, &rows, &pk).unwrap(),
            "UPDATE `shop`.`users`\nSET `name` = 'x'\nWHERE `id` = 7;\n\
             UPDATE `shop`.`users`\nSET `name` = NULL\nWHERE `id` = 8;\n"
        );
        assert_eq!(
            row_sql(Statement::Delete, Some("shop"), "users", &cols, &rows, &pk).unwrap(),
            "DELETE FROM `shop`.`users`\nWHERE `id` = 7;\nDELETE FROM `shop`.`users`\nWHERE `id` = 8;\n"
        );
    }

    #[test]
    fn composite_keys_and_key_only_results() {
        let cols = [col("a", ColumnKind::Number), col("b", ColumnKind::Text)];
        let rows = vec![vec![json!(1), json!("x")]];
        let pk = vec!["a".to_string(), "B".to_string()];
        // Every column is key: nothing is left to SET, so everything is.
        assert_eq!(
            row_sql(Statement::Update, None, "t", &cols, &rows, &pk).unwrap(),
            "UPDATE `t`\nSET `a` = 1,\n    `b` = 'x'\nWHERE `a` = 1\n  AND `b` = 'x';\n"
        );
    }

    #[test]
    fn without_the_whole_key_every_column_matches_and_limit_one_applies() {
        let cols = [col("name", ColumnKind::Text), col("note", ColumnKind::Text)];
        let rows = vec![vec![json!("x"), Value::Null]];
        let no_pk = row_sql(Statement::Delete, Some("d"), "t", &cols, &rows, &[]).unwrap();
        assert_eq!(
            no_pk,
            "-- t has no primary key: rows are matched on every selected column, one at a time.\n\
             DELETE FROM `d`.`t`\nWHERE `name` = 'x'\n  AND `note` IS NULL\nLIMIT 1;\n"
        );
        // The key exists but the result does not hold it.
        let partial = row_sql(
            Statement::Update,
            Some("d"),
            "t",
            &cols,
            &rows,
            &["id".to_string()],
        )
        .unwrap();
        assert!(
            partial.starts_with("-- The primary key (id) is not selected in full"),
            "{partial}"
        );
        assert!(partial.ends_with("SET `name` = 'x',\n    `note` = NULL\nWHERE `name` = 'x'\n  AND `note` IS NULL\nLIMIT 1;\n"));
    }

    #[test]
    fn row_sql_rejects_bad_input() {
        let cols = [col("a", ColumnKind::Text)];
        assert!(row_sql(Statement::Insert, None, "t", &cols, &[], &[]).is_err());
        assert!(row_sql(Statement::Insert, None, "t", &[], &[vec![]], &[]).is_err());
        assert!(
            row_sql(
                Statement::Insert,
                None,
                "t",
                &cols,
                &[vec![json!(1), json!(2)]],
                &[]
            )
            .is_err()
        );
    }

    #[test]
    fn select_where_filters_and_excludes() {
        let eq = |column: &str, value: Value, negate| Condition {
            column: column.into(),
            kind: ColumnKind::Text,
            value,
            negate,
        };
        assert_eq!(
            select_where(
                Some("shop"),
                "orders",
                &[eq("status", json!("paid"), false)],
                100
            )
            .unwrap(),
            "SELECT * FROM `shop`.`orders` WHERE `status` = 'paid' LIMIT 100;"
        );
        assert_eq!(
            select_where(
                Some("s"),
                "t",
                &[
                    eq("a", Value::Null, false),
                    eq("b", Value::Null, true),
                    eq("c", json!("x"), true)
                ],
                5
            )
            .unwrap(),
            "SELECT * FROM `s`.`t` WHERE `a` IS NULL AND `b` IS NOT NULL AND `c` <> 'x' LIMIT 5;"
        );
        assert!(select_where(None, "t", &[], 5).is_err());
        // The limit is held to the result cap.
        assert!(
            select_where(None, "t", &[eq("a", json!(1), false)], 10_000_000)
                .unwrap()
                .ends_with("LIMIT 1000;")
        );
    }

    #[test]
    fn templates_list_columns_and_use_placeholders() {
        let cols = [tcol("id", false), tcol("na`me", false), tcol("total", true)];
        let pk = vec!["id".to_string()];
        let t = |template| template_sql(template, "shop", "or`ders", &cols, &pk).unwrap();
        assert_eq!(
            t(Template::Select),
            "SELECT\n  `id`,\n  `na``me`,\n  `total`\nFROM `shop`.`or``ders`\nLIMIT 100;\n"
        );
        // The generated column is never written.
        assert_eq!(
            t(Template::Insert),
            "INSERT INTO `shop`.`or``ders` (`id`, `na``me`)\nVALUES (?, ?);\n"
        );
        assert_eq!(
            t(Template::Update),
            "UPDATE `shop`.`or``ders`\nSET `na``me` = ?\nWHERE `id` = ?;\n"
        );
        assert_eq!(
            t(Template::Delete),
            "DELETE FROM `shop`.`or``ders`\nWHERE `id` = ?;\n"
        );
    }

    #[test]
    fn templates_without_a_key_match_every_column() {
        let cols = [tcol("a", false), tcol("b", false)];
        let delete = template_sql(Template::Delete, "d", "t", &cols, &[]).unwrap();
        assert_eq!(
            delete,
            "-- No primary key: rows are matched on every column, one at a time.\n\
             DELETE FROM `d`.`t`\nWHERE `a` = ?\n  AND `b` = ?\nLIMIT 1;\n"
        );
        let update = template_sql(Template::Update, "d", "t", &cols, &[]).unwrap();
        assert!(
            update.contains("SET `a` = ?,\n    `b` = ?\nWHERE `a` = ?\n  AND `b` = ?\nLIMIT 1;")
        );
    }

    #[test]
    fn creates_databases() {
        assert_eq!(
            create_database_sql("a`b", None, None).unwrap(),
            "CREATE DATABASE `a``b`"
        );
        assert_eq!(
            create_database_sql(" shop ", Some("utf8mb4"), Some("utf8mb4_bin")).unwrap(),
            "CREATE DATABASE `shop` CHARACTER SET utf8mb4 COLLATE utf8mb4_bin"
        );
        assert_eq!(
            create_database_sql("d", Some(""), Some("latin1_swedish_ci")).unwrap(),
            "CREATE DATABASE `d` COLLATE latin1_swedish_ci"
        );
        for (name, cs, co) in [
            (" ", None, None),
            ("d", Some("utf8mb4"), Some("latin1_swedish_ci")),
            ("d", Some("utf8; DROP"), None),
            ("d", None, Some("a b")),
        ] {
            assert!(
                matches!(create_database_sql(name, cs, co), Err(AppError::Invalid(_))),
                "{name} {cs:?} {co:?}"
            );
        }
    }

    #[test]
    fn user_script_escapes_the_account_and_keeps_the_grants() {
        let script = user_script(
            &account("o'b", "10.%"),
            false,
            &[
                "GRANT USAGE ON *.* TO `o'b`@`10.%`".into(),
                "GRANT SELECT ON `shop`.* TO `o'b`@`10.%`".into(),
            ],
        );
        assert_eq!(
            script,
            "-- Template: set a password and review the privileges before running.\n\
             CREATE USER 'o\\'b'@'10.%' IDENTIFIED BY '<password>';\n\
             GRANT USAGE ON *.* TO `o'b`@`10.%`;\nGRANT SELECT ON `shop`.* TO `o'b`@`10.%`;\n"
        );
    }

    #[test]
    fn grants_lose_the_password_hash_and_keep_the_rest() {
        for (grant, expected) in [
            // MariaDB, MySQL 5.7
            (
                "GRANT USAGE ON *.* TO `u`@`h` IDENTIFIED BY PASSWORD '*B69027D44F6E5EDC07F1AEAD1477967B16F28227'",
                "GRANT USAGE ON *.* TO `u`@`h`",
            ),
            (
                "GRANT USAGE ON *.* TO `u`@`%` IDENTIFIED BY PASSWORD '*AB' REQUIRE SSL WITH GRANT OPTION",
                "GRANT USAGE ON *.* TO `u`@`%` REQUIRE SSL WITH GRANT OPTION",
            ),
            (
                "GRANT USAGE ON *.* TO `u`@`%` IDENTIFIED VIA unix_socket",
                "GRANT USAGE ON *.* TO `u`@`%`",
            ),
            (
                "GRANT ALL PRIVILEGES ON *.* TO `u`@`%` IDENTIFIED VIA mysql_native_password USING 'it''s' OR ed25519 USING 'x' WITH GRANT OPTION",
                "GRANT ALL PRIVILEGES ON *.* TO `u`@`%` WITH GRANT OPTION",
            ),
            (
                "GRANT USAGE ON *.* TO 'u'@'%' IDENTIFIED WITH 'mysql_native_password' AS '*AB' WITH MAX_USER_CONNECTIONS 2",
                "GRANT USAGE ON *.* TO 'u'@'%' WITH MAX_USER_CONNECTIONS 2",
            ),
            // Nothing to strip, or the word is only part of a name.
            (
                "GRANT SELECT ON `shop`.* TO `u`@`h`",
                "GRANT SELECT ON `shop`.* TO `u`@`h`",
            ),
            (
                "GRANT SELECT ON `d`.* TO `IDENTIFIED BY PASSWORD 'x'`@`h`",
                "GRANT SELECT ON `d`.* TO `IDENTIFIED BY PASSWORD 'x'`@`h`",
            ),
            (
                "GRANT SELECT ON `d`.* TO 'it\\'s IDENTIFIED'@'h' IDENTIFIED BY PASSWORD '*AB'",
                "GRANT SELECT ON `d`.* TO 'it\\'s IDENTIFIED'@'h'",
            ),
        ] {
            assert_eq!(without_credentials(grant), expected, "{grant}");
        }
    }
}
