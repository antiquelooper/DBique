# PostgreSQL

The connection fields (host, port, user, password, TLS, SSH) and running SQL are the same as MySQL's. Two things differ:

- There is one more level, the **schema**, between a database and its tables (database › schema › table).
- One connection cannot move to another database (there is no `USE`), so DBique connects to each database separately.

## Creating a PostgreSQL connection

1. Click **New connection** and choose **PostgreSQL** as the engine. The port changes to `5432` (a port you typed is left alone).
2. Enter the host, port, username, and password.
3. **Database** is the database to connect to first. Left blank, it is the database named after the user, as in psql (`postgres` if the username is blank too).
4. Click **Test**, then **Save**.

- The password and the SSH password or key passphrase are kept only in the keyring. Exporting, importing, and duplicating work as for MySQL.
- Supported logins are passwords (SCRAM-SHA-256, MD5) and `trust`. Client certificates are not supported, so a server that requires one refuses with its own error (`connection requires a valid client certificate`). GSSAPI/Kerberos and SSPI give an error that the login is not supported. Give such users a `scram-sha-256` or `md5` login in `pg_hba.conf`.
- With **TLS** off, the connection is not encrypted (DBique does not quietly switch to TLS like psql's `prefer`). With it on, the connection fails if the server does not offer TLS, and the server certificate is checked against the system's trusted roots or the CA file you chose. **Skip certificate verification** works as for the other engines ([Getting started](01-start.md)).
- When the server refuses the connection (wrong password, missing database, a `pg_hba.conf` rule), you see its own error message. The password never appears in errors.

## Sidebar

- Expanding the connection lists the databases you can connect to, in name order (template databases left out).
- Expanding a database lists its schemas. System schemas (`pg_catalog`, `information_schema`, `pg_toast`, and temporary ones) are left out.
- Expanding a schema lists its tables, views, materialized views, and foreign tables in name order. A partitioned table shows only the parent.
- The name filter matches at every level (database, schema, table), ignoring case (only lists you have expanded once are searched).
- Clicking a database moves the connection's query tab to it, as with MySQL. Clicking a schema only expands or collapses it. Names in a query follow the server's `search_path` (usually `public`), so write tables of other schemas as `schema.table`.
- Double-clicking a table or view opens a query tab with `SELECT * FROM "schema"."table" LIMIT 100;` and runs it (the schema is written even for `public`). That tab runs in the table's database.
- The right-click menus have only the items every engine has: **New query tab**, **Edit**, **Duplicate**, **Delete**, and **Refresh** on the connection, **New query tab** and **Refresh** on a database, **Refresh** on a schema, **Open in tab** and **Copy name** on tables and views. There are no MySQL tools yet (server tools, table info, export, import, result editing). Results are read-only.

## Running SQL

Running works as in [Running queries](03-query.md). Results come in **Result 1, 2…** tabs with a **Log** tab.

- Statements are split on `;` as psql does, except inside parentheses, `'…'` (with `''` inside), `E'…'` (with backslash escapes), `"…"`, dollar quotes (`$$…$$`, `$tag$…$tag$`), and comments (`--`, and nestable `/* */`). So a `$$` function body or a `BEGIN ATOMIC … END` body can be pasted and run as it is.
- `SELECT` (and statements with `RETURNING`) shows a grid; other statements show how many rows they changed.
- A server error shows its SQLSTATE code and message, plus `DETAIL`, `HINT`, and position when there are any.
- psql commands (lines starting with `\`, such as `\dt`, `\d table`, `\c db`, `\l`) are not SQL and do not run. The error says what to use instead; for example, instead of `\c`, choose the database in the sidebar.
- `COPY … FROM STDIN` and `COPY … TO STDOUT` are not supported.
- **Explain current** runs the statement with `EXPLAIN` in front and shows the plan as a grid (`QUERY PLAN`). `ANALYZE` is not added, so the statement itself does not run. A statement that already starts with `EXPLAIN` runs as it is, so your own `EXPLAIN ANALYZE` does run the statement.
- **Stop** sends the server a cancel request (it works over an SSH tunnel too). The statement is logged as `Cancelled`, and the statements after it do not run, even with **Continue on errors**.
- **Format query** (`Alt+Shift+F` by default) lays out the text by PostgreSQL's rules.
- Shortcuts are in the **PostgreSQL** group in **Settings → Keyboard** ([Settings](10-settings.md)); the default keys are the same as MySQL's.

### Values

- `smallint` and `integer` show as numbers. `bigint` too, but beyond 2^53 it shows as text.
- `real` and `double precision` are numbers (`NaN` and `Infinity` as text); `numeric` shows as text.
- `boolean` shows as `true`/`false`, `bytea` as `0x…` hex, NULL as `NULL`.
- Every other type (text, `uuid`, dates and times, `interval`, `json`, `jsonb`, arrays, enums, ranges, `inet`, extension types, and so on) shows as PostgreSQL writes it out. `timestamptz` is shown in the session's time zone (`TimeZone`).
- Columns with the same name (`a.id`, `b.id`) are all shown.

### Pages and Count

- Reading statements (`SELECT`, `WITH … SELECT`, `VALUES`, `TABLE`) are fetched one page at a time (100 rows by default). The next page runs the statement again and skips the earlier rows, so your own `LIMIT` and `ORDER BY` are kept. If the data changes between pages, rows may shift.
- Writing statements (`INSERT … RETURNING`, a `WITH` that writes, and the like) are not paged, since running them again would write again: up to 1000 rows are shown, and `Truncated: only the first N rows are shown` tells you if there were more.
- **Count** counts all rows of a reading statement with `SELECT count(*) FROM (…)`. After 30 seconds the server stops it with an error.

### One set of connections per database

DBique connects to a database the first time it is used.

- Each database gets up to 4 connections; when all are busy, the next task waits. Expanding many databases opens that many more server connections (databases × up to 4). A connection unused for more than 5 minutes is closed, and an idle one sends a TCP keepalive every 30 seconds so a connection a firewall dropped is noticed.
- A run keeps one connection from start to end, so `BEGIN … COMMIT`, temporary tables, and `SET` carry through one run. A long query does not block the sidebar, which uses another connection.
- When a run ends, its connection is reset (`DISCARD ALL`), so `SET`, temporary tables, and prepared statements (`PREPARE`) do not carry over. To use them together, select the statements and run the selection, or use **Run all**.
- A transaction still open when the run ends (a `BEGIN` with no `COMMIT`, or one stopped by an error) is **rolled back**. The Log says so, and the right end of the result toolbar shows `Transaction rolled back`. Run `BEGIN` through `COMMIT` in one run to keep the changes. A run you **Stop** is rolled back too.
- Paging and **Count** run the statement again on their own, so they cannot see a temporary table made by an earlier statement.
- A connection dropped by a server restart or network failure is replaced the next time it is needed. **Disconnect** closes the connections of every database. There is one SSH tunnel per connection; all its database connections go through it.

## Production and Read-only

The switches work as for the other engines ([Getting started](01-start.md)).

- **Production**: a confirmation appears before a statement that writes. Reading statements are `SELECT` (without `INTO`, `FOR UPDATE`, or `FOR SHARE`), a `WITH` that does not write, `VALUES`, `TABLE`, `SHOW`, and `EXPLAIN` (`EXPLAIN ANALYZE` counts as the statement it explains). `SET`, `RESET`, `DO`, `CALL`, `COPY`, `LISTEN`, `NOTIFY`, `VACUUM`, `ANALYZE`, `LOCK`, `PREPARE`, `EXECUTE`, and anything unrecognized count as writes. Query history is not recorded.
- **Read-only**: writing statements are refused before they run. The connections are also opened read-only (`default_transaction_read_only=on`), so the server refuses a write that gets past the check (a `SELECT` calling a function that changes data, for example). This guards against mistakes, not intent: changing the setting within a run, as in `SELECT set_config('default_transaction_read_only', 'off', false)`, lifts it for the rest of that run (it is back on for the next). If writes must be impossible, connect as a user that can only read.

## Completion and AI

- Completion suggests tables, views, and columns (with types) of the tab's database, and PostgreSQL keywords and functions. Tables of `public` are offered by name, those of other schemas as `schema.table`, and after `schema.` you get that schema's tables. Names with capitals, and names that are keywords, are quoted as `"…"`. Only names are read, never values.
- The AI assistant knows the schemas, tables, views, and columns with types of the tab's database (no row data) and writes PostgreSQL SQL. See [AI assistant](09-ai.md).

## Next steps

- [Viewing results](04-results.md)
- [Settings](10-settings.md)
