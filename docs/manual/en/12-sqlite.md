# SQLite

A SQLite database is a single file, not a server. There is no host, port, user, password, TLS, or SSH.

## Creating a SQLite connection

1. Click **New connection** and choose **SQLite** as the engine. Only Name, Folder, and **Database file** remain.
2. Choose the file on the **Database file** row:
   - **Open…**: pick an existing file. The dialog lists `*.db`, `*.sqlite`, `*.sqlite3`, and `*.db3` files and can switch to all files.
   - **New…**: creates an empty file where you choose. If a file is already there, it is used as it is, not emptied.
   - You can also type or paste an absolute path.
3. If Name is empty, it gets the file's name without its extension.
4. Click **Test**, then **Save**.

- The **SSH** section cannot be opened. The switches in **Options** work as for the other engines.
- Switching the engine away and back keeps what you typed. Saving a SQLite connection drops the fields SQLite does not use.
- There is no password, so nothing is stored in the keyring.
- An export file holds the path as it is (and the attached files' paths). On another computer the file must be at the same path. An imported connection with the same name and file as an existing one is skipped.

### Attaching other files

Files in **Attached databases** are attached with `ATTACH`, in list order, every time the connection opens (runs, sidebar, tools, Test). Queries name their tables `schema.table`.

1. Click **Attach…** and pick a file. The schema name comes from the file's name without its extension.
2. You can change the schema name: letters, digits and `_`, not starting with a digit, and not `main`, `temp` or a name already used (case ignored). Up to 10 files.
3. **Remove** takes a file off the list; the file itself stays.

- A missing attached file is not created: the connection fails with an error naming that file.
- A Read-only connection opens attached files read-only too. The name check and safety settings ([Safety of a received file](#safety-of-a-received-file)) apply to them as well.
- Duplicating, exporting and importing the connection keep the list.

### Missing files are never created

The path is checked when DBique opens the file, not when you save. If there is no file at the path, DBique does **not** create one and shows an error with the path, so a typo never leaves an empty database behind. A new file is created only with **New…**. A file that is not a SQLite database gives `file is not a database`.

## Sidebar

- Expanding the connection also expands `main`; its tables and views follow in name order. SQLite's internal tables (`sqlite_…`) are left out. Attached databases follow `main` under their schema names.
- Hovering over the connection shows the file's full path where other connections show `host:port`. The connection chip in the editor card header shows the file's name; hover for the full path.
- Double-clicking a table or view opens a query tab with `SELECT * FROM "table" LIMIT 100;` (`"schema"."table"` in an attached database) and runs it.
- Right-click menus: `main` and each attached database have the database tools (see [Database info and upkeep](#database-info-and-upkeep) and [Schema compare and sync](#schema-compare-and-sync)); tables and views have the table tools, export and import. Each tool works on that database. [Dump and restore](#dump-and-restore) is on `main` only.

## Running SQL

Running works as in [Running queries](03-query.md). Results come in **Result 1, 2…** tabs with a **Log** tab.

- Statements are split on `;`, except inside `'…'`, `"…"`, `` `…` ``, `[…]`, and comments (`--`, `/* */`). `#` is not a comment, and there is no `DELIMITER`. A `CREATE TRIGGER … BEGIN … END;` is one statement.
- `SELECT` (and `INSERT … RETURNING` and the like) shows a grid; other statements show how many rows they changed.
- Values are shown as SQLite stored them, not by the declared type: integers as numbers (beyond 2^53 as text), reals as numbers, text as text, BLOBs as `0x…` hex, NULL as `NULL`. Dates show as stored.
- Reading statements (`SELECT`, `WITH … SELECT`, `VALUES`, reading `PRAGMA`s, `EXPLAIN`) are fetched one page at a time (100 rows by default). The next page runs the statement again and skips the earlier rows, so your own `LIMIT` and `ORDER BY` are kept. If the data changes between pages, rows may shift, and later pages are slower.
- Writing statements (`INSERT … RETURNING` and the like) are not paged, since running them again would write again: up to 1000 rows are shown, and `Truncated: only the first N rows are shown` tells you if there were more.
- **Count** counts all rows of a `SELECT`, `WITH`, or `VALUES` statement with `SELECT COUNT(*) FROM (…)`. It gives up after 30 seconds.
- **Explain current** runs `EXPLAIN QUERY PLAN` and shows the plan as a grid (`id`, `parent`, `detail`). The statement itself does not run.
- A statement you **Stop** is logged as `Cancelled`, and the statements after it do not run, even with **Continue on errors**.
- sqlite3 shell commands such as `.tables` or `.schema` are not SQL and do not run. The error suggests SQL instead, for example `SELECT name FROM sqlite_schema WHERE type='table'` or `PRAGMA table_info(<table>)`.
- If another program is writing to the file, DBique waits about 5 seconds (a little over 7 on Windows), then fails with `database is locked`.
- Foreign key constraints are on (the sqlite3 shell has them off by default), so a write that works in the shell can fail with `FOREIGN KEY constraint failed`. To turn them off, run `PRAGMA foreign_keys = OFF;` first in the same run.
- **Format query** (`Alt+Shift+F` by default) lays out the text by SQLite's rules.
- Shortcuts are in the **SQLite** group in **Settings → Keyboard** ([Settings](10-settings.md)); the default keys are the same as MySQL's.

### Each run opens the file anew

DBique opens the file for each run and closes it when the run ends, so a long query never blocks the sidebar. Within one run all statements share the connection; between runs nothing is kept.

- Temporary tables (`CREATE TEMP TABLE`), files attached by an `ATTACH` statement, and `PRAGMA` settings last only for the run that made them. To use them, select the statements and run the selection, or use **Run all**. For a file you always use, add it to the connection's [attached databases](#attaching-other-files).
- A transaction still open when the run ends (a `BEGIN` with no `COMMIT`) is **rolled back**. The Log says so, and the right end of the result toolbar shows `Transaction rolled back`. Run `BEGIN` through `COMMIT` in one run to keep the changes. A transaction is also rolled back when a statement in it fails and the run stops, or when you press **Stop**.
- Paging and **Count** run the statement again on their own, so they cannot see a temporary table made by an earlier statement.
- To carry them over between runs, turn on [Keep session](#keep-session).

### Safety of a received file

A file you received may hold views or triggers written by someone else. DBique opens every file with extension loading off, `trusted_schema` off, and SQLite's defensive mode on, so its views and triggers cannot call unsafe functions or damage the schema. A file whose schema holds names that are not valid UTF-8 is refused with an error. So is such a file attached with `ATTACH` in a script: the statement fails and the file is detached again.

## Keep session

Turning on **Keep session** in the card header gives the tab a connection of its own to the file. A transaction, temporary tables, attached files, and `PRAGMA` settings carry over between runs. The connection opens on the first run, and the toggle is restored with the tab.

- Paging, **Count**, and result **Export** run on that connection too, so they see its temporary tables and uncommitted rows.
- While a transaction is open, the header shows `Transaction open` with **Commit** and **Rollback**. It follows the connection's actual state: **Stop** on a writing statement makes SQLite roll back the whole transaction (`Transaction rolled back` in the Log), and the indicator goes away. Stopping a reading statement leaves the transaction open.
- A Commit that fails (a deferred foreign key violation, another program's lock) shows an error, and the transaction is rolled back.
- While a transaction is open, result editing is off (it would run on another connection).
- A write transaction holds the file's write lock. Until it ends, writes from other tabs, the sidebar, tools, and other programs wait and then fail with `database is locked`.
- Turning it off, closing the tab, disconnecting, saving the connection, quitting, or restarting for an update closes the connection and rolls back. With a transaction open, DBique asks first. The next run opens a new connection and shows `Session lost` if the one in use was closed.
- Production confirmations and Read-only refusals work as before. The connection opens with the same safety settings as any other (read-only, defensive mode, and so on).

## Production and Read-only

The switches work as for the other engines ([Getting started](01-start.md)).

- **Production**: a confirmation appears before a statement that writes. Reading statements are `SELECT`, a `WITH` that does not write, `VALUES`, `EXPLAIN`, and `PRAGMA`s that only report (`table_info`, `index_list`, `foreign_key_list`, `integrity_check`, `user_version`, and the like). `PRAGMA name = value`, `PRAGMA name(value)`, `ATTACH`, `DETACH`, `VACUUM`, `REINDEX`, `ANALYZE`, and anything unrecognized count as writes. Query history is not recorded.
- **Read-only**: writing statements are refused before they run, and the file is opened read-only, so SQLite refuses any write that gets past the check (attached files are read-only too). A database in WAL mode opens read-only only when its `-shm` file exists or its folder is writable.

## Table tools

Right-click a table or view.

- **Table info**: columns (declared type, NOT NULL, default, primary key order, generated, hidden columns of virtual tables), indexes (unique, partial, columns), foreign keys, triggers and the DDL. `WITHOUT ROWID` and `STRICT` tables are marked in the header. Views show only columns and DDL. **Edit** changes a table's structure ([below](#editing-the-table-structure)).
- **Generate**: puts a SELECT, INSERT, UPDATE, DELETE or CREATE into the editor without running it. Values are `<value>`, not `?`: SQLite runs an unfilled `?` as NULL, so an untouched template fails instead.
- **Count rows**: an exact `COUNT(*)` (30-second limit).
- **Rename table…** (`ALTER TABLE … RENAME TO`), **Empty table…** (`DELETE FROM`; delete triggers run for each row) and **Drop table…** ask first; Empty and Drop need the name typed. Views cannot be renamed or emptied.

### Editing the table structure

**Edit** in **Table info** (tables only; off on Read-only connections) turns Columns and Indexes into input fields, as for MySQL ([Editing the table structure](06-mysql-tools.md#editing-the-table-structure)). The type is free text with a list of common types (`INTEGER`, `TEXT`, `REAL`, `BLOB`, …). An index is `INDEX` or `UNIQUE`, with `DESC` per column; a partial index (its `WHERE` is shown) or one on an expression can only be kept or dropped.

**Review & apply…** (`Ctrl+S`) shows every statement. **Apply** runs them **in one transaction**: if anything fails, nothing changes.

- Renaming a column, adding one at the end, dropping one, and adding or dropping an index run as SQLite's own `ALTER TABLE` and `CREATE`/`DROP INDEX`.
- Anything else (type, NOT NULL, default, primary key, column order, a new column `ADD COLUMN` cannot take) **rebuilds the table** as SQLite documents it: create the new table, copy the rows, drop the old table, rename the new one, recreate its indexes and triggers. Foreign keys are off meanwhile, and `PRAGMA foreign_key_check` runs before the commit. A rebuild takes time and room on a big table.
- What the editor does not show stays as written: `CHECK`, foreign keys, generated columns, `COLLATE`, `UNIQUE` constraints, `STRICT`, `WITHOUT ROWID`, `AUTOINCREMENT` and its counter. Views and other tables' foreign keys keep pointing at the table.
- Dropping a column, or making a column that holds NULLs `NOT NULL`, is warned about, and **Apply** needs the table name typed. A default fills those NULLs; without one, applying fails.
- A rebuild that would leave a view unreadable, or more rows whose parent row is missing, is refused. So is a table someone else changed after you opened edit mode.

### Create table

Right-click `main` or an attached database and choose **Create table…** (off on Read-only connections); the table goes in that database. Enter the name, tick `STRICT` or `WITHOUT ROWID` if wanted, and set columns and indexes as in edit mode. It starts with one `id INTEGER` primary key column. **Review & create…** (`Ctrl+S`) shows the `CREATE TABLE` and `CREATE INDEX` statements; confirming creates the table and opens its **Table info**. Closing the tab with changes asks first.

## Database info and upkeep

Right-click `main` or an attached database. The tools work on that database's file (`PRAGMA schema.integrity_check`, `VACUUM schema`, a backup copies that file).

- **Create table…**: see [Create table](#create-table).
- **Database info**: the file's path and size, free pages, numbers of tables, views, indexes and triggers, the SQLite version and the main `PRAGMA` values (`page_size`, `journal_mode`, `encoding`, `user_version`, `auto_vacuum` and more).
- **Integrity check**: `PRAGMA integrity_check`. With no problems the notice goes away; otherwise what SQLite found stays until you close it.
- **Vacuum…**: rewrites the file without its free pages. Other programs cannot write to it meanwhile; a large file takes long and needs up to twice its size in free disk space. It can be cancelled.
- **Optimize…**: `PRAGMA optimize`, which analyzes tables whose statistics are missing or old again for the query planner.
- **Backup…**: pick where to save, and `VACUUM INTO` writes a consistent copy as of that moment, even while another program writes. The copy goes to a `.dbique-part` file and is renamed when complete, so a cancelled or failed backup leaves an existing file of that name as it was. It works on Read-only connections. A file the connection opens (`main` or an attached one) cannot be the target, nor a file with a `-wal` or `-journal` file beside it (another program has it open or it was not closed cleanly).

Vacuum and Optimize are writes: Production connections warn first, and Read-only connections turn them off.

## Dump and restore

Right-click `main`. To dump an attached database, open its file as a connection of its own.

- **Dump…**: pick the content (structure and data, structure only, data only) and the tables (all by default), then save a `.sql` file. Everything is read in one read transaction, so the file is one moment of the database even while another program writes. It works on Read-only connections.
- The file has the shape of the sqlite3 shell's `.dump`: `PRAGMA foreign_keys=OFF;`, `BEGIN TRANSACTION;`, each table's `CREATE TABLE` and rows (`INSERT INTO "t" VALUES(…)`), the `AUTOINCREMENT` counters (`sqlite_sequence`), indexes, views, triggers, `COMMIT;`. BLOBs are `X'…'`, and reals read back as the same value. `sqlite3 new.db < dump.sql` loads it too.
- With selected tables, only their indexes and triggers go in, and no views. Load a data-only file into tables that exist; their triggers run.
- Not dumped: SQLite's internal tables (`sqlite_stat1` and the like) and the tables a virtual table keeps its data in (creating the virtual table makes them). A table without an integer primary key gets its `rowid` too (`INSERT INTO "t"(rowid,…)`), so a restore keeps the row numbers.
- **Restore…**: after you pick a `.sql` file, it is scanned without running and shows the statement count, what it creates, what it drops or empties (`DROP`, `DELETE` without `WHERE`), the tables it adds rows to, what it changes (`UPDATE`, `ALTER TABLE`, `DELETE` with `WHERE`, `PRAGMA`s that set something), and what is not run.
- The whole file runs in one transaction. If a statement fails or you cancel, nothing changes; a failure names the statement's number and start.
- The restore detaches the attached databases first, so the file's statements write to `main` only.
- Not run: the file's own `BEGIN`, `COMMIT`, `END` (the restore is one transaction already), `ATTACH` and `DETACH` (other files), `VACUUM` (not possible in a transaction) and `PRAGMA writable_schema`. A `PRAGMA foreign_keys` at the top runs before the transaction, so a `.dump` file loads even when its rows break foreign keys on the way.
- A file with a `ROLLBACK`, or a `BEGIN` with no `COMMIT` after it (a file cut short), is reported when you choose it and not restored.
- The line sqlite3's `.dump` writes a virtual table (FTS5 and the like) with, straight into `sqlite_schema`, runs as that `CREATE VIRTUAL TABLE`; the rows of the table's internal tables that follow load as they are.
- Read-only connections turn it off. Production connections warn first, and a file that drops or empties something needs the connection name typed.

## Schema compare and sync

Right-click `main` or an attached database and choose **Compare with…**. Pick a database of another SQLite connection, or another database attached to the same connection, and a compare tab shows the two databases' `CREATE` statements side by side (the same screen as MySQL's). Tables show one column or constraint per line.

- Compared: tables (column name, declared type, NOT NULL, default, primary key, `COLLATE`, generated, `UNIQUE`, `CHECK` and foreign keys, `STRICT`, `WITHOUT ROWID`), indexes (partial, expression, `DESC`), views, and triggers. Spacing, comments, and the case and quotes of names are not differences.
- **Sync** lists the changes that make B (right) like A (left) as items. Items that delete data or objects (dropping a table, column, index, constraint, view, or trigger; a type change that can change values; a column that becomes generated) are red and start unticked. **Review & apply…** shows all the SQL it runs.
- Adding a column at the end and dropping a column use SQLite's `ALTER TABLE`; any other table change rebuilds the table the way [Editing the table structure](#editing-the-table-structure) does, with A's definition for the ticked items and B's for the rest. B's rows, indexes, triggers, and `AUTOINCREMENT` counter stay. Changed views and triggers are dropped and created again from A.
- Apply is one transaction on B: if anything fails, nothing changes. If B changed since the comparison, the apply is refused and you compare again. A sync after which a view no longer reads, or more rows lack their parent row, is refused too.
- Applied to an attached database, every statement names that database, so `main` does not change.
- A Read-only B cannot be synced; a Production B, or a sync that deletes something, needs its name typed (the connection name for `main`, the database name for an attached one). **Open in query tab** and **Copy SQL** run nothing.
- Not synced: row data and virtual tables. A table whose definition cannot be read on either side is left out on both, with a note.

## Result editing and the grid menu

- A plain `SELECT` from one table of `main` that holds the table's whole primary key can be edited. Tables of attached databases offer no result editing, row SQL copy or foreign key following. A table without a primary key needs its `rowid` (`oid`, `_rowid_`) in the result. Editing and applying work as for MySQL ([Results](04-results.md)). Apply is one transaction: if anything fails, nothing changes and the row is named.
- Typed text follows the column's type: in INTEGER, REAL and NUMERIC columns, text that reads as a number is stored as a number; elsewhere it is stored as text. BLOB columns take only `0x…`.
- Views, joins, subqueries, `WITH`, `UNION`, temporary tables and results without the key are read-only and say why. Generated columns cannot be edited.
- The grid's right-click menu is the same as MySQL's: copy (TSV, CSV, JSON, Markdown, SQL INSERT/UPDATE/DELETE), **Filter**, **Follow foreign key** and **Referencing rows** ([MySQL tools](06-mysql-tools.md#result-grid-right-click-menu)). SQL is written the SQLite way (names `"…"`, strings `'…'`, BLOBs `X'…'`).
- A join that uses the same table twice (a self join) cannot tell its two sides apart, so it offers no UPDATE/DELETE copy, and a column that appears twice does not follow foreign keys.

## Export and CSV import

- Table menu **Export**: CSV, JSON or SQL INSERT. SQL is `INSERT`s of 500 rows, without generated columns. The `rowid` of a table without a primary key is not kept.
- A result's **Export ▾** (CSV, JSON, Excel, up to a million rows) runs the statement again on a new connection (on the kept one in a tab with [Keep session](#keep-session) on). Writing statements cannot be exported, and temporary tables made by earlier statements are not visible.
- **Import CSV…**: the same steps as MySQL ([MySQL tools](06-mysql-tools.md#import-csv)). It is one transaction: if any line fails, everything is rolled back and the error names the line. Views do not have it, and Read-only connections turn it off.

## Completion and AI

- Completion suggests tables, views, and columns (with their declared types), and SQLite keywords and functions. After an attached database's schema name and `.`, it suggests that database's tables (`logs.events`). Names that need quoting go in with `"…"`; if you started with `"`, `` ` ``, or `[`, that quote is kept. Only names are read, never values.
- The AI assistant knows the tables, views, and columns with declared types (no row data; `schema.table` for attached databases) and writes SQLite SQL. See [AI assistant](09-ai.md).

## Next steps

- [Viewing results](04-results.md)
- [Settings](10-settings.md)
