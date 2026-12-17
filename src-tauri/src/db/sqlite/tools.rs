//! SQLite tools behind the context menus and panels. SQL names are quoted `"…"` (a `"` inside
//! doubled), strings `'…'` (a `'` inside doubled), BLOBs `X'…'`.

pub mod alter;
pub mod database;
pub mod dump;
pub mod edit;
pub mod sync;
pub mod table;
pub mod transfer;
