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
- Clicking a database moves the shown query tab to it, as with MySQL. Clicking a schema also sets the tab's schema ([Tab schema](#tab-schema)).
- Double-clicking a table or view opens a query tab with `SELECT * FROM "schema"."table" LIMIT 100;` and runs it (the schema is written even for `public`). That tab runs in the table's database.
- The right-click menus are listed in [Menus at a glance](#menus-at-a-glance).

## Running SQL

Running works as in [Running queries](03-query.md). Results come in **Result 1, 2…** tabs with a **Log** tab.

- Statements are split on `;` as psql does, except inside parentheses, `'…'` (with `''` inside), `E'…'` (with backslash escapes), `"…"`, dollar quotes (`$$…$$`, `$tag$…$tag$`), and comments (`--`, and nestable `/* */`). So a `$$` function body or a `BEGIN ATOMIC … END` body can be pasted and run as it is.
- `SELECT` (and statements with `RETURNING`) shows a grid; other statements show how many rows they changed.
- A server error shows its SQLSTATE code and message, plus `DETAIL`, `HINT`, and position when there are any.
- psql commands (lines starting with `\`, such as `\dt`, `\d table`, `\c db`, `\l`) are not SQL and do not run. The error says what to use instead; for example, instead of `\c`, choose the database in the sidebar.
- `COPY … FROM STDIN` and `COPY … TO STDOUT` do not run in a query tab (**Restore…** reads `COPY … FROM stdin` blocks).
- Server notices such as `RAISE NOTICE` (NOTICE, WARNING, INFO) appear under their statement in the **Log** tab (up to 100 per statement).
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

### What carries over between runs

- A run uses one connection. Within that run, `BEGIN … COMMIT`, temporary tables, and `SET` carry through.
- When the run ends, the connection is reset. `SET`, temporary tables, and prepared statements do not carry over, and a transaction still open is **rolled back** (`Transaction rolled back` in the result bar). Turn on [Keep session](#keep-session) to keep them.
- Paging and **Count** run the statement again on its own.
- Each database gets its own connections (up to 4 per database). **Disconnect** closes them all.

## Tab schema

The card header chip of a PostgreSQL tab has three parts: **connection | database | schema**.

- The schema part defaults to the server's setting (`search_path`). Picking a schema puts it first in `search_path` for the tab's runs, so its tables work by bare name.
- Clicking a schema in the sidebar sets it too. Changing the database goes back to the default.
- Paging, Count, result export, and completion follow the schema. Restored tabs keep it.

## Keep session

![Card header: the connection | database | schema chip, the open-transaction indicator with Commit, Rollback and Keep session](../images/pg-session.png)

Turning on **Keep session** in the card header gives the tab a connection of its own. A transaction, `SET`, and temporary tables carry over between runs.

- While a transaction is open, the header shows `Transaction open` with **Commit** and **Rollback**.
- While it is open, result editing and result export are off (they would run on another connection).
- Turning it off, closing the tab, moving it to another database, disconnecting, or quitting closes the connection and rolls back. With a transaction open, DBique asks first.
- **Stop** closes the connection. If the server dropped it, the next run opens a new one and shows `Session lost`.

## Production and Read-only

The switches work as for the other engines ([Getting started](01-start.md)).

- **Production**: a confirmation appears before a statement that writes. Reading statements are `SELECT` (without `INTO`, `FOR UPDATE`, or `FOR SHARE`), a `WITH` that does not write, `VALUES`, `TABLE`, `SHOW`, and `EXPLAIN` (`EXPLAIN ANALYZE` counts as the statement it explains). `SET`, `RESET`, `DO`, `CALL`, `COPY`, `LISTEN`, `NOTIFY`, `VACUUM`, `ANALYZE`, `LOCK`, `PREPARE`, `EXECUTE`, and anything unrecognized count as writes. Query history is not recorded.
- **Read-only**: writing statements are refused before they run. The connections are also opened read-only (`default_transaction_read_only=on`), so the server refuses a write that gets past the check (a `SELECT` calling a function that changes data, for example). This guards against mistakes, not intent: changing the setting within a run, as in `SELECT set_config('default_transaction_read_only', 'off', false)`, lifts it for the rest of that run (it is back on for the next). If writes must be impossible, connect as a user that can only read.

## Menus at a glance

| Row                     | Menu                                                                                                                   |
| ----------------------- | ---------------------------------------------------------------------------------------------------------------------- |
| Connection              | **Server info**, **Activity**, **Roles**                                                                               |
| Database                | **Dump…**, **Restore…**, **Notifications**, **Extensions**                                                             |
| Schema                  | **Compare with…**                                                                                                      |
| Table                   | **Table info**, **Generate**, **Count rows**, **Export**, **Import CSV…**, **Rename…**, **Truncate table…**, **Drop…** |
| View, materialized view | **Table info**, **Generate**, **Count rows**, **Export**, **Rename…**, **Drop…**, **Refresh materialized view…**       |
| Foreign table           | **Table info**, **Generate**, **Count rows**, **Export**, **Import CSV…**, **Rename…**, **Drop…**                      |

- Actions that change something ask first on a **Production** connection and are off on a **Read-only** one. **Drop** and **Truncate table** ask you to type the name.
- An action that waits more than 10 seconds for a lock fails with the server's reason (another transaction holds the table).

## Table tools

![Table info panel](../images/pg-table-info.png)

- **Table info**: columns (type, NOT NULL, default, identity, generated), indexes, constraints, triggers, partitions, foreign keys that point at the table, estimated rows and size, and the DDL. **Count rows** is an exact `count(*)` (30 s limit).
- **Generate**: puts a SELECT, INSERT, UPDATE, DELETE, or CREATE statement in the editor, without running it. Values are `?`.
- **Drop…** runs without `CASCADE`, so the server refuses and names the objects that depend on it.
- **Refresh materialized view…** runs its query again and replaces the rows. The view cannot be read meanwhile; you can cancel.

## Result editing and the grid menu

- A plain `SELECT` from one table that includes the whole primary key (or, without one, a NOT NULL unique key) can be edited. Editing and applying work as for MySQL ([Viewing results](04-results.md)). Apply is one transaction: if anything fails, nothing changes.
- Views, joins, subqueries, `WITH`, `UNION`, and results missing the key are read-only, with the reason shown. Generated columns and `GENERATED ALWAYS` identity columns cannot be edited.
- The grid's right-click menu matches MySQL's: Copy (TSV, CSV, JSON, Markdown, SQL INSERT/UPDATE/DELETE), **Filter**, **Follow foreign key**, **Referencing rows** ([MySQL tools](06-mysql-tools.md#result-grid-right-click-menu)). Names are case-sensitive.
- A join that uses the same table twice (a self join) cannot tell which side a column is from, so it is not editable, Copy as UPDATE/DELETE is not offered, and Follow foreign key is not offered on a column that appears twice.

## Export and CSV import

- Table menu **Export**: CSV, JSON, SQL INSERT. SQL is schema-qualified `INSERT`s of 500 rows; generated columns are left out and `GENERATED ALWAYS` identity uses `OVERRIDING SYSTEM VALUE`.
- The result's **Export ▾** (CSV, JSON, Excel, up to 1,000,000 rows) runs the statement again in a read-only transaction. A writing statement cannot be exported.
- **Import CSV…**: the steps are MySQL's ([MySQL tools](06-mysql-tools.md#import-csv)). The server converts values to the column types, and a value too long fails instead of being cut. The whole import is one transaction: one bad line rolls everything back, and the error names the line.

## Server info and activity

- **Server info**: version, uptime, connections, key settings (`shared_buffers`, `work_mem`, and so on), and all settings. Database sizes load in the **Databases** view.
- **Activity**: connections from `pg_stat_activity` (up to 1000). **Cancel query** stops the statement only (`pg_cancel_backend`); **Terminate** ends the connection (`pg_terminate_backend`). Both ask first. DBique's own connections are marked and cannot be clicked.

## Roles

The connection menu's **Roles** shows the roles and, for the one you pick, its attributes, memberships, and privileges (databases, and schemas and tables of the current database). Privileges include those inherited and those of `PUBLIC`.

- **New role…**: name, login, password, attributes, member of. The SQL is shown before it runs (password as `***`). The password is sent as a SCRAM hash, as psql's `\password` does, so it never reaches the server log.
- **Drop role…**: you type the name.

## Extensions

The database menu's **Extensions** shows installed extensions (name, version, schema) and those you can install. **Create…** can pick a schema; **Drop…** asks you to type the name (no `CASCADE`).

## Notifications (LISTEN/NOTIFY)

In the database menu's **Notifications**, type channels separated by commas and click **Listen** to `LISTEN` on a connection of its own. Put a name holding a comma in double quotes, like `"a,b"`, writing a double quote inside it as `""`.

- Received notifications (time, channel, sender pid, payload) are kept, newest 1000.
- Below, type a channel and payload and click **Notify** to send `pg_notify`.
- Listening stops on **Stop**, when the tab is hidden or closed, or after 10 minutes.

## Schema compare and sync

From a schema's **Compare with…**, pick another PostgreSQL connection, database, and schema to compare the two schemas' `CREATE` statements side by side. It compares tables (columns, constraints, indexes), views, materialized views, and sequences.

- **Sync** lists, item by item, the script that makes B (right) like A (left). Items that delete something or can lose values (drops, shortening a type) are red and start unticked.
- Apply is one transaction: if anything fails, nothing changes. If B changed since the comparison, the apply is refused and you compare again.
- Not synced: comments, triggers, privileges, owners, enum and domain types, partitioned and foreign tables, and column order. A view that is recreated loses the privileges granted on it in B.

## Dump and restore

DBique builds these itself, without PostgreSQL's `pg_dump`.

- **Dump…**: pick schemas, content (structure and data, structure only, data only), `DROP … IF EXISTS`, triggers, and procedures and functions, then save a `.sql` file. Rows are read from one snapshot and written as `INSERT`s. The file restores with DBique's **Restore…** and with `psql -f`.
- For a data-only dump, **Skip triggers and foreign key checks while loading** (`session_replication_role = replica`, on by default) lets the rows load into tables whose foreign keys form a cycle. Restoring it needs a superuser.
- Not dumped: owners, privileges, range and base types, aggregates, rules, policies, foreign tables.
- **Restore…**: after you pick a `.sql` file, it shows the statement count and the objects the file creates, drops, and loads rows into. Objects that `UPDATE`, `ALTER`, `GRANT … ON`/`REVOKE … ON`, and a `DELETE` with a `WHERE` change are listed under **Changed**; a `DELETE` without a `WHERE` is listed as dropped. The same goes for `INSERT`, `UPDATE`, and `DELETE` inside a `WITH`. A `DO` block and a `CALL` are listed as `DO` and `CALL name` without what they change; functions called from a `SELECT` are not listed. Restore into the current database or a new one; you can choose **Continue on errors**. `COPY … FROM stdin` blocks from `pg_dump` are read too. Statements such as `\connect`, `CREATE DATABASE`, roles (role membership `GRANT`/`REVOKE` too), tablespaces, and database and tablespace privileges do not run.
- On a **Production** connection, a file that drops something restores only after you type the database name.

## Completion and AI

- Completion suggests tables, views, and columns (with types) of the tab's database, and PostgreSQL keywords and functions. Tables of `public` are offered by name, those of other schemas as `schema.table`, and after `schema.` you get that schema's tables. Names with capitals, and names that are keywords, are quoted as `"…"`. Only names are read, never values.
- The AI assistant knows the schemas, tables, views, and columns with types of the tab's database (no row data) and writes PostgreSQL SQL. See [AI assistant](09-ai.md).

## Next steps

- [Viewing results](04-results.md)
- [Settings](10-settings.md)
