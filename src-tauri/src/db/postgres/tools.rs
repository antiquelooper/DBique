//! PostgreSQL tools behind the context menus and panels. SQL names are quoted with
//! `quote_ident` (`"…"`), strings with `''`, `bytea` as `'\x…'`.

pub mod ddl;
pub mod roles;
pub mod server;
pub mod table;
