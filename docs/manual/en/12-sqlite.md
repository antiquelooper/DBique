# SQLite

A SQLite database is not a server but a single file. DBique opens that file as a connection: you browse its tables in the sidebar and run SQL in a query tab the same way as with MySQL. With no server, there is no host, port, user, password, TLS, or SSH.

## Creating a SQLite connection

1. Click **New connection** and choose **SQLite** as the engine. The connection fields then show only Name, Folder, and **Database file**.
2. Choose the file on the **Database file** row:
   - **Open…**: pick an existing file. The dialog lists `*.db`, `*.sqlite`, `*.sqlite3`, and `*.db3` files, and can switch to all files.
   - **New…**: creates an empty database file right away where you choose in the save dialog. If a file is already there, it is not emptied (even if you confirmed overwriting in the dialog): that file is used as it is.
   - You can also type or paste the path. It must be an absolute path.
3. If Name is empty, it gets the file's name without its extension.
4. Click **Test** to open the file and check it, then **Save**.

- The **SSH** section is dimmed in the list and cannot be opened: the database is a file on this computer, so there is no server to tunnel to. The switches in the **Options** section (Production, Read-only, Record query history) work as for the other engines.
- Switching the engine to SQLite and back keeps what you typed in Host, Port, and the other fields. When you save a SQLite connection, the fields SQLite does not use are dropped.
- There is no password, so nothing is stored in the operating system keyring.
- A connections export file holds the path as it is. Imported on another computer, the connection works once the file is at the same path there. An imported SQLite connection with the same name and file as an existing one is skipped.

### Missing files are never created

The path is not checked when you save (so a connection imported from another computer can be saved), but when DBique opens the file. If there is no file at the path, DBique does **not** create one: it shows an error with the path. A typo in the path therefore never leaves an empty database behind. A new file is created only with **New…**. A file that is not a SQLite database gives the error `file is not a database`.

## Sidebar

- Expanding the connection also expands its database `main`, the only one there is. Its tables and views follow in name order; SQLite's internal tables (`sqlite_…`) are left out.
- Hovering over the connection shows the file's full path where other connections show `host:port`. The connection chip in the editor card header shows the file's name; hover over it for the full path.
- Double-clicking a table or view opens a query tab with `SELECT * FROM "table" LIMIT 100;` and runs it.
- The right-click menus have only the items every engine has: **New query tab**, **Edit**, **Duplicate**, **Delete**, and **Refresh** on the connection, **New query tab** and **Refresh** on `main`, **Open in tab** and **Copy name** on tables and views. There are no server tools (server info, process list, users, dump and restore, schema comparison), and no table info, export, import, or result editing: SQLite results are read-only.

## Running SQL

Running works as described in [Running queries](03-query.md): `Ctrl+Enter` runs the statement under the cursor (it is lightly highlighted), a selection runs only its statements, **Run all** runs them top to bottom, and **Continue on errors** keeps going after a failed statement. Results come in **Result 1, 2…** tabs with a **Log** tab, as with MySQL.

- Statements are split on `;`, except inside `'…'`, `"…"`, `` `…` ``, `[…]`, and comments (`--`, `/* */`). `#` is not a comment in SQLite, and there is no `DELIMITER`. A `CREATE TRIGGER … BEGIN … END;` is one statement: the `;` of its body, and a `CASE … END` inside it, do not split it.
- `SELECT` (and `INSERT … RETURNING` and the like) shows a grid; other statements show how many rows they changed.
- Values are shown by how SQLite stored them, not by the column's declared type: integers as numbers (beyond 2^53 as text, so no digit is lost), reals as numbers, text as text, BLOBs as `0x…` hex, NULL as `NULL`. Dates are text or numbers in SQLite, so they show as stored. A column whose rows were stored differently shows each value its own way.
- Reading statements (`SELECT`, `WITH … SELECT`, `VALUES`, reading `PRAGMA`s, `EXPLAIN`) are fetched one page at a time (100 rows by default). The next page runs the statement again and skips the earlier rows, so your own `LIMIT` and `ORDER BY` are kept exactly. If the data changes between pages, rows may shift, and later pages take longer because more rows are skipped.
- Writing statements (`INSERT … RETURNING` and the like) are not paged, since running them again would write again: up to 1000 rows are shown, and `Truncated: only the first N rows are shown` tells you if there were more.
- **Count** counts all rows of a `SELECT`, `WITH`, or `VALUES` statement with `SELECT COUNT(*) FROM (…)`. It gives up after 30 seconds.
- **Explain current** runs `EXPLAIN QUERY PLAN` with the statement and shows the plan as a grid (`id`, `parent`, `detail`). The statement itself does not run.
- **Stop** interrupts the running statement. It is logged as `Cancelled`, and the statements after it do not run, even with **Continue on errors**.
- sqlite3 shell commands such as `.tables` or `.schema` are not SQL and do not run. The error says what SQL to use instead, for example `SELECT name FROM sqlite_schema WHERE type='table'` or `PRAGMA table_info(<table>)`.
- If another program is writing to the file, DBique waits about 5 seconds (a little over 7 on Windows) for the lock to clear, then the statement fails with `database is locked`.
- Foreign key constraints are on (the sqlite3 shell has them off by default), so a write that works in the shell can fail here with `FOREIGN KEY constraint failed`. To turn them off, run `PRAGMA foreign_keys = OFF;` first in the same run.
- **Format query** lays out the text by SQLite's rules (`Alt+Shift+F` by default).
- Shortcuts have their own **SQLite** group in **Settings → Keyboard** ([Settings](10-settings.md)); the default keys are the same as MySQL's.

### Each run opens the file anew

DBique opens the database file for each run and closes it when the run ends, so a long query never blocks the sidebar. Within one run all statements share that connection. Between runs nothing is kept:

- Temporary tables (`CREATE TEMP TABLE`), files attached with `ATTACH`, and `PRAGMA` settings last only for the run that made them.
- To use them, run them together: select the statements and run the selection, or use **Run all**.
- A transaction still open when the run ends (a `BEGIN` with no `COMMIT`) is **rolled back**, and its changes are not saved. The Log says so, and the right end of the result toolbar shows `Transaction rolled back`. Run `BEGIN` through `COMMIT` in one run to keep the changes. When a statement inside a transaction fails and the run stops there, or you press **Stop**, the transaction is rolled back too.
- Paging and **Count** also run the statement again on their own, so they cannot see a temporary table made by an earlier statement.

### Safety of a received file

A database file you received may hold views or triggers written by someone else. DBique opens every file with extension loading off, `trusted_schema` off, and SQLite's defensive mode on, so the file's views and triggers cannot call unsafe functions or damage its own schema.
A file whose schema holds names that are not valid UTF-8 is refused with an error instead of being opened.

## Production and Read-only

The switches in the connection dialog (Production, Read-only, Record query history) work as for the other engines ([Getting started](01-start.md)).

- **Production**: a confirmation appears before a statement that writes. Reading statements are `SELECT`, a `WITH` that does not write, `VALUES`, `EXPLAIN`, and `PRAGMA`s that only report (`table_info`, `index_list`, `foreign_key_list`, `integrity_check`, `user_version`, and the like). `PRAGMA name = value`, `PRAGMA name(value)`, `ATTACH`, `DETACH`, `VACUUM`, `REINDEX`, and `ANALYZE` count as writes, and so does anything DBique does not recognize. Query history is not recorded.
- **Read-only**: writing statements are refused before they run, and the file itself is opened read-only, so SQLite refuses any write that would get past the check (files attached with `ATTACH` are read-only too). A database in WAL mode can be opened read-only only when its `-shm` file exists or its folder is writable.

## Completion and AI

- The editor suggests the tables, views, and columns (with their declared types) of the database, and SQLite keywords and functions. Names that need quoting go in with `"…"`; if you started with `"`, `` ` ``, or `[`, that quote is kept. Only names are read, never values.
- The AI assistant knows the tables, views, and columns with their declared types (no row data) and writes SQLite SQL. **Run** on its answers runs the query the same way as the editor, and **Stop** stops it. See [AI assistant](09-ai.md).

## Next steps

- What the results look like: [Viewing results](04-results.md)
- Shortcuts: [Settings](10-settings.md)
