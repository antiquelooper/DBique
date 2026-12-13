//! PostgreSQL tools behind the context menus and panels. SQL names are quoted with
//! `quote_ident` (`"…"`), strings with `''`, `bytea` as `'\x…'`.

pub mod ddl;
pub mod dump;
pub mod edit;
pub mod roles;
pub mod server;
pub mod sources;
pub mod sync;
pub mod table;
pub mod transfer;
