//! Triggers, procedures, functions and events in a dump: which ones a database
//! has, and the `DELIMITER ;;` block that creates one again.

use mysql_async::{Conn, Row};

use super::strip_definer;
use crate::db::mysql::tools::sql::quote_str;
use crate::db::mysql::{exec_rows, query_row, quote_ident};
use crate::error::{AppError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Trigger,
    Procedure,
    Function,
    /// MariaDB's Oracle-mode package: its declaration, then the body that implements it.
    Package,
    PackageBody,
    Event,
}

impl Kind {
    /// As `SHOW CREATE` and `DROP` spell it.
    fn keyword(self) -> &'static str {
        match self {
            Self::Trigger => "TRIGGER",
            Self::Procedure => "PROCEDURE",
            Self::Function => "FUNCTION",
            Self::Package => "PACKAGE",
            Self::PackageBody => "PACKAGE BODY",
            Self::Event => "EVENT",
        }
    }

    /// Where the statement is in the `SHOW CREATE` row: after the name and the `sql_mode`, and
    /// for an event after its `time_zone` too.
    fn statement_column(self) -> usize {
        if self == Self::Event { 3 } else { 2 }
    }
}

/// (trigger, table) pairs. A table's triggers for one event come in the order they were created
/// (`ACTION_ORDER`), which is the order they fire in.
pub(super) async fn triggers(c: &mut Conn, db: &str) -> Result<Vec<(String, String)>> {
    exec_rows(
        c,
        "SELECT TRIGGER_NAME, EVENT_OBJECT_TABLE FROM information_schema.TRIGGERS \
         WHERE TRIGGER_SCHEMA = ? \
         ORDER BY EVENT_OBJECT_TABLE, EVENT_MANIPULATION, ACTION_TIMING, ACTION_ORDER, TRIGGER_NAME",
        (db,),
    )
    .await
}

/// Functions, packages (the declarations before the bodies), then procedures, each in name order.
pub(super) async fn procedures(c: &mut Conn, db: &str) -> Result<Vec<(Kind, String)>> {
    let rows: Vec<(String, String)> = exec_rows(
        c,
        "SELECT ROUTINE_TYPE, ROUTINE_NAME FROM information_schema.ROUTINES \
         WHERE ROUTINE_SCHEMA = ? ORDER BY ROUTINE_TYPE, ROUTINE_NAME",
        (db,),
    )
    .await?;
    Ok(rows
        .into_iter()
        .map(|(kind, name)| {
            let kind = match kind.as_str() {
                "FUNCTION" => Kind::Function,
                "PACKAGE" => Kind::Package,
                "PACKAGE BODY" => Kind::PackageBody,
                _ => Kind::Procedure,
            };
            (kind, name)
        })
        .collect())
}

pub(super) async fn events(c: &mut Conn, db: &str) -> Result<Vec<String>> {
    exec_rows(
        c,
        "SELECT EVENT_NAME FROM information_schema.EVENTS \
         WHERE EVENT_SCHEMA = ? ORDER BY EVENT_NAME",
        (db,),
    )
    .await
}

/// The block that creates one object (see `block`), read from the server.
pub(super) async fn definition(
    c: &mut Conn,
    db: &str,
    kind: Kind,
    name: &str,
    drop: bool,
) -> Result<String> {
    let row = query_row::<Row>(
        c,
        format!(
            "SHOW CREATE {} {}.{}",
            kind.keyword(),
            quote_ident(db),
            quote_ident(name)
        ),
    )
    .await?
    .ok_or_else(|| AppError::NotFound(format!("{name} does not exist")))?;
    // NULL when the account may not see the body.
    let text = |column: usize| {
        row.get_opt::<Option<String>, _>(column)
            .and_then(|value| value.ok())
            .flatten()
    };
    let create = text(kind.statement_column()).ok_or_else(|| {
        AppError::query(format!(
            "Cannot read the definition of {} {name}: the account may lack the privilege",
            kind.keyword().to_lowercase()
        ))
    })?;
    let time_zone = (kind == Kind::Event).then(|| text(2).unwrap_or_default());
    Ok(block(
        kind,
        name,
        &text(1).unwrap_or_default(),
        time_zone.as_deref(),
        &strip_definer(&create),
        drop,
    ))
}

/// `DELIMITER ;;` ... `DELIMITER ;` around the statements that create one object. The object
/// keeps the `sql_mode` it was made under (it changes how its body behaves) and an event its
/// `time_zone`; both are put back afterwards for the rest of the file. `;;` ends a statement
/// here because the body has `;` in it.
fn block(
    kind: Kind,
    name: &str,
    sql_mode: &str,
    time_zone: Option<&str>,
    create: &str,
    drop: bool,
) -> String {
    let mut out = format!(
        "DELIMITER ;;\nSET @saved_sql_mode = @@sql_mode;;\nSET sql_mode = {};;\n",
        quote_str(sql_mode)
    );
    if let Some(zone) = time_zone {
        out.push_str(&format!(
            "SET @saved_time_zone = @@time_zone;;\nSET time_zone = {};;\n",
            quote_str(zone)
        ));
    }
    if drop {
        out.push_str(&format!(
            "DROP {} IF EXISTS {};;\n",
            kind.keyword(),
            quote_ident(name)
        ));
    }
    out.push_str(create);
    out.push_str(";;\n");
    if time_zone.is_some() {
        out.push_str("SET time_zone = @saved_time_zone;;\n");
    }
    out.push_str("SET sql_mode = @saved_sql_mode;;\nDELIMITER ;\n\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_trigger_block_that_sets_the_stored_sql_mode_around_it() {
        let text = block(
            Kind::Trigger,
            "t_bi",
            "STRICT_TRANS_TABLES,NO_ZERO_DATE",
            None,
            "CREATE TRIGGER `t_bi` BEFORE INSERT ON `t` FOR EACH ROW SET NEW.a = 1",
            true,
        );
        assert_eq!(
            text,
            "DELIMITER ;;\n\
             SET @saved_sql_mode = @@sql_mode;;\n\
             SET sql_mode = 'STRICT_TRANS_TABLES,NO_ZERO_DATE';;\n\
             DROP TRIGGER IF EXISTS `t_bi`;;\n\
             CREATE TRIGGER `t_bi` BEFORE INSERT ON `t` FOR EACH ROW SET NEW.a = 1;;\n\
             SET sql_mode = @saved_sql_mode;;\n\
             DELIMITER ;\n\n"
        );
    }

    #[test]
    fn leaves_the_drop_out_when_not_asked_for_and_keeps_an_events_time_zone() {
        let text = block(
            Kind::Event,
            "e",
            "",
            Some("+09:00"),
            "CREATE EVENT `e` ON SCHEDULE EVERY 1 DAY DO SELECT 1",
            false,
        );
        assert!(!text.contains("DROP"), "{text}");
        assert!(text.contains("SET sql_mode = '';;\n"));
        let set = text.find("SET time_zone = '+09:00';;").unwrap();
        let create = text.find("CREATE EVENT").unwrap();
        let reset = text.find("SET time_zone = @saved_time_zone;;").unwrap();
        assert!(set < create && create < reset, "{text}");
    }

    #[test]
    fn a_block_splits_into_its_statements_and_the_delimiter_resets() {
        let body = "CREATE PROCEDURE `p`()\nBEGIN\n  SELECT 1;\n  SELECT 2;\nEND";
        let text = block(Kind::Procedure, "p", "ANSI", None, body, true);
        let mut splitter = super::super::splitter::Splitter::default();
        let mut statements: Vec<String> = text
            .split_inclusive('\n')
            .flat_map(|line| splitter.push_line(line.as_bytes()))
            .map(|s| String::from_utf8(s).unwrap())
            .collect();
        statements.extend(
            splitter
                .finish()
                .into_iter()
                .map(|s| String::from_utf8(s).unwrap()),
        );
        assert_eq!(
            statements,
            [
                "SET @saved_sql_mode = @@sql_mode",
                "SET sql_mode = 'ANSI'",
                "DROP PROCEDURE IF EXISTS `p`",
                body,
                "SET sql_mode = @saved_sql_mode",
            ]
        );
        // After the block `;` ends a statement again.
        let mut next = splitter.push_line(b"SELECT 3;\n");
        assert_eq!(next.pop().unwrap(), b"SELECT 3");
    }
}
