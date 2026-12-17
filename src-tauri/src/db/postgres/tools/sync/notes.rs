//! What the sync says about a schema or a change, as a code and its parameters. The frontend
//! writes the sentence in the user's language (`pgsync.note.<code>`); only the comments at the
//! head of a script, which are part of the script, use the English of `english`. SQLite's sync
//! says its things with the same notes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoteKind {
    /// A partition: `name`.
    Partition,
    /// A partitioned table: `name`.
    Partitioned,
    /// A foreign table: `name`.
    ForeignTable,
    /// An index the sync cannot read: `name`.
    IndexUnreadable,
    /// `name`.
    DropTable,
    /// `name`.
    DropColumn,
    /// `name`.
    RecreateColumn,
    /// A column added NOT NULL without a default: `name`, `table`.
    AddNotNull,
    /// A type change that can lose values: `name`, `from`, `to`.
    NarrowType,
    /// Another type change: `name`, `table`.
    ChangeType,
    /// `name`, `table`.
    DropConstraint,
    /// `name`, `table`.
    DropIndex,
    /// `name`.
    DropSequence,
    /// `name`.
    DropMatview,
    /// `name`.
    DropView,
    /// A view dropped and created again for its own change: `name`.
    ViewAgain,
    /// Views that have to go and come back with this change: `views`, a comma list.
    ViewsAgain,
    /// SQLite: a virtual table, left out: `name`.
    VirtualTable,
    /// SQLite: a table whose definition cannot be read: `name`, `reason`.
    TableUnreadable,
    /// SQLite: `name`.
    DropTrigger,
    /// SQLite: a column that becomes NOT NULL: `name`, `table`.
    NotNull,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub code: NoteKind,
    #[serde(default)]
    pub params: BTreeMap<String, String>,
}

impl Note {
    pub fn new(code: NoteKind) -> Self {
        Self {
            code,
            params: BTreeMap::new(),
        }
    }

    pub fn with(mut self, key: &str, value: impl ToString) -> Self {
        self.params.insert(key.to_string(), value.to_string());
        self
    }

    /// The note of a schema, said of side A or B of the comparison.
    pub fn of_side(mut self, side: &str) -> Self {
        self.params.insert("side".into(), side.to_string());
        self
    }

    /// The sentence in English, for the comment in a script.
    pub fn english(&self) -> String {
        let p = |k: &str| self.params.get(k).map_or("", String::as_str);
        let text = match self.code {
            NoteKind::Partition => format!("Partition {} is left out.", p("name")),
            NoteKind::Partitioned => format!("Partitioned table {} is left out.", p("name")),
            NoteKind::ForeignTable => format!("Foreign table {} is left out.", p("name")),
            NoteKind::IndexUnreadable => {
                format!("Index {} has a definition the sync cannot read.", p("name"))
            }
            NoteKind::DropTable => format!("Dropping table {} deletes its data.", p("name")),
            NoteKind::DropColumn => format!("Dropping column {} deletes its data.", p("name")),
            NoteKind::RecreateColumn => format!(
                "Column {} is dropped and added again: its data is lost.",
                p("name")
            ),
            NoteKind::AddNotNull => format!(
                "Column {} is NOT NULL without a default: adding it fails when {} has rows.",
                p("name"),
                p("table")
            ),
            NoteKind::NarrowType => format!(
                "Changing {} from {} to {} can lose or round values, and fails when one does not fit.",
                p("name"),
                p("from"),
                p("to")
            ),
            NoteKind::ChangeType => format!(
                "Changing the type of {} rewrites {} and fails when a value does not convert.",
                p("name"),
                p("table")
            ),
            NoteKind::DropConstraint => {
                format!("Dropping constraint {} of {}.", p("name"), p("table"))
            }
            NoteKind::DropIndex => format!("Dropping index {} of {}.", p("name"), p("table")),
            NoteKind::DropSequence => format!("Dropping sequence {} loses its counter.", p("name")),
            NoteKind::DropMatview => {
                format!("Dropping materialized view {} deletes its data.", p("name"))
            }
            NoteKind::DropView => format!("Dropping view {}.", p("name")),
            NoteKind::ViewAgain => format!(
                "Dropping {} and creating it again removes the privileges granted on it in B; privileges are not synced.",
                p("name")
            ),
            NoteKind::ViewsAgain => format!(
                "Views dropped and created again with it, losing their privileges in B (privileges are not synced): {}.",
                p("views")
            ),
            NoteKind::VirtualTable => format!("Virtual table {} is left out.", p("name")),
            NoteKind::TableUnreadable => {
                format!("Table {} is left out: {}", p("name"), p("reason"))
            }
            NoteKind::DropTrigger => format!("Dropping trigger {}.", p("name")),
            NoteKind::NotNull => format!(
                "Column {} becomes NOT NULL: applying fails when {} holds NULL in it.",
                p("name"),
                p("table")
            ),
        };
        match self.params.get("side") {
            Some(side) => format!("{side}: {text}"),
            None => text,
        }
    }
}
