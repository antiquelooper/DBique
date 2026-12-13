# Viewing results

When you run a query, the result appears in the results area below the editor. MySQL and Redis show a table (grid), and MongoDB shows a document view.

## Grid (MySQL, Redis)

| Feature           | How to use                                                                                                                                                                                                                                                                                                                                                     |
| ----------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Row numbers       | Shown on the left starting from 1. Clicking a number selects that whole row, and dragging up or down the numbers selects the rows in between.                                                                                                                                                                                                                  |
| Column width      | Drag the border between column headers. The widths are kept when you run again with the same columns.                                                                                                                                                                                                                                                          |
| View a whole cell | Double-click a cell to show the full value in a popup. If the value is long or JSON, the value panel opens instead of the popup ([Result tools](#result-tools)).                                                                                                                                                                                               |
| Selection         | Click or drag cells to choose a range. Clicking a column header selects the whole column, and clicking the top of the row number column (the top-left corner) selects every row. Click it again to clear. Press on a column header and drag sideways to select the columns you pass over (a press near the border between headers resizes the column instead). |
| Copy              | Select a cell or range and press `Ctrl+C`. Values are tab-separated; `NULL` is copied as `NULL` and an empty string as an empty field.                                                                                                                                                                                                                         |

- In the **JSON** copy format, columns with the same name get a suffix (`id`, `id_2`) so no value is lost.
- A `NULL` value is shown as `NULL` in faded text. An empty string is simply empty.
- Right-clicking a cell or column header in a result table opens a menu with copy formats, filter by value, follow a foreign key, generate SQL, and so on. These are available on MySQL results. See [MySQL tools](06-mysql-tools.md).
- Numbers are right-aligned (also numeric columns that arrive as text, such as BIGINT and DECIMAL). Objects and arrays are shown as one-line JSON.
- A value that is too long (over 500 characters) shows only its beginning in the cell, shortened with `…`. The double-click popup and copy contain the whole value.
- If a Redis result exceeds 1000 rows, only the first 1000 are shown and a warning appears at the right end of the result toolbar. A MySQL `SELECT` is fetched in pages instead of being cut off at 1000 rows (see "Multiple results and paging" below). Even for a very large result, only the visible part is drawn, so it does not slow down.
- A change statement (`INSERT`, `UPDATE`, `DELETE`, etc.) shows `Statement executed, N rows affected.` instead of a table.

### How MySQL values are shown

| Value                                | Display                                |
| ------------------------------------ | -------------------------------------- |
| `DATETIME`, `TIMESTAMP`              | In the form `2024-05-01T13:45:00`      |
| `DATE`, `TIME`                       | The text exactly as the server sent it |
| `DECIMAL`, large integers above 2^53 | As strings, to keep the exact digits   |
| `BIT`, `GEOMETRY`, binary            | `0x…` hexadecimal                      |
| `JSON` column                        | Text                                   |

### How Redis results look

| Response                                  | Table shape                               |
| ----------------------------------------- | ----------------------------------------- |
| A single value such as a string or number | One row in the `value` column             |
| Array, set (`LRANGE`, `SMEMBERS`, etc.)   | One row per element in the `value` column |
| Hash (`HGETALL`, etc.)                    | Two columns, `key` and `value`            |

Values that cannot be converted to text, such as binary, may appear as garbled characters.

## Multiple results and paging (MySQL)

### Result tabs and the Log

When you run two or more statements (`Run all`, or running a selection that contains several statements), tabs appear above the result.

- Each statement that returned rows gets its own **Result 1**, **Result 2**… tab. Hovering over a tab shows its statement. A statement with no table, such as `INSERT` or `UPDATE`, has no tab and appears only in the **Log**.
- The last **Log** tab shows the statements you ran (with very many, the first 500 lines are drawn and a **Show more** button adds 500 at a time), one line each in order: number, statement, result (`50 rows`, `3 affected`, `OK`, `Failed`, `Cancelled`, `Skipped`), and elapsed time. Failed lines are shown in red with the server's error message attached. Clicking `N rows` on a line that returned rows takes you to that result tab.
- By default it **stops at the first error**. The remaining statements are recorded as `Skipped` in the Log, and the result tabs so far remain. For a run that ended with an error or a stop, the Log tab opens first and a red dot is placed next to the tab. If you turn on the **Continue on errors** icon in the editor card header, only the statement that errored is marked as failed and execution continues.
- At most 20 result tabs are created; for statements after that, only the row count appears in the Log.
- When you run just one statement, the result appears without tabs, and an error appears in a red box as usual.
- When you move to another result tab or run again, and the current result has unapplied edits, it first asks whether it is OK to discard them.

### Paging

Below the result of a `SELECT` that returns rows (including `WITH … SELECT` and `UNION`) there is a page bar.

| Item          | How to use                                                                                                                     |
| ------------- | ------------------------------------------------------------------------------------------------------------------------------ |
| ‹ / ›         | Previous and next page. › is disabled on the last page.                                                                        |
| Page input    | Type a page number and press Enter to go to that page. If the total row count is known, `/ page count` is shown beside it.     |
| Rows 101–200  | The range of rows currently shown. The grid's row numbers also continue across pages as 101, 102….                             |
| Count         | Counts the total rows (`SELECT COUNT(*) FROM (…)`; the server gives up after 30 seconds). Afterwards `N rows in all` is shown. |
| Rows per page | Choose from 50, 100, or 200 (default 100). The choice is remembered, and the result is fetched again from the first page.      |

- At the bottom of the result, one more turn of the mouse wheel goes to the next page; at the top, scrolling up goes to the previous page. The next page starts at its top, the previous one at its bottom.
- The server fetches **only one page**. The next page is fetched by running the same statement again with `LIMIT … OFFSET …` added. So if the data changes in between, rows may shift or appear twice, and large `OFFSET`s can be slow. If order matters, use `ORDER BY`.
- The total row count is counted **only when you click Count**. `COUNT(*)` can take a long time on a large table, so it is not done automatically. When you reach the last page it is already known.
- A `LIMIT` you wrote in the statement (for example `LIMIT 250`, `LIMIT 20, 30`) limits the total rows as is. With a limit of 250 rows and a page size of 100, the pages have 100, 100, and 50 rows.
- The following statements are not paged and run as they are, showing up to 1000 rows (there is no page bar): `SHOW`, `EXPLAIN`, `DESCRIBE`, `CALL`, `INSERT`/`UPDATE`/`DELETE`, `SELECT … INTO`, `SELECT … FOR UPDATE`/`FOR SHARE`, and a non-numeric `LIMIT` such as `LIMIT @variable`.
- If the cell data of one result adds up to more than 64 MiB (big BLOBs or very long text), it stops before the row limit and the warning `Truncated: only the first N rows are shown` appears. Rows are cut whole, never a cell.
- Paging re-runs only the statement, so values created earlier with `SET @x = …` cannot be used on the next page. So in a script, the result of a second or later statement that reads an `@variable`, or that follows a temporary table (`CREATE TEMPORARY TABLE`) or a prepared statement (`PREPARE`), shows one line of explanation instead of the page bar, and has no next page, **Count**, export, or editing.
- **Edits apply only to the visible page.** If you change page or page size while there are unapplied edits, it first asks whether it is OK to discard them, and applying the edits fetches the same page again.

## MongoDB document view

Choose the view with the `List`, `JSON`, and `Table` buttons at the top right of the results area. The default is **List**. The view mode is kept when you run again.

### List

Shows documents as cards. Each field is one line: the bold text is the key and what follows is the value. Values are displayed so that their types are visible.

| Type               | Display                                                           |
| ------------------ | ----------------------------------------------------------------- |
| ObjectId           | `ObjectId('…')`                                                   |
| UUID               | `UUID('…')`                                                       |
| 64-bit integer     | `Long('…')`                                                       |
| Large decimal      | `Decimal128('…')`                                                 |
| Date               | `ISODate('…')`, followed by the date in your computer's time zone |
| Timestamp          | `Timestamp({ t: …, i: … })`                                       |
| Binary             | `Binary.createFromBase64('…', n)`                                 |
| Regular expression | `/pattern/options`                                                |
| Min/max key        | `MinKey()`, `MaxKey()`                                            |

- Nested objects and arrays are collapsed as `Object (n)` and `Array (n)`. Click to expand.
- The copy button at the top right of a card (**Copy document as JSON**) copies that document to the clipboard as JSON.
- Right-clicking a document or field opens a menu with copy, filter by value, sort, generate query, and so on. See [MongoDB tools](07-mongodb-tools.md).

### JSON

Shows the documents of the current page as one nicely indented JSON.

### Table

A table whose columns are the documents' top-level keys. If documents have different keys, the columns are the union of all keys, and missing cells appear as `NULL`. The grid works as described above.

### Paging

`find` and `aggregate` results come from the server one page at a time. List, JSON, and Table all show the documents of the current page.

- Choose the page size from the dropdown: 50, 100, or 200 (default 100).
- A range such as `1 – 100 of 500` is shown, and you move with the previous/next buttons (**Previous page**, **Next page**). Each page fetches the next documents in the same order.
- The number after `of` is the total. For a collection without a filter it is an estimate from the collection metadata, shown as `~N`; with a filter it is counted exactly. If the count does not finish within 5 seconds it shows as `N+`. `aggregate` knows its total only once you reach the last page.
- Running again returns to page 1.

## Result tools

These are the tools in the tool row above the grid (`🔍`, `Value`, `Export ▾`) and in the bar of the MongoDB document view. Redis results have no `Export ▾`. Screen text appears in English or Korean according to the language in Settings.

### Searching in results

After clicking the result to focus it, press `Ctrl+F` or click the `🔍` button, and a search bar appears above the result.

- It searches the cell text of the **rows currently loaded**, ignoring case. It does not ask the server again, so rows that were not loaded (after row 1000) cannot be found. `NULL` can be searched by typing `NULL`.
- Matching cells are highlighted, and the current match is highlighted more strongly. The search bar shows the position such as `3 of 17`, and `No matches` if there is no match.
- `Enter` goes to the next match and `Shift+Enter` to the previous (wrapping around at the end), and the arrow buttons do the same. Moving scrolls to and selects that cell. Close with `Esc`.
- In the List and JSON views of the MongoDB document view, it searches the text of the loaded documents (relaxed JSON) and marks matching documents (a strip on the left of the card, and a border for the current document). If a match is on another page, it jumps to that page. Table uses the grid's search.

### Value panel

The `Value` button opens a panel to the right of the grid that shows **the value of the selected cell**. It follows when you change the selection. Drag the panel's border to change its width, copy the value with `Copy`, and close with `×` or `Value`.

| Value                    | Panel appearance                                                                                  |
| ------------------------ | ------------------------------------------------------------------------------------------------- |
| Object, array, JSON text | Indented JSON. Fold and unfold with the arrows beside the lines                                   |
| Long text                | Shows everything with line wrapping                                                               |
| Binary column (`0x…`)    | A hex dump (offset, 16 bytes per line, ASCII) and the byte count. Only the first 64 KiB are drawn |
| `NULL`                   | `NULL`                                                                                            |

If the number tokens of JSON text would change when indented (integers over 16 digits, `10.50`, `1.0`), the panel shows the original text, and `Copy` of a string value always copies the original.

In a cell that cannot be edited, if the value is long (over 120 characters, or containing line breaks) or is an object, array, or JSON text, **double-clicking (or Enter) opens this panel instead of a popup**. Short values still show a popup as before, and editable cells open the editor.

### Exporting the whole result

Choose **CSV**, **JSON**, or **Excel (.xlsx)** from `Export ▾` in the tool row (for MongoDB, `Export ▾` in the document view bar), and it asks for a save location, then **runs the statement or command that produced the result again on the server and writes the entire result** to the file — not just the 1000 rows loaded on screen. When it finishes, it reports the row count, size, time, and path, like `Exported 5,000 rows (1.2 MB, 340 ms) to …`.

- Because it runs again, **only read-only queries** are allowed. For MySQL, only statements starting with `SELECT`, `WITH`, `SHOW`, `DESCRIBE`, `EXPLAIN`, `TABLE`, or `VALUES` work; `CALL`, `INSERT`, and input mixed with writing statements (`SELECT 1; DELETE …`) are refused before asking for a location. For MongoDB, only `find` and `aggregate` work, and pipelines containing `$out`/`$merge` are refused.
- The value rules for **CSV and JSON** are the same as for table export. See [MySQL tools](06-mysql-tools.md) and [MongoDB tools](07-mongodb-tools.md). In MySQL JSON, if column names collide because of a JOIN, the keys get suffixes like `id`, `id_2`.
- In **Excel**, the first row is a bold, frozen header. Numbers go in as numeric cells (integers and DECIMAL up to 15 digits), while dates, binary, and integers over 15 digits are text cells. `NULL` and missing fields are empty cells. A single cell holds at most 32,767 characters, so longer values are truncated, and you are told how many were truncated.
- Up to **1,000,000 rows** (documents) are written. If the result is longer, a file containing only the first 1,000,000 rows is created and you are told with a message like `The result has more …`. If you need more, add conditions to the query and export in parts.
- The file is written under a temporary name (`….dbique-part`) and renamed when finished. If it fails midway, the temporary file is deleted and any existing file at the chosen location is left as it was.
- For MySQL, **Cancel** on the progress notice stops the export. As with a failure, no file is written.

## Editing and deleting directly in results

In the MySQL grid and the MongoDB document view you can edit values and delete rows or documents directly. Your edits are **not saved immediately**; they pile up, and after you confirm the statements to run, they are applied all at once.

- If the result can be edited, the right end of the result toolbar shows `Editable`; otherwise `Read-only`. Hovering over `Read-only` shows the reason.
  - MySQL: the result must come from a single table, and all of that table's primary key columns must be in the result. Results with a JOIN, results with only computed columns, and tables or views without a primary key are read-only. A computed column (`COUNT(*)`, etc.) cannot be edited by itself.
  - MongoDB: the result must be from a `find` whose collection is known (without projection) or an aggregate that outputs documents as they are, and each document must have an `_id`.
- **Editing**: double-click a cell, select a cell and press Enter, or just start typing. Enter confirms and Esc cancels. An edited cell turns yellow, and the mark disappears if you restore the original value.
  - In MySQL, the server converts the text you type to the column type. Write binary columns as hexadecimal after `0x`. Set NULL with right-click → **Set to NULL**. Confirming an empty editor on a NULL cell gives an empty string, not NULL. This item appears only when the columns of the selected cells all allow NULL.
  - The MongoDB List view edits only single values such as numbers, strings, dates, and ObjectIds in place, and **keeps the original BSON type** (putting `abc` into an `int` is refused). For objects, arrays, and changing types, edit the whole document with right-click on the document → **Edit document (JSON)…** (`_id` cannot be changed). In the Table view too, top-level fields are edited like cells.
- **Deleting**: select a row (document card) and press the **Delete** key, and it is marked in red as a row to delete. Press again or use right-click → **Restore row** to undo.
- Use **Revert cell** / **Revert field** / **Revert document** in the right-click menu to undo an edit.
- When something has changed, a yellow bar appears above the result (`2 cells changed · 1 to delete`). **Discard** throws everything away, and **Review & apply…** (Ctrl+S; it does nothing while a dialog is open or Settings or Help covers the screen) shows the SQL or Mongo commands that will run and asks for confirmation. If anything is being deleted, the confirm button is red.
- Applying:
  - MySQL uses a single transaction. It checks that each row is found as exactly one row by primary key, and if even one fails (someone deleted it in the meantime, or a server error) it **rolls everything back** and tells you which row.
  - MongoDB first checks that every `_id` exists (if not, nothing is changed), then changes documents one at a time. If one fails midway, it stops there and tells you how many were applied.
  - On success, the same query is run again to refresh the result.
- If you re-run the query or close the tab without applying, it first asks whether it is OK to discard.
- While a query runs or a page loads, the result cannot be edited. Editing comes back when the new result arrives.

## Error display

When a query fails, a red box appears in the results area and the right end of the result toolbar shows `Failed`. The bold title of the box is the kind of error, and below it is the message the server gave.

| Title            | Meaning                                                                                            |
| ---------------- | -------------------------------------------------------------------------------------------------- |
| Connection error | Could not connect to the server. Check the address, port, account, TLS, and firewall.              |
| Query error      | The server rejected the query. A syntax or permission problem. Read the message.                   |
| Not found        | The target (key, table, etc.) does not exist.                                                      |
| Invalid input    | The input is not valid. For example, the MongoDB query is not JSON, or a Redis quote is not closed |
| AI error         | The AI request failed. See [AI assistant](09-ai.md).                                               |
| Error            | Any other internal error.                                                                          |

Troubleshooting is also described in [Shortcuts and tips](11-tips.md).
