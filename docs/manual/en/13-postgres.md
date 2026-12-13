# PostgreSQL

DBique connects to a PostgreSQL server: you browse its databases, schemas, and tables in the sidebar and run SQL in a query tab the same way as with MySQL. The connection fields (host, port, user, password, TLS, SSH) are the same as MySQL's too. Two things differ from MySQL:

- There is one more level, the **schema**, between a database and its tables (database › schema › table).
- One connection cannot move to another database (there is no `USE`), so DBique connects to each database separately.

## Creating a PostgreSQL connection

1. Click **New connection** and choose **PostgreSQL** as the engine. The port changes to its default, `5432` (a port you typed yourself is left alone).
2. Enter the host, port, username, and password.
3. **Database** is the database to connect to first. Left blank, it is the database named after the user, as in psql (`postgres` if the username is blank too).
4. Click **Test** to connect to that database and check it, then **Save**.

- The password and the SSH password or key passphrase are kept only in the operating system keyring, as for the other engines. Exporting, importing, and duplicating connections work as for MySQL.
- Supported logins are passwords (SCRAM-SHA-256, MD5) and `trust`, which needs none. Client certificates are not supported, so a server that requires one refuses with its own error (`connection requires a valid client certificate`). If it asks for GSSAPI/Kerberos or SSPI, an error says the login is not supported. Give such users a password login (`scram-sha-256` or `md5`) in the server's `pg_hba.conf`.
- With **TLS** off, the connection is not encrypted (DBique does not quietly switch to TLS the way psql's `prefer` does). With it on, the connection fails if the server does not offer TLS, and the server certificate is checked against the system's trusted roots or the CA file you chose. **Skip certificate verification** works as for the other engines ([Getting started](01-start.md)).
- When the server refuses the connection (a wrong password, a database that does not exist, a `pg_hba.conf` rule), you see the server's own error message. The password never appears in errors.
- The **SSH** section and the switches in the **Options** section (Production, Read-only, Record query history) work as for MySQL. Switching the engine away and back keeps what you typed.

## Sidebar

- Expanding the connection lists the databases you can connect to, in name order (template databases are left out).
- Expanding a database lists its schemas. System schemas (`pg_catalog`, `information_schema`, `pg_toast`, and the temporary ones) are left out.
- Expanding a schema lists its tables, views, materialized views, and foreign tables in name order. A partitioned table shows only the parent; its partitions are hidden.
- The name filter matches at every level (database, schema, table), ignoring case (only lists you have expanded once are searched).
- Clicking a database moves the connection's query tab to it, as with MySQL. A schema is only a level in between: clicking it just expands or collapses it. Names in a query follow the server's `search_path` (usually `public`), so write tables of other schemas as `schema.table`.
- Double-clicking a table or view opens a query tab with `SELECT * FROM "schema"."table" LIMIT 100;` and runs it (the schema is written even for `public`). That tab runs in the table's database.
- The right-click menus have only the items every engine has: **New query tab**, **Edit**, **Duplicate**, **Delete**, and **Refresh** on the connection, **New query tab** and **Refresh** on a database, **Refresh** on a schema, **Open in tab** and **Copy name** on tables and views. There are no MySQL tools yet (server info, process list, users, dump and restore, schema comparison), and no table info, export, import, or result editing: PostgreSQL results are read-only.

## Running SQL

Running works as described in [Running queries](03-query.md): `Ctrl+Enter` runs the statement under the cursor (it is lightly highlighted), a selection runs only its statements, **Run all** runs them top to bottom, and **Continue on errors** keeps going after a failed statement. Results come in **Result 1, 2…** tabs with a **Log** tab, as with MySQL.

- Statements are split on `;` as psql does, except inside parentheses, `'…'` (with `''` inside), `E'…'` (with backslash escapes), `"…"`, dollar quotes (`$$…$$`, `$tag$…$tag$`), and comments (`--`, and `/* */`, which can nest). So a function body in `$$` can be pasted and run as it is. A standard SQL function body (`BEGIN ATOMIC … END`) is one statement too.
- `SELECT` (and statements with `RETURNING`) shows a grid; other statements show how many rows they changed.
- A server error shows its SQLSTATE code and the server's message, plus its `DETAIL`, `HINT`, and position in the statement when there are any.
- psql commands (lines starting with `\`, such as `\dt`, `\d table`, `\c db`, `\l`) are not SQL and do not run. The error says what SQL or step to use instead; for example, instead of `\c`, choose the database in the sidebar.
- `COPY … FROM STDIN` and `COPY … TO STDOUT` are not supported.
- **Explain current** runs the statement with `EXPLAIN` in front and shows the plan as a grid (`QUERY PLAN`). `ANALYZE` is not added, so the statement itself does not run. A statement that already starts with `EXPLAIN` runs as it is (so an `EXPLAIN ANALYZE` you write yourself does run the statement).
- **Stop** sends the server a cancel request for the running statement. It is logged as `Cancelled`, and the statements after it do not run, even with **Continue on errors**. This works over an SSH tunnel too.
- **Format query** (`Alt+Shift+F` by default) lays out the text by PostgreSQL's rules.
- Shortcuts have their own **PostgreSQL** group in **Settings → Keyboard** ([Settings](10-settings.md)); the default keys are the same as MySQL's.

### Values

- `smallint` and `integer` show as numbers. `bigint` does too, but beyond 2^53 it shows as text, so no digit is lost.
- `real` and `double precision` are numbers (`NaN` and `Infinity` show as text); `numeric` shows as text so no digit is lost.
- `boolean` shows as `true`/`false`, `bytea` as `0x…` hex, NULL as `NULL`.
- Every other type (text, `uuid`, dates and times, `interval`, `json`, `jsonb`, arrays, enums, ranges, `inet`, types from extensions, and so on) shows as PostgreSQL writes it out. `timestamptz` is shown in the server session's time zone (`TimeZone`).
- Columns with the same name (`a.id`, `b.id`) are all shown.

### Pages and Count

- Reading statements (`SELECT`, `WITH … SELECT`, `VALUES`, `TABLE`) are fetched one page at a time (100 rows by default). The next page runs the statement again and skips the earlier rows, so your own `LIMIT` and `ORDER BY` are kept exactly. If the data changes between pages, rows may shift.
- Writing statements (`INSERT … RETURNING`, a `WITH` that writes, and the like) are not paged, since running them again would write again: up to 1000 rows are shown, and `Truncated: only the first N rows are shown` tells you if there were more.
- **Count** counts all rows of a reading statement with `SELECT count(*) FROM (…)`. After 30 seconds the server stops it with an error.

### One set of connections per database

A PostgreSQL connection cannot move to another database, so DBique keeps separate connections for each database and connects the first time that database is used.

- Each database gets up to 4 connections. When all 4 are busy, the next task waits until one is free. Expanding many databases opens that many more server connections (number of databases × up to 4). A connection unused for more than 5 minutes is closed (checked while you use the app), and a quiet connection sends a TCP keepalive after 30 seconds so a connection a firewall dropped silently is noticed.
- A run keeps one connection from start to end, so `BEGIN … COMMIT`, temporary tables, and `SET` carry through one run. A long query does not block the sidebar, which uses another connection.
- When a run ends, its connection is reset (`DISCARD ALL`), so `SET`, temporary tables, and prepared statements (`PREPARE`) do not carry over to the next run. To use them together, select the statements and run the selection, or use **Run all**.
- A transaction still open when the run ends (a `BEGIN` with no `COMMIT`, or a transaction stopped by an error) is **rolled back**, and its changes are not saved. The Log says so, and the right end of the result toolbar shows `Transaction rolled back`. Run `BEGIN` through `COMMIT` in one run to keep the changes. A run you **Stop** has its transaction rolled back too.
- Paging and **Count** also run the statement again on their own, so they cannot see a temporary table made by an earlier statement.
- A connection dropped by a server restart or a network failure is thrown away and replaced the next time it is needed. **Disconnect** closes the connections of every database. There is one SSH tunnel per connection, and all its database connections go through it.

## Production and Read-only

The switches in the connection dialog (Production, Read-only, Record query history) work as for the other engines ([Getting started](01-start.md)).

- **Production**: a confirmation appears before a statement that writes. Reading statements are `SELECT` (without `INTO`, `FOR UPDATE`, or `FOR SHARE`), a `WITH` that does not write, `VALUES`, `TABLE`, `SHOW`, and `EXPLAIN` (`EXPLAIN ANALYZE` counts as the statement it explains). `SET`, `RESET`, `DO`, `CALL`, `COPY`, `LISTEN`, `NOTIFY`, `VACUUM`, `ANALYZE`, `LOCK`, `PREPARE`, and `EXECUTE` count as writes, and so does anything DBique does not recognize. Query history is not recorded.
- **Read-only**: writing statements are refused before they run. The connections are opened read-only as well (`default_transaction_read_only=on`), so the server refuses a write that gets past the check (calling a function that changes data from a `SELECT`, for example). This guards against mistakes, not against intent: changing the setting within a run, as in `SELECT set_config('default_transaction_read_only', 'off', false)`, lifts it for the rest of that run (it is back on for the next run). If writes must be impossible, connect as a user that can only read.

## Completion and AI

- The editor suggests the tables, views, and columns (with their types) of the tab's database, and PostgreSQL keywords and functions. Tables of the `public` schema are offered by name, those of other schemas as `schema.table`, and after `schema.` you get that schema's tables. Names with capitals, and names that are keywords, go in quoted as `"…"`. Only names are read, never values.
- The AI assistant knows the schemas, tables, views, and columns with their types of the tab's database (no row data) and writes PostgreSQL SQL. **Run** on its answers runs the query the same way as the editor, and **Stop** stops it. See [AI assistant](09-ai.md).

## Next steps

- What the results look like: [Viewing results](04-results.md)
- Shortcuts: [Settings](10-settings.md)
