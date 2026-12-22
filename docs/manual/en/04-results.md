# Viewing results

MySQL, PostgreSQL, SQLite, and Redis show a table (grid); MongoDB shows a document view.

## Grid

- **Selection**: click or drag cells to choose a range. A row number selects the row, a column header the column, and the top-left corner every row; click again to clear. Dragging across numbers or headers extends the selection (near a header border, the drag resizes the column).
- **Copy**: `Ctrl+C`. Tab-separated; `NULL` is copied as `NULL`, an empty string as an empty field. In the **JSON** copy format, columns with the same name get a suffix (`id`, `id_2`).
- **View a whole cell**: double-click for a popup; if the value is long or JSON, the value panel opens instead ([Result tools](#result-tools)). Values over 500 characters are shortened with `…` in the cell, but the popup and copy contain the whole value.
- Right-clicking a cell or column header opens a menu with copy formats, filter by value, follow a foreign key, and generate SQL (MySQL, PostgreSQL, SQLite). See [MySQL tools](06-mysql-tools.md).
- A Redis result shows only the first 1000 rows, with a warning at the right end of the toolbar. Reading statements in MySQL, PostgreSQL, and SQLite are paged instead (below).
- A change statement (`INSERT`, `UPDATE`, `DELETE`, etc.) shows `Statement executed, N rows affected.`

### How MySQL values are shown

| Value                                | Display                                |
| ------------------------------------ | -------------------------------------- |
| `DATETIME`, `TIMESTAMP`              | In the form `2024-05-01T13:45:00`      |
| `DATE`, `TIME`                       | The text exactly as the server sent it |
| `DECIMAL`, large integers above 2^53 | Strings (exact digits)                 |
| `BIT`, `GEOMETRY`, binary            | `0x…` hexadecimal                      |

For how PostgreSQL and SQLite values are shown, see [PostgreSQL](13-postgres.md#values) and [SQLite](12-sqlite.md#running-sql).

### How Redis results look

A single value is one row in the `value` column; an array or set (`LRANGE`, `SMEMBERS`, etc.) is one row per element; a hash (`HGETALL`, etc.) has two columns, `key` and `value`. Values that cannot be converted to text may appear garbled.

## Multiple results and paging (MySQL, PostgreSQL, SQLite)

### Result tabs and the Log

Running two or more statements (`Run all`, or a selection with several statements) adds tabs above the result.

- Each statement that returned rows gets a **Result 1**, **Result 2**… tab (at most 20; later statements show only their row count in the Log). A statement with no table appears only in the **Log**.
- The **Log** tab lists each statement with number, statement, result (`50 rows`, `3 affected`, `OK`, `Failed`, `Cancelled`, `Skipped`), and elapsed time. Failed lines carry the server's error message; clicking `N rows` goes to that result tab. Past 500 lines, **Show more** loads more.
- By default it **stops at the first error**. The rest are logged as `Skipped` and the Log tab opens first. With **Continue on errors** in the editor card header on, only the failing statement is marked failed and execution continues.
- A single statement shows its result without tabs, and an error in a red box.
- Switching result tabs or running again with unapplied edits asks whether to discard them.

### Paging

A `SELECT` that returns rows (including `WITH … SELECT` and `UNION`) has a page bar below the result. For which statements PostgreSQL and SQLite page, see [PostgreSQL](13-postgres.md#pages-and-count) and [SQLite](12-sqlite.md#running-sql).

| Item          | How to use                                                                                                    |
| ------------- | ------------------------------------------------------------------------------------------------------------- |
| Count         | Counts the total rows with `SELECT COUNT(*) FROM (…)` (30-second limit). Afterwards `N rows in all` is shown. |
| Rows per page | 50, 100, or 200 (default 100). Remembered; changing it refetches from the first page.                         |

- One more wheel turn at the bottom of the result goes to the next page; at the top, to the previous page.
- The server fetches **only one page**. The next page re-runs the same statement and skips the earlier rows (MySQL adds `LIMIT … OFFSET …`), so if the data changes in between, rows may shift or repeat, and later pages are slower. If order matters, use `ORDER BY`.
- The total is counted **only when you click Count**. On the last page it is already known.
- A `LIMIT` you wrote (`LIMIT 250`, `LIMIT 20, 30`) caps the total rows.
- In MySQL, these run unpaged and show up to 1000 rows: `SHOW`, `EXPLAIN`, `DESCRIBE`, `CALL`, `INSERT`/`UPDATE`/`DELETE`, `SELECT … INTO`, `SELECT … FOR UPDATE`/`FOR SHARE`, and a non-numeric `LIMIT` such as `LIMIT @variable`.
- If the cell data adds up to more than 64 MiB, rows are cut whole and the warning `Truncated: only the first N rows are shown` appears.
- Paging re-runs only the statement, so values from an earlier `SET @x = …` and temporary tables are unavailable. In MySQL, in a script, the result of a second or later statement that reads an `@variable`, or that follows a temporary table (`CREATE TEMPORARY TABLE`) or `PREPARE`, shows one line of explanation instead of the page bar, with no next page, **Count**, export, or editing. With **Keep session** on, a MySQL, SQLite, or PostgreSQL tab goes on using those values and tables ([Running queries](03-query.md#keep-session)).
- **Edits apply only to the visible page.** With unapplied edits, changing page or page size asks whether to discard them; applying refetches the same page.

## MongoDB document view

Choose the view with the `List`, `JSON`, and `Table` buttons at the top right. The default is **List**, kept when you run again.

### List

Documents as cards. Values show their type: `ObjectId('…')`, `UUID('…')`, `Long('…')`, `Decimal128('…')`, `ISODate('…')` (followed by the date in your time zone), `Timestamp({ t: …, i: … })`, `Binary.createFromBase64('…', n)`, `/pattern/options`, `MinKey()`/`MaxKey()`.

- Nested objects and arrays are collapsed as `Object (n)` and `Array (n)`; click to expand.
- **Copy document as JSON** at the top right of a card copies that document.
- Right-clicking a document or field opens a menu with copy, filter by value, sort, and generate query. See [MongoDB tools](07-mongodb-tools.md).

### JSON

The current page's documents as one indented JSON.

### Table

Columns are the documents' top-level keys. If keys differ, the columns are the union and missing cells show `NULL`.

### Paging

`find` and `aggregate` results come from the server one page at a time. All three views show the current page.

- Page size: 50, 100, or 200 (default 100). Move with **Previous page** and **Next page**.
- The number after `of` in `1 – 100 of 500` is the total: an estimate shown as `~N` for a collection without a filter; an exact count with a filter, shown as `N+` if it does not finish within 5 seconds. `aggregate` knows its total only on the last page.
- If the text and binary data of a page's documents add up to more than 64 MiB, the page is cut at a whole document and the warning `Truncated: only the first N rows are shown` appears.
- Running again returns to page 1.

## Result tools

The tool row above the grid (`🔍`, `Value`, `Export ▾`) and the bar of the MongoDB document view. Redis results have no `Export ▾`.

### Searching in results

Focus the result and press `Ctrl+F`, or click `🔍`.

- It searches the cell text of the **rows currently loaded**, ignoring case. It does not ask the server again, so rows not loaded (after row 1000) are not found. Search `NULL` by typing `NULL`.
- `Enter` goes to the next match, `Shift+Enter` to the previous (wrapping around); `Esc` closes. With no match it shows `No matches`.
- In the MongoDB List and JSON views, it searches the text of the loaded documents (relaxed JSON); a match on another page jumps to that page. Table uses the grid's search.

### Value panel

`Value` opens a panel to the right of the grid showing **the selected cell's value**. Drag its border to resize, copy with `Copy`, close with `×` or `Value`.

| Value                    | Panel appearance                                               |
| ------------------------ | -------------------------------------------------------------- |
| Object, array, JSON text | Indented JSON; fold with the arrows beside the lines           |
| Binary column (`0x…`)    | A hex dump and the byte count. Only the first 64 KiB are drawn |

If indenting would change a JSON number (integers over 16 digits, `10.50`, `1.0`), the panel shows the original text. `Copy` of a string value always copies the original.

In a cell that cannot be edited, a long value (over 120 characters, or with line breaks) or an object, array, or JSON text **opens this panel on double-click (or Enter) instead of a popup**.

### Exporting the whole result

Choose **CSV**, **JSON**, or **Excel (.xlsx)** from `Export ▾` (for MongoDB, in the document view bar), pick a save location, and it **re-runs the statement or command on the server and writes the entire result**, not just the 1000 rows loaded. When it finishes, it reports the row count, size, time, and path, like `Exported 5,000 rows (1.2 MB, 340 ms) to …`.

- Because it re-runs, **only read-only queries** are allowed. For MySQL, only statements starting with `SELECT`, `WITH`, `SHOW`, `DESCRIBE`, `EXPLAIN`, `TABLE`, or `VALUES`; `CALL`, `INSERT`, and input mixed with writing statements (`SELECT 1; DELETE …`) are refused before asking for a location. For MongoDB, only `find` and `aggregate`; pipelines with `$out`/`$merge` are refused.
- PostgreSQL and SQLite refuse a writing statement before asking for a location. The export re-runs on another connection (for PostgreSQL, in a read-only transaction), so temporary tables made by earlier statements are not visible.
- **CSV and JSON** value rules are the same as for table export ([MySQL tools](06-mysql-tools.md), [MongoDB tools](07-mongodb-tools.md), [PostgreSQL](13-postgres.md#export-and-csv-import), [SQLite](12-sqlite.md#export-and-csv-import)). In MySQL JSON, column names that collide because of a JOIN get suffixes like `id`, `id_2`.
- **Excel**: the first row is a bold, frozen header. Numbers are numeric cells (integers and DECIMAL up to 15 digits); dates, binary, and integers over 15 digits are text cells; `NULL` and missing fields are empty. A cell holds at most 32,767 characters; longer values are truncated and you are told how many.
- At most **1,000,000 rows** (documents) are written; a longer result is cut with a message like `The result has more …`. Add conditions and export in parts.
- The file is written under a temporary name (`….dbique-part`) and renamed when finished. On failure the temporary file is deleted and any existing file is left as it was.
- **Cancel** on the progress notice stops the export without writing a file.

## Editing and deleting directly in results

In the MySQL, PostgreSQL, and SQLite grids and the MongoDB document view you can edit values and delete rows or documents. Edits are **not saved immediately**; they pile up and are applied all at once after you confirm the statements to run.

- The right end of the result toolbar shows `Editable` or `Read-only`; hover `Read-only` for the reason.
  - MySQL: the result must come from a single table and include all of its primary key columns. Results with a JOIN, computed columns (`COUNT(*)`, etc.), or tables and views without a primary key cannot be edited.
  - PostgreSQL: a plain `SELECT` from one table that includes the whole primary key (or, without one, a NOT NULL unique key). Views, joins, subqueries, `WITH`, and `UNION` cannot be edited ([PostgreSQL](13-postgres.md#result-editing-and-the-grid-menu)).
  - SQLite: a plain `SELECT` from one table of `main` that includes the whole primary key (or, without one, the `rowid`). Views, joins, subqueries, `WITH`, `UNION`, and temporary tables cannot be edited ([SQLite](12-sqlite.md#result-editing-and-the-grid-menu)).
  - MongoDB: the result must be from a `find` whose collection is known (without projection) or an aggregate that outputs documents as they are, and each document must have an `_id`.
- **Editing**: double-click a cell, select it and press Enter, or just type. Enter confirms, Esc cancels. An edited cell turns yellow.
  - MySQL: the server converts the text to the column type. Write binary as hexadecimal after `0x`. Set NULL with right-click → **Set to NULL** (only when all selected columns allow NULL). Confirming an empty editor on a NULL cell gives an empty string.
  - PostgreSQL: the server converts the text to the column type. Write `bytea` as hexadecimal after `0x`. Generated columns and `GENERATED ALWAYS` identity columns cannot be edited.
  - SQLite: in INTEGER, REAL, and NUMERIC columns, text that reads as a number is stored as a number; elsewhere it is stored as text. BLOB columns take only `0x…`. Generated columns cannot be edited.
  - MongoDB List: only single values (numbers, strings, dates, ObjectIds) are edited in place, and the **original BSON type is kept** (`abc` into an `int` is refused). For objects, arrays, and type changes, use right-click on the document → **Edit document (JSON)…** (`_id` cannot be changed). In Table, top-level fields are edited like cells.
- **Adding rows** (MySQL, PostgreSQL, SQLite): **Add row** in the toolbar puts a green new row at the top of the grid; type into it as when editing a cell. A cell you leave alone is left out of the `INSERT`, and shows in italics what it will get.
  - `auto` (auto-increment, identity, `rowid`), `default …`, `NULL`, or a red `required` (needs a value). Generated columns take no input.
  - For an empty string, open the cell and confirm it with Enter; for NULL, use right-click → **Set to NULL**. **Clear input** leaves the cell alone again.
  - Nothing can be applied while a `required` cell is empty. When a column missing from the result is required, **Add row** is off; hover it for the column.
  - **Delete**, or right-click → **Remove new row**, drops a new row at once. Find does not search new rows.
- **Deleting**: select a row (document card) and press **Delete**; it is marked red. Press again or use right-click → **Restore row** to undo.
- **Revert cell** / **Revert field** / **Revert document** in the right-click menu undo an edit.
- Pending changes show a yellow bar above the result. **Discard** throws everything away. **Review & apply…** (Ctrl+S; does nothing while a dialog is open or Settings or Help covers the screen) shows the SQL or Mongo commands and asks for confirmation; the confirm button is red if anything is being deleted.
- Applying:
  - MySQL, PostgreSQL, and SQLite use a single transaction. They check that each row matches exactly one row by its key; if even one fails, everything is **rolled back** and you are told which row. Deletes run first, then updates, then new rows, which are called `New row 1`, `New row 2` from the top.
  - MongoDB first checks that every `_id` exists (if not, nothing is changed), then changes documents one at a time. If one fails, it stops there and tells you how many were applied.
  - On success, the same query is re-run to refresh the result. An added row may not be on the current page, depending on the order and conditions.
- Re-running the query or closing the tab without applying asks whether to discard. Editing is unavailable while a query runs or a page loads.

## Error display

A failed query shows a red box with the kind of error (bold title) and the server's message.

| Title            | Meaning                                                                   |
| ---------------- | ------------------------------------------------------------------------- |
| Connection error | Could not connect. Check the address, port, account, TLS, and firewall.   |
| Query error      | The server rejected the query. A syntax or permission problem.            |
| Not found        | The target (key, table, etc.) does not exist.                             |
| Invalid input    | For example, a MongoDB query that is not JSON, or an unclosed Redis quote |
| AI error         | See [AI assistant](09-ai.md).                                             |
| Error            | Any other internal error.                                                 |

Troubleshooting is also described in [Shortcuts and tips](11-tips.md).
