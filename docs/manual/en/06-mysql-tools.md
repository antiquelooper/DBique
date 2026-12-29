# MySQL and MariaDB tools

Right-click a MySQL or MariaDB connection, database, table, or result grid to use these tools. Both engines have nearly the same ones ([tools only MariaDB has](#tools-only-mariadb-has)), and their schemas can be compared and synced with each other. MariaDB is tested on 10.6, 10.11, 11.4, and 12.3.

> **Safety note**
>
> - Irreversible deletions (**Drop database…**, **Truncate table…**, **Drop table…**/**Drop view…**) enable the confirm button only after you **type the target's name**. See "Confirmations that require typing a name" at the end.
> - **SQL made by Generate is only copied to the clipboard, never run.** Paste it, check it, then run it with `Ctrl+Enter`. The exception is sync SQL, which runs on B only after you click **Apply** in the confirmation dialog that shows the script.

## Menus at a glance

Right-click an item in the sidebar. `›` marks a submenu (open with `Enter` or `→`, close with `←`).

![Right-click menu of a MySQL table with the Generate submenu](../images/tree-menu-mysql.png)

| Target     | Menu items                                                                                                                                                                |
| ---------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Connection | **New query tab**, **Server info**, **Process list**, **Users & grants**, **Create database…**, **Edit**, **Delete**, **Refresh**                                         |
| Database   | **New query tab**, **Dump…**, **Restore…**, **Compare schema…**, **Database info**, **Create table…**, **Drop database…**, **Refresh**                                    |
| Table      | **Open in tab**, **Copy name**, **Table info**, **Generate** ›, **Compare with…**, **Export** ›, **Import CSV…**, **Rename table…**, **Truncate table…**, **Drop table…** |
| View       | **Open in tab**, **Copy name**, **Table info**, **Generate** › (`SELECT`, `CREATE VIEW`), **Compare with…**, **Export** ›, **Rename view…**, **Drop view…**               |

## Server status panels

Right-click a connection to open a panel as a tab. Opening the same panel again goes to the open tab, and auto-refresh pauses while you view another tab.

### Server info

Cards: version, uptime, threads (connected / running), `Questions`, `Slow queries`, total connections, network traffic in and out, InnoDB buffer pool usage. Values the server does not report show `–`.

- **Status**/**Variables** switch between the `SHOW GLOBAL STATUS` and `SHOW GLOBAL VARIABLES` lists. Filter with the `Search names and values` box. Up to 2000 entries are shown.
- `Auto refresh` is on by default; choose 10 s / 30 s / 1 min.

### Process list

The result of `SHOW FULL PROCESSLIST`. Up to 1000 rows.

- `Auto refresh` is off by default (10 s / 30 s / 1 min). **Hide sleeping** hides `Sleep` connections.
- Each row has buttons:

| Button         | Action                                                                 |
| -------------- | ---------------------------------------------------------------------- |
| **Kill**       | Stops only the running statement (`KILL QUERY`). The connection stays. |
| **Disconnect** | Disconnects it (`KILL`). An open transaction is rolled back.           |
| **Copy**       | Copies the running statement.                                          |

> **Caution**: **Kill** and **Disconnect** ask for confirmation. They interrupt another user's work, so check first. This panel's own connection row cannot be clicked.

### Users & grants

The account list from `mysql.user`. Locked accounts get a `locked` badge, accounts with expired passwords get `expired`, and MariaDB roles get `role`. Filter with the `Search accounts` box. Without permission to read `mysql.user`, an error appears.

- Choose an account to see its privileges (`SHOW GRANTS`). **Copy grants** copies them.
- **Generate CREATE USER / GRANT** puts the `CREATE USER` and `GRANT` statements into a new editor tab without running them. The password is a `<password>` placeholder; the hash is not included.
- **New user…** creates an account right away.
  - Enter User, Host (default `%`; `localhost`, `10.0.0.%`, …), and the password with confirmation. An empty password creates an account without a password; the authentication plugin is the server default. You can turn on **Lock account**.
  - **Privileges on**: **Global** (`*.*`), **Database**, or **Table**. Only privileges grantable at that scope are listed, and selections that no longer fit are dropped when you change the scope.
  - Presets: **Read only** (`SELECT`, `SHOW VIEW`), **Read/write** (`SELECT`, `INSERT`, `UPDATE`, `DELETE`, `EXECUTE`, `SHOW VIEW`, `CREATE TEMPORARY TABLES`, `LOCK TABLES`), **All** (`ALL PRIVILEGES`). You can also check privileges one by one. **WITH GRANT OPTION** is off by default.
  - **Create…** shows the statements to run, with only the password masked as `'***'`. Confirming runs them. An existing `user@host` is reported as "already exists". If `GRANT` fails, the account just created is dropped.

## Creating, inspecting, and dropping databases

### Create database

Right-click the connection and choose **Create database…**.

1. Set **Name** (required), **Character set**, and **Collation**. Empty (`(server default)`) uses the server default. A collation that does not match the character set is refused before running.
2. Click **Create**.

### Database info

Right-click a database and choose **Database info** to open a panel tab.

- Cards: table count, view count, size (data and indexes), estimated rows, default character set and collation
- **Tables**: click a header to sort, click again for descending. The `Search tables` box filters by name and comment. **Double-clicking a row** runs `SELECT * FROM … LIMIT 100` in a new tab.
- **Views** (double-click to open), **Triggers**, **Routines**, **Events**: up to 1000 entries each.
- **Copy summary**: copies a one-line summary.

Row counts are server estimates.

### Create table

Right-click a database and choose **Create table…** to open a new-table tab. Enter the name and set columns, indexes, and options (engine, collation, comment) in the same tables as [Editing the table structure](#editing-the-table-structure). It starts with one `id int NOT NULL AUTO_INCREMENT` primary key column. **Review & create…** (`Ctrl+S`) shows the `CREATE TABLE` statement; confirming creates the table.

### Drop database

Right-click a database and choose **Drop database…**.

![Drop database confirmation: the button turns on only after you type the database name](../images/typed-confirm.png)

> **Warning**: the database and **all its tables and data are deleted permanently.** The **Drop database** button turns on only when you type the exact name in the `Type name` box. System schemas such as `mysql`, `sys`, `information_schema`, and `performance_schema` are refused. Back up with **Dump…** first.

## Dump

Exports one database to a `.sql` file. Load it with the `mysql` command line or **Restore…**.

1. Right-click the database and choose **Dump…**.
2. Set the [options](#options) and click **Choose file…**.
3. Choose where to save. The default file name is `database-name-date-time.sql` (UTC). Cancelling either dialog does nothing.
4. A notice in the bottom-right corner shows progress; you can keep working meanwhile. **Cancel** on the notice stops the dump and deletes the file being written (an earlier file of the same name is kept).
5. When done, the notice shows a summary such as `Dumped "shop": 6 tables, 1 view, 6,231 rows, 474.7 KB in 1.2 s` and the saved path. It stays until you click **Dismiss**.

On failure, the partially written file is deleted.

### Options

| Option                                        | Choices (initial value in bold)                     | Description                                                                                                                                         |
| --------------------------------------------- | --------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Content**                                   | **Structure and data** / Structure only / Data only | Structure only: tables are created **empty** (`AUTO_INCREMENT` restarts at 1). Data only: no `DROP`/`CREATE`, views, triggers, routines, or events. |
| **Tables**                                    | **All tables** / Selected tables                    | `Selected tables` shows a list to choose from (**Select all**, **Select none**). With none selected, **Choose file…** is disabled.                  |
| **Add DROP … IF EXISTS before each object**   | On                                                  | When off, `CREATE` fails where an object of the same name exists. Disabled for data only.                                                           |
| **Add CREATE DATABASE IF NOT EXISTS and USE** | Off                                                 | Written at the start of the file (with character set and collation).                                                                                |
| **Also dump**: Triggers                       | On                                                  | Written **after** the table data so they do not fire while loading.                                                                                 |
| **Also dump**: Procedures & functions         | On                                                  | Written before views.                                                                                                                               |
| **Also dump**: Events                         | Off                                                 | When loaded, they are created in the state written (ENABLE/DISABLE) and run as scheduled.                                                           |
| **Rows as**                                   | **INSERT** / INSERT IGNORE / REPLACE                | `INSERT IGNORE` skips duplicate-key rows and **keeps existing rows**; `REPLACE` **overwrites** them. Disabled for structure only.                   |

Triggers, routines, and events are written with the `sql_mode` at creation (and `time_zone` for events); `DEFINER` is omitted.

- With **Selected tables**, only the chosen tables and their triggers are included. **Views are not included**, and routines and events are included for the whole database regardless of the selection (if turned on).
- MariaDB sequences are written before the tables, with their next number. With **Selected tables** they are left out, like views. A system-versioned table is written with its **current rows only**, without the history; the Dump dialog says so in red when there is one. Restoring a file with `DROP` over the original **deletes the history it still had.** To back up the history too, use `mariadb-dump --dump-history` (10.11 or later).
- A file made with the default options has no `CREATE DATABASE`, because you choose the target when restoring.
- Data is consistent as of one point in time (InnoDB) and tables are not locked. Even a large database does not use much memory.
- The account must be able to read the tables. Without permission to read routine, event, or trigger definitions (`SHOW_ROUTINE`, `EVENT`, `TRIGGER`, …), it fails on those objects; turn those options off if you do not need them.
- If a table was dropped after you opened the list, it fails before creating the file, so an existing file is not damaged.

## Restore

Runs a `.sql` file on the selected database (or on a database to be created).

> **Caution**: if the file contains `DROP TABLE`, tables of the same name are **dropped and replaced**. MySQL DDL commits statement by statement and **cannot be undone**. Back up with **Dump…** first.

1. Right-click the database, choose **Restore…**, and pick a `.sql` file. Cancelling does nothing.
2. DBique **reads** the file from start to end (it runs nothing). A large file takes a while.
3. The `Restore database` dialog shows the file name, size, statement count, and what the file does. Name lists show up to 200 entries, then `… and N more`.
   - **Tables dropped**: tables that `DROP TABLE` will **drop**. If there are any, the list and the **Restore** button are red. On a **Production** connection you must also type a name before **Restore** turns on (the database name when restoring into this database; the connection name when restoring into a new database while letting the file reach other databases).
   - **Tables created**
   - **Triggers, routines and events created**
   - **Statements reaching beyond the database**: `USE`, `CREATE`/`DROP`/`ALTER DATABASE`, user and role changes, global settings, and table, view, trigger, routine, event and index statements naming another database (`DELETE FROM prod.orders`, `CREATE VIEW prod.v`, `DROP INDEX i ON prod.t`, `ALTER TABLE t RENAME TO prod.t`, …). Depending on `Ignore`, the title says `skipped` or `will run`. With `Ignore` on, a `DROP TABLE` naming another database is listed here; with it off, it is listed in red under **Tables dropped**. Statements naming the right-clicked database itself (`DELETE FROM shop.orders` on `shop`) are not listed. With `A new database` they are, because they would reach back to the original database.
4. Set the options and click **Restore**.
5. Statements run one by one. **Cancel** on the notice stops the running statement and runs none after it. The notice says at which statement it stopped; what earlier statements changed stays. When done, you see something like `Restored into "name": 25 statements (2 skipped) in 3.4 s`.

### Options

| Option                                                      | Initial value | Description                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| ----------------------------------------------------------- | ------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Restore into**                                            | This database | `A new database` takes a name and **creates it first** with the server's default character set, then restores into it. If the name exists, nothing runs and it fails. A new database is empty, so with `Ignore` on, the **Restore** button is not red even with a `DROP`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| **Ignore statements that reach beyond the target database** | On            | **Skips** `USE`, `CREATE`/`DROP`/`ALTER DATABASE`, user and role changes (`GRANT`, `REVOKE`, `CREATE`/`DROP`/`ALTER`/`RENAME USER` or `ROLE`), global settings (`SET GLOBAL`, `SET PERSIST`), and statements naming a database other than the target: on tables (`INSERT`, `UPDATE`, `DELETE`, `TRUNCATE`, `CREATE`/`ALTER`/`DROP`/`RENAME TABLE`), views, triggers, procedures, functions, and events (`CREATE`/`ALTER`/`DROP`; a trigger on such a table too), and indexes (`CREATE`/`DROP INDEX … ON`). A statement inside an executable comment (`/*!40000 DROP DATABASE … */`) is skipped too. Names inside a view's query or a routine, trigger, or event body are not checked. The skipped count is in the completion notice. When off, the file can change or drop other databases as it instructs. |
| **Continue on errors**                                      | Off           | When off, it stops at the first failure. When on, it records statements the server rejected and runs to the end, then shows up to 100 **failed statement numbers and errors**. Errors not caused by a statement, such as a dropped connection, stop it anyway.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |

- The file is split on `;`. A `;` inside quotes or comments is ignored, and `DELIMITER` lines are followed.
- The target database is fixed with `USE` before running, so statements without a database name go into the selected database. A statement that names a database, like `` `otherdb`.`table` ``, **targets that database**. When restoring a file made elsewhere with `Ignore` off, check the lists above first: `DROP TABLE otherdb.table` drops that table.
- A statement with several tables (`RENAME TABLE`, `JOIN` in `UPDATE`/`DELETE`, …) has every name checked, and is skipped if any is not the target.
- MariaDB's `/*M! … */` in a dump is treated as code and run (MySQL reads it as a comment).
- Statement numbers are positions in the file; skipped statements count too.
- On an error (with `Continue on errors` off) it stops there and reports the statement number, the error, and the start of the statement, like `Statement 12 failed: …`. Statements run before are not rolled back. If a restore into a new database fails, that database remains.
- There is no transaction option, because MySQL commits `CREATE` and `DROP` statement by statement.
- A file that is not UTF-8 gives an error on the statement concerned.

## Compare schema

Shows the table and view definitions (`CREATE` statements) of two databases side by side. It works within one connection or across two MySQL connections.

1. Right-click a database and choose **Compare schema…**.
2. In **Other side**, choose a MySQL connection, and in **Database**, a database. The same database cannot be compared with itself (**Compare** is disabled).
3. Click **Compare** to open a `left ↔ right` tab.

The compare tab:

- Two read-only editors side by side with differences highlighted. If the structures are the same, an `Identical` mark appears.
- **Reload** reads both databases again.
- Comparing the same two databases again goes to the open tab. The tab disappears when you quit the app.

Good to know:

- Only structure is compared. `AUTO_INCREMENT=number` and a view's `DEFINER` are left out.
- Objects are compared in name order, at most 2000. If there are more, a note appears above the tab and the `Identical` mark is not shown.

## Compare with

Compares a table or view with another table: in another database or connection, or a different table in the same database (for example `users` and `users_v2`).

1. Right-click the table or view (A) and choose **Compare with…**.
2. In **Other side** choose the connection, **Database**, and **Table**. Choosing another database selects the same-named table first. A table cannot be compared with itself (**Compare** is disabled).
3. Click **Compare** to open a compare tab.

It works like **Compare schema…**. The left is **A** (the table you right-clicked) and the right is **B** (the one you chose).

## The sync button

The **» Sync** button in a compare tab's header generates **SQL that makes B like A**, and lets you review it and apply it to B. It is in both database and table compare tabs. **Nothing runs before the confirmation dialog.** To edit or run it yourself, use **Open in query tab** or **Copy SQL**.

> **Warning**: the generated SQL contains `DROP` and `ALTER`. Applying it changes B's structure **immediately and irreversibly.** Back up B with **Dump…** first.

1. Click **» Sync**. Both sides are read and a list of items appears.
2. Items are grouped by table (or view) and marked `only in A` (to create), `only in B` (to drop), or `differs` (to change). Only checked items go into the SQL. Hovering over an item shows the statement and warnings. **Select all** and **Clear** are available.
3. **Red items delete or may truncate values, so they start out off**: `DROP TABLE`, `DROP VIEW`, `DROP COLUMN`, indexes, primary keys, and foreign keys that disappear without a replacement, and type changes that may truncate values. Turn on only what you really want to remove from B.
4. **Review & apply…** shows the script that will run on B **as is** in a confirmation dialog.
   - With any red item chosen, the confirm button is red and works only after you type B's name (the database name for a database comparison, the table name for a table comparison).
   - If B is a **Production connection**, you type the name even without red items, and a production confirmation follows.
   - With nothing chosen, **Review & apply…**, **Open in query tab**, and **Copy SQL** are disabled.
5. **Apply** runs the statements on B **one at a time**. Right before running, B is read again; if it differs from when you compared, it **runs nothing** and refuses. Check the items and try again.
6. **Cancel** while running stops the apply. The running statement stops, the rest do not run, and the dialog shows how far it got.
7. If a statement fails, **it stops there.** The dialog shows which statement failed with which error and which earlier statements already ran. They are not rolled back.
8. After applying (success or failure), B is read again and the items refresh. On success you normally get `Already identical`.
9. **Open in query tab** puts the script in a new query tab of B's connection and closes the dialog (nothing runs). On a production connection, running it goes through the query tab's production confirmation. **Copy SQL** only copies the script.

### Same column, renamed

If a table has a column only in A and a column only in B, one may be the same column renamed. Left as is, the SQL drops B's column (the data is lost) and adds a new one. Under **Same column, renamed**, for each column only in A choose the column only in B in `xx in A was [ ▾ ] in B`, and you get a **rename** (`CHANGE COLUMN`) instead, so **the data stays.** Candidates with the same type get `· same type`. Indexes and foreign keys using the column follow the new name.

### The generated SQL

- Statements are ordered so they can run: new sequences (MariaDB) → views to drop → disconnect foreign keys → tables to drop → one `ALTER TABLE` per table (chosen changes only) → new tables → reattach foreign keys → views (`CREATE OR REPLACE VIEW`). New tables and views come from A's `SHOW CREATE`, with B's database name and without the `AUTO_INCREMENT` counter.
- A foreign key using a column whose type changes is blocked by the server, so a separate **REBUILD** (detach and reattach) item appears.
- Tables whose foreign keys point at each other (a cycle) are wrapped in `SET FOREIGN_KEY_CHECKS = 0;` and `= 1;`.
- Warnings are `-- WARNING: …` comments at the top (columns and tables dropped, shrinking types, engine changes, …). Tables left out because they could not be read (a primary key on a prefix or an expression) are reported as `Table … was left out: …`; with no items then, you get `Nothing else to sync`.
- Data (rows) and the next `AUTO_INCREMENT` value are not synchronized. An integer display width (`int(11)` vs `int`) is not a difference, but `tinyint(1)` differs from `tinyint`.
- A spatial column's `SRID` is synced too. If B is MySQL 5.7, SRIDs are left out with a note.
- An index column's `DESC` is synced too. MySQL 5.7 and MariaDB before 10.8 cannot store it, so on such a B the index is made ascending with a note.
- Between servers of different versions (say A on MySQL 8.x, B on 5.7), existing tables and columns that use a collation B lacks (`utf8mb4_0900_ai_ci`, …) keep B's collation, reported as `Table …: B has no collation …`. A new table or view using such a collation would be refused by the server, so its item **starts out off** with the reason. If you need it, fix it with **Open in query tab** and run it there.
- A MariaDB sequence is created only if B lacks it, before the tables. It begins at its **start value**, not where A has got to, so if you copy A's rows over, set it with `SETVAL`. A sequence with other settings, or only in B, is left as it is with a note. Comparing a single table creates none, and says which sequence B lacks.
- MariaDB system-versioned tables are not synced, reported as `Table … was left out`.
- In a view's body, A's database name becomes B's only where a backticked name is followed by `.`; strings and comments stay as they are.

Good to know:

- Triggers, procedures, functions, events, privileges, and partitions are not compared.
- A column's `CHECK` is synced only when both sides are MariaDB. A `CHECK` on the table that differs is only reported. If either side is MySQL, A's `CHECK`s are not carried over, with a note, and B keeps its own.
- If you choose only some items, changes that depend on each other (placing after a new column, dropping and recreating an index of the same name) may fail on the server, after earlier statements are already applied.
- Databases with more than 2000 tables and views combined are refused. Compare table by table.
- A's `SHOW CREATE` statements are used as they are, so syntax B's server does not know fails when run.

## Table tools

### Table info

Information about one table (or view), in a tab.

![Table info panel](../images/mysql-table-info.png)

- **Summary**: estimated rows, data size, index size, engine, collation, `Auto increment`, creation/update times, comment
- **Columns**, **Indexes**
- **References** and **Referenced by**: foreign key columns, target, `ON UPDATE`/`ON DELETE` rules
- **DDL**: the result of `SHOW CREATE TABLE` (`SHOW CREATE VIEW` for views). **Copy DDL** copies it.
- **Edit**: enters edit mode for changing the structure (not on views).

`Rows (estimate)` is a server estimate. Use the **Count** button next to it for the exact count.

#### Editing the table structure

**Edit** turns Summary, Columns, and Indexes into input fields. Changes accumulate and are confirmed and applied as **a single `ALTER TABLE` statement**. Tables of system schemas such as `mysql` and `sys`, and MariaDB's system-versioned tables, cannot be edited.

> **Warning**: `ALTER TABLE` **cannot be undone**, takes long on a large table, and may lock the table meanwhile. Back up with **Dump…** first.

Edit the **Columns** table directly. Changed rows are yellow, new columns green, and columns marked for deletion red (strikethrough).

- **Name**, **Type**, **Comment**: pick the type from the list and write length, precision, or values in the box beside it (`varchar` → `255`, `decimal` → `10,2`, `enum` → `'a','b'`). Renaming a column updates the indexes and primary key that use it.
- **Not null**: a primary key column is always `NOT NULL`.
- **Default**: **No default**, **NULL**, **Value** (quoted; an empty box means an empty string), **Expression** (unquoted: `CURRENT_TIMESTAMP`, `UUID()`, `(1+1)`). **NULL** cannot be chosen for a NOT NULL column.
- **Key**: check to make it a primary key. With several columns, the table's column order is the key's order.
- **Extra**: `auto_increment`, `on update CURRENT_TIMESTAMP`. For spatial columns (`point`, `geometry`, …), type the coordinate system in **SRID** (`4326` for GPS); empty takes any (MySQL 5.7 keeps none). For generated columns (`VIRTUAL`/`STORED GENERATED`), type, default, and Extra cannot be edited; `INVISIBLE` columns are kept.
- **`+ Add column`**: choose the position (`at the end`, `at the start`, `after column`) in the list beside it. A new column is a `varchar(255)` named like `column_1`.
- **↑ ↓**: move a column (applied as `FIRST`/`AFTER`).
- **×**, or the **`Delete` key** on a selected row: marks for deletion. **Undo** reverses it. A column marked for deletion counts as removed from indexes and the primary key too.

In **Indexes**, **`+ Add index`** creates an index: name (if empty, `idx_column…`), kind (`INDEX`, `UNIQUE`, `FULLTEXT`), columns and order, per-column prefix length and `DESC`, and a comment. Only MySQL 8.0 and MariaDB 10.8 and later store `DESC`; older servers refuse it when you apply. **Edit** on an existing index drops and recreates it when applied; **×** marks it for deletion. An index built on an expression can only be deleted.

In **Summary** you edit the engine, collation, table comment, and `Auto increment` (the next value). Changing the collation asks for a method:

| Method                            | What it does                                                                                                                                                                                                      |
| --------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Change the table default only** | Changes only the table's default collation. Existing columns and data stay as they are.                                                                                                                           |
| **Convert the data**              | Rewrites all text columns and data with `CONVERT TO CHARACTER SET … COLLATE …`. Characters the new character set cannot hold are changed or cause a failure. Runs as a **separate statement** from `ALTER TABLE`. |

**Applying**

1. The yellow bar at the top shows the number of changes. **Discard** throws away all changes.
2. **Review & apply…** (`Ctrl+S`) shows the `ALTER TABLE` to run in a confirmation dialog. Warnings are `-- WARNING: …` comments: shrinking a type or length that may truncate values, **changing a column that contains NULLs to NOT NULL** (the rows are counted), dropping a column/index/primary key, `CONVERT TO`, and an estimated 1 million rows or more. If nothing changed, `Nothing to change` appears.
3. If you **drop** a column, index, or primary key, or use `CONVERT TO`, the dialog is red and **Apply** turns on only after you **type the table name**.
4. **Apply** runs it and reads the panel again (edit mode ends). If the server refuses, it tells you why and your edits stay.

Good to know:

- If **someone else changed the same table** after you opened edit mode, applying is refused. Leave with **Exit edit** and open it again. The next `AUTO_INCREMENT` value is excluded from this check.
- **Exit edit** or closing the tab with changes asks `Discard changes?`. **Refresh** is disabled during editing.
- Foreign keys are not edited. Dropping a column or index that a foreign key uses is refused by the server.
- Rare column attributes such as storage method may revert to server defaults when a column is rewritten (a rename included); `SRID` is kept. A table with a primary key built from prefixes or expressions cannot be edited.

### Count

The **Count** button next to `Rows (estimate)` in the **Table info** summary runs an exact `COUNT(*)`. The result disappears on **Refresh**. After 60 seconds the server aborts it and an error appears.

### Generate

Right-click a table and choose a sub-item of **Generate** to **copy** the SQL **to the clipboard**. No editor opens and nothing runs.

| Item                           | Generated SQL                                                 |
| ------------------------------ | ------------------------------------------------------------- |
| `SELECT`                       | `SELECT … LIMIT 100` listing all columns                      |
| `INSERT`                       | All columns except auto-generated ones, with `?` placeholders |
| `UPDATE`                       | Non-primary-key columns in `SET`, the primary key in `WHERE`  |
| `DELETE`                       | A `DELETE` with `WHERE` on the primary key                    |
| `CREATE TABLE` / `CREATE VIEW` | The `SHOW CREATE` result                                      |

- `?` placeholders are a syntax error until you fill in values.
- For **a table without a primary key**, `UPDATE` and `DELETE` build the `WHERE` from all columns and add `LIMIT 1` (with an SQL comment explaining why). Check it.
- Names are wrapped in backticks (`` ` ``).

### Export

Right-click a table or view and choose a format in **Export** ›.

| Item             | File contents                                                                                                                                                     |
| ---------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **CSV…**         | First line is the column names. Values with commas, quotes, or line breaks are quoted. `NULL` is an empty field and an empty string is `""`. Binary is `0x…` hex. |
| **JSON…**        | An array of objects with column names as keys                                                                                                                     |
| **SQL INSERTs…** | `INSERT INTO` statements (several rows each). Same rules as dumps.                                                                                                |

After you choose where to save, a notice shows progress. **Cancel** on it stops the export and writes no file. On failure the partially written file is deleted.

### Import CSV

Right-click a table and choose **Import CSV…** (not on views).

1. Choose a CSV file. The delimiter (comma, semicolon, tab, `|`) is detected from the first line.
2. Configure in the `Import CSV into table` dialog.
   - **First row is a header**
   - **Empty fields are NULL**
   - For each CSV column, choose the table column (`(skip)` leaves it out). The default is the column of the same name, or by order if no name matches. Mapping no column, or the same column twice, is an error.
3. **Next** → **Import** in the confirmation dialog starts it.
4. **Cancel** on the notice rolls back every row inserted so far.

> **Caution**: all rows go in as a single transaction and are **rolled back at the first error**, except on engines other than InnoDB. The error message states **which line** of the CSV is the problem. Existing data is not deleted; rows are only **added**, so duplicate keys stop it with an error.

- All values are inserted as strings and the server converts them to the column type. Binary columns cannot be exchanged via CSV; export with **SQL INSERTs…** and load with **Restore…** or the editor.
- A **SQL INSERTs…** file has the same header and footer as a dump (`NO_AUTO_VALUE_ON_ZERO`, `FOREIGN_KEY_CHECKS=0`, UTC time zone), so a 0 in an AUTO_INCREMENT column does not become a new id when loaded again.
- In a one-column table, a NULL row is a blank line in CSV. Only a file with one mapped column reads a blank line as a NULL row (an empty string if **Empty fields are NULL** is off); otherwise blank lines are skipped.
- A leading UTF-8 BOM is ignored. A line can be up to 16 MB.

### Rename table / Rename view

1. Choose **Rename table…** (**Rename view…** for views).
2. Enter **New name** and click **Rename**. If it is empty or the same, nothing happens.
3. Click **Rename** once more in the confirmation dialog. Views, routines, and applications that used the old name will stop working.

### Truncate table

> **Warning**: **deletes every row** of the table and cannot be undone.

**Truncate table…** shows a confirmation dialog. The **Truncate table** button turns on only after you **type the table name**. Not available for views.

Tables of `mysql`, `sys`, `information_schema` and `performance_schema` (the server's own databases) are refused for truncate, drop, rename and CSV import. The exception is the summary tables of `performance_schema`, which can be truncated.

### Drop table / Drop view

> **Warning**: **permanently deletes** the table (or view); for a table its data goes too. This cannot be undone.

**Drop table…** (**Drop view…** for views) shows a confirmation dialog; the **Drop table** (**Drop view**) button turns on only after you **type the name**.

## Tools only MariaDB has

They appear when the connection is saved as **MariaDB**. If it is saved as MySQL, choose the MariaDB card in the connection's **Edit**.

| Right-click              | Menu                         | What it does                                                                                 |
| ------------------------ | ---------------------------- | -------------------------------------------------------------------------------------------- |
| A database               | **Create sequence…**         | Only the name is required; empty fields use the server default                               |
| A sequence               | **Set next number…**         | Can also go back. **Numbers already in use can come up again**                               |
| A system-versioned table | **Row history**              | Current and old rows in a new tab, with the period each was valid (`ROW_START`, `ROW_END`)   |
| A system-versioned table | **Rows at a point in time…** | The rows as of a time (the server's time zone) in a new tab. A date alone means its midnight |

Results with old rows (`FOR SYSTEM_TIME`) cannot be edited in the grid.

## Result grid right-click menu

Right-click a cell or column header in a MySQL query result. A cell outside the selection is selected first; inside the selection, the menu applies to the selected cells (or rows, or columns). For **computed columns** such as `COUNT(*)` or expressions, items like filter do not appear.

![Result grid cell right-click menu with the Copy submenu](../images/grid-menu.png)

### Copy

The **Copy** menu of a cell:

| Item                           | What is copied                                                                                                         |
| ------------------------------ | ---------------------------------------------------------------------------------------------------------------------- |
| **Value**                      | The value of the cell you right-clicked. Shown when one cell is selected                                               |
| **Selected cells**             | The values of the dragged range (tab-separated, no header). Shown instead of **Value** when several cells are selected |
| **Row** / **N rows**           | Every column of the selected rows (tab-separated, no header, one line per row)                                         |
| **Row as** › / **N rows as** › | The selected rows as **TSV**, **CSV**, **JSON**, **Markdown table**, **SQL INSERT**, **SQL UPDATE**, or **SQL DELETE** |

The **Copy** menu of a column header:

| Item                               | What is copied                                                                        |
| ---------------------------------- | ------------------------------------------------------------------------------------- |
| **Column name** / **Column names** | The column name(s), comma-separated                                                   |
| **Column values**                  | Every value of the column(s) (one line per row, tab-separated for several columns)    |
| **Result as** ›                    | The whole result as **TSV**, **CSV**, **JSON**, **Markdown table**, or **SQL INSERT** |

- Shift+click several column headers, then right-click one, and the menu applies to all of them.
- Value, Selected cells, Row, Column values, and TSV copy `NULL` as `NULL` and an empty string as an empty field, so the two stay apart. Tabs and line breaks become spaces (except in Value).
- CSV follows the same rules as export. A Markdown table escapes `|` and line breaks.
- **SQL INSERT** uses the table's name if the result came from one table, otherwise a `` `table` `` placeholder.
- **SQL UPDATE** and **SQL DELETE** appear in the cell menu only when the result came from one table and has no computed columns. See [Copying SQL INSERT, UPDATE, DELETE](#copying-sql-insert-update-delete).

### Filter › = this value / ≠ this value

Available on cells of columns that have a source table. **= this value** opens a **new tab** and **runs** ``SELECT * FROM `db`.`table` WHERE `column` = value LIMIT 100;`` right away (read-only). A `NULL` value is matched with `IS NULL`. **≠ this value** uses `<>` (`IS NOT NULL` for `NULL`).

### Follow foreign key

On a cell of a foreign key column, opens a new tab showing the **row in the other table** that the value points to. Example: a cell where `orders.user_id` is 8 → the row in `users` where `id = 8`.

- With several foreign keys, a dialog asks which to follow.
- In a self-join (`FROM employees e JOIN employees m`), the value comes from the side of the cell you clicked (`e` or `m`).
- If the value is `NULL` or a needed column is not in the result, a notice says why and nothing runs.
- On the first right-click, key information has not been read yet, so this item may appear on every cell. Once read (remembered for 60 seconds), it appears only on foreign key columns.

### Referencing rows

On a cell of a column such as a primary key, opens a new tab showing the **rows in other tables that point to this row**. Example: the `id` cell of `orders` → `shop.order_items (order_id)`. Choose the table in the submenu.

### Copying SQL INSERT, UPDATE, DELETE

**SQL INSERT**, **SQL UPDATE**, and **SQL DELETE** under **Copy** › **Row as** › build write statements from the selected rows and **copy them to the clipboard**. They are neither put in the editor nor run.

| Item     | Generated statement                                                                 |
| -------- | ----------------------------------------------------------------------------------- |
| `INSERT` | All selected rows as several `VALUES` of one statement                              |
| `UPDATE` | One statement per row. Non-primary-key columns in `SET`, the primary key in `WHERE` |
| `DELETE` | One statement per row. `WHERE` on the primary key                                   |

> **Safety note**: paste, check, then run them yourself. For `DELETE` and `UPDATE`, make sure `WHERE` points only at the rows you intend.

- For a **result mixing several tables** (JOIN, etc.) or with **computed columns**, **SQL UPDATE** and **SQL DELETE** do not appear (**SQL INSERT** uses a `` `table` `` placeholder). The column header menu does not have them.
- If there is **no primary key**, or the result lacks some primary key columns, `UPDATE` and `DELETE` **build the `WHERE` from the values of all selected columns and add `LIMIT 1`**, with the reason as an SQL comment. A `NULL` column is matched with `IS NULL`.
- Values are escaped as SQL literals. Numeric columns are unquoted and binary is written as `X'…'`.
- If the result has only some columns, the statements use only those. Check them.

## Confirmations that require typing a name

Irreversible deletions enable the button only after you **type the target's name**. If the name differs, the button stays off.

| Operation           | Name to type  | Button             |
| ------------------- | ------------- | ------------------ |
| **Drop database…**  | Database name | **Drop database**  |
| **Truncate table…** | Table name    | **Truncate table** |
| **Drop table…**     | Table name    | **Drop table**     |
| **Drop view…**      | View name     | **Drop view**      |

Other operations:

| Operation                           | Confirmation                                                                  |
| ----------------------------------- | ----------------------------------------------------------------------------- |
| **Restore…**                        | The `Restore database` dialog (a red button if tables will be `DROP`ped)      |
| **Rename table…**, **Rename view…** | A confirmation dialog after typing the new name                               |
| **Import CSV…**                     | A confirmation dialog (one transaction, rolled back at the first error)       |
| **Kill**, **Disconnect**            | A confirmation dialog                                                         |
| **Sync** apply                      | A confirmation dialog showing the script (type a name if there are red items) |

**Dump…**, **Export**, **Compare schema…**, and **Generate** do not change data, so they proceed without confirmation.

See also [Running queries](03-query.md), [Screen layout](02-layout.md), [MongoDB tools](07-mongodb-tools.md), and [Redis tools](08-redis-tools.md).
