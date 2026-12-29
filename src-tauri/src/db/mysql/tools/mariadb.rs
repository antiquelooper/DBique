//! What only MariaDB has: sequences.

use std::fmt::Write;

use mysql_async::Pool;
use mysql_async::prelude::*;
use serde::Deserialize;

use super::sql::table_ref;
use crate::db::mysql::get_conn;
use crate::error::{AppError, Result};

/// The numbers as typed: a JavaScript number cannot hold every BIGINT. Empty is the server's default.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NewSequence {
    pub name: String,
    pub start: String,
    pub increment: String,
    pub minimum: String,
    pub maximum: String,
    pub cache: String,
    pub cycle: bool,
}

fn number(text: &str, what: &str) -> Result<Option<i64>> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.parse()
        .map(Some)
        .map_err(|_| AppError::Invalid(format!("{what} must be a whole number")))
}

fn create_sql(db: &str, s: &NewSequence) -> Result<String> {
    let name = s.name.trim();
    if name.is_empty() {
        return Err(AppError::Invalid("Sequence name is required".into()));
    }
    let mut sql = format!("CREATE SEQUENCE {}", table_ref(Some(db), name));
    for (clause, text, what) in [
        ("START WITH", &s.start, "Start"),
        ("INCREMENT BY", &s.increment, "Increment"),
        ("MINVALUE", &s.minimum, "Minimum"),
        ("MAXVALUE", &s.maximum, "Maximum"),
        ("CACHE", &s.cache, "Cache"),
    ] {
        if let Some(n) = number(text, what)? {
            let _ = write!(sql, " {clause} {n}");
        }
    }
    if s.cycle {
        sql.push_str(" CYCLE");
    }
    Ok(sql)
}

pub async fn create_sequence(pool: &Pool, db: &str, sequence: &NewSequence) -> Result<()> {
    let statement = create_sql(db, sequence)?;
    let mut c = get_conn(pool).await?;
    c.query_drop(statement).await.map_err(AppError::query)
}

/// Makes `next` the number the sequence gives next. `SETVAL` would not go back.
pub async fn restart_sequence(pool: &Pool, db: &str, name: &str, next: &str) -> Result<()> {
    let next = number(next, "Next number")?
        .ok_or_else(|| AppError::Invalid("Next number is required".into()))?;
    let mut c = get_conn(pool).await?;
    c.query_drop(format!(
        "ALTER SEQUENCE {} RESTART WITH {next}",
        table_ref(Some(db), name)
    ))
    .await
    .map_err(AppError::query)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sequence_is_created_with_what_was_filled_in() {
        let mut s = NewSequence {
            name: " a`b ".into(),
            ..NewSequence::default()
        };
        assert_eq!(create_sql("d", &s).unwrap(), "CREATE SEQUENCE `d`.`a``b`");
        s.start = "-5".into();
        s.maximum = " 9223372036854775806 ".into();
        s.cycle = true;
        assert_eq!(
            create_sql("d", &s).unwrap(),
            "CREATE SEQUENCE `d`.`a``b` START WITH -5 MAXVALUE 9223372036854775806 CYCLE"
        );
        s.cache = "1; DROP TABLE t".into();
        assert!(create_sql("d", &s).is_err());
        assert!(create_sql("d", &NewSequence::default()).is_err());
    }
}
