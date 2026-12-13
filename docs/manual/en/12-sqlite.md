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
- An export file holds the path as it is. On another computer the file must be at the same path. An imported connection with the same name and file as an existing one is skipped.

### Missing files are never created

The path is checked when DBique opens the file, not when you save. If there is no file at the path, DBique does **not** create one and shows an error with the path, so a typo never leaves an empty database behind. A new file is created only with **New…**. A file that is not a SQLite database gives `file is not a database`.

## Sidebar

- Expanding the connection also expands `main`; its tables and views follow in name order. SQLite's internal tables (`sqlite_…`) are left out.
- Hovering over the connection shows the file's full path where other connections show `host:port`. The connection chip in the editor card header shows the file's name; hover for the full path.
- Double-clicking a table or view opens a query tab with `SELECT * FROM "table" LIMIT 100;` and runs it.
- The right-click menus have only the items every engine has: **New query tab**, **Edit**, **Duplicate**, **Delete**, and **Refresh** on the connection, **New query tab** and **Refresh** on `main`, **Open in tab** and **Copy name** on tables and views. There are no server tools, table info, export, import, or result editing. Results are read-only.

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

- Temporary tables (`CREATE TEMP TABLE`), files attached with `ATTACH`, and `PRAGMA` settings last only for the run that made them. To use them, select the statements and run the selection, or use **Run all**.
- A transaction still open when the run ends (a `BEGIN` with no `COMMIT`) is **rolled back**. The Log says so, and the right end of the result toolbar shows `Transaction rolled back`. Run `BEGIN` through `COMMIT` in one run to keep the changes. A transaction is also rolled back when a statement in it fails and the run stops, or when you press **Stop**.
- Paging and **Count** run the statement again on their own, so they cannot see a temporary table made by an earlier statement.

### Safety of a received file

A file you received may hold views or triggers written by someone else. DBique opens every file with extension loading off, `trusted_schema` off, and SQLite's defensive mode on, so its views and triggers cannot call unsafe functions or damage the schema. A file whose schema holds names that are not valid UTF-8 is refused with an error.

## Production and Read-only

The switches work as for the other engines ([Getting started](01-start.md)).

- **Production**: a confirmation appears before a statement that writes. Reading statements are `SELECT`, a `WITH` that does not write, `VALUES`, `EXPLAIN`, and `PRAGMA`s that only report (`table_info`, `index_list`, `foreign_key_list`, `integrity_check`, `user_version`, and the like). `PRAGMA name = value`, `PRAGMA name(value)`, `ATTACH`, `DETACH`, `VACUUM`, `REINDEX`, `ANALYZE`, and anything unrecognized count as writes. Query history is not recorded.
- **Read-only**: writing statements are refused before they run, and the file is opened read-only, so SQLite refuses any write that gets past the check (attached files are read-only too). A database in WAL mode opens read-only only when its `-shm` file exists or its folder is writable.

## Completion and AI

- Completion suggests tables, views, and columns (with their declared types), and SQLite keywords and functions. Names that need quoting go in with `"…"`; if you started with `"`, `` ` ``, or `[`, that quote is kept. Only names are read, never values.
- The AI assistant knows the tables, views, and columns with declared types (no row data) and writes SQLite SQL. See [AI assistant](09-ai.md).

## Next steps

- [Viewing results](04-results.md)
- [Settings](10-settings.md)
