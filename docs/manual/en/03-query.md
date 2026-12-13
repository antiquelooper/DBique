# Running queries

Type a query in the editor of a query tab and run it. The query format differs by engine.

## How to run

The shortcuts in the table are the defaults and can be changed in **Settings → Keyboard** ([Settings](10-settings.md)). When you change one, the keys shown in button tooltips and menus change too.

| Action                     | How                                                                                                     |
| -------------------------- | ------------------------------------------------------------------------------------------------------- |
| Run                        | `Ctrl+Enter` or the **Run** button at the right end of the editor card header                           |
| Run only the selected part | Drag to select the part in the editor, then run                                                         |
| Run all statements         | `Ctrl+Shift+Enter` or the **Run all** icon in the header                                                |
| Show the execution plan    | `Ctrl+Shift+E` or the **Explain** icon in the header (puts `EXPLAIN` in front of the current statement) |
| Keep going after errors    | Turn on the **Continue on errors** icon in the header. The setting is remembered                        |
| Stop a running query       | The red **■ Stop** button that appears in place of **Run** while running, or `Ctrl+.`                   |
| Format the query           | `Alt+Shift+F` or **Format query** in the editor's right-click menu                                      |
| Open/close history         | The **History** icon in the header or `Ctrl+H` (see "Query history" below)                              |

The icons in the header have no text; hover over one to see its name and shortcut.

- **MySQL** runs the editor text one statement at a time, split on `;`. A `;` inside strings (`'…'`, `"…"`), backticks, and comments (`-- `, `#`, `/* */`) does not split statements, and you can change the delimiter with a line such as `DELIMITER $$`, so you can paste procedures as they are.
  - `Ctrl+Enter` runs **only the statement under the cursor**. The statement that will run is lightly highlighted in the editor so you know in advance. With the cursor on a blank line or comment between statements, it is the statement just above; before the first statement, it is the first statement.
  - If there is a selection, only that part runs. If the selection contains several statements, all of them run in order. **Run all** with a selection also runs only the statements inside the selection. A `DELIMITER` line above the selection still applies to it, so selecting the body of a procedure below `DELIMITER $$` runs it as one statement ending at `$$`.
  - **Run all** runs the statements top to bottom on the same connection, so after `SET @x = 1;` you can use `@x` on the next line. Results appear in **Result 1, 2…** tabs, one per statement, and the execution record in the **Log** tab ([Viewing results](04-results.md)). By default it stops at the first error, and the rest are marked `Skipped`.
  - **Explain current** runs the statement with `EXPLAIN` in front (it does not use `EXPLAIN ANALYZE`, because that actually executes the statement). If the statement already starts with `EXPLAIN` or `DESCRIBE`, it runs as is.
  - **Stop** aborts the query running on the server (`KILL QUERY`). The aborted statement is recorded as `Cancelled` in the Log, and later statements do not run. The same connection can still be used.
  - **Format query** lays out the selection, or the whole editor text when nothing is selected, for reading: upper-case keywords, 2-space indents, and a blank line between statements. Strings, comments, backtick names, and `?` placeholders stay as they are. One `Ctrl+Z` undoes it. Text it cannot parse (an unclosed quote, for example) and text with `DELIMITER` lines are left unchanged, and a notice says why. You can still select the statements between `DELIMITER` lines and format those.
- **MongoDB** also runs statement by statement. Statements are separated by `;` or a **blank line** (a `;` or blank line inside brackets, strings, or comments does not separate). `Ctrl+Enter`, selection, `Run all`, `Continue on errors`, `Explain current`, `Stop`, and `Format query` work the same way as with MySQL. Details are in [MongoDB](#mongodb) below.
  - In MongoDB, **Format query** lays out shell syntax: objects and arrays are expanded one key per line with 2-space indents. Blank lines between statements are kept (several fold into one) and no new ones are added, so statements split the same way as before. Text inside strings and shell commands such as `use` and `show` stay as they are, and half-written text is formatted as far as possible without an error.
- **SQLite** runs like MySQL, statement by statement on one connection, with SQLite's own rules (no `#` comments, no `DELIMITER`; a `CREATE TRIGGER … BEGIN … END;` is one statement). **Explain current** shows `EXPLAIN QUERY PLAN`. Each run opens the database file anew, so see [SQLite](12-sqlite.md) for what does and does not carry over between runs.
- **PostgreSQL** runs like MySQL, statement by statement on one connection, with PostgreSQL's own rules (a `;` inside a dollar quote such as `$$…$$` does not split, so function bodies can be pasted as they are). It connects to each database separately and resets the connection after each run, so see [PostgreSQL](13-postgres.md) for what carries over between runs.
- **Redis** has no editor. The query tab is a command line (CLI) and there is no Run button. See the "Redis" section below.
- While running, `Running…` appears at the right end of the result toolbar and the **Run** button turns into a red **Stop**. The Run all, Explain, and Continue on errors icons are disabled; the History icon stays usable.
- Queries run in the current DB. The current DB is shown in the database chip of the editor card header, and changes when you click a database in the sidebar or pick one from the chip's list (`⌄`); the chip is disabled while a query runs. A tab opened from a table or collection is tied to that database: a sidebar click does not move it, only the chip, MySQL `USE`, or MongoDB `use` does. A tab moved to another database that way is no longer that table's tab: the sidebar highlight moves to the new database, and opening the table again opens a new tab. Tabs opened from a table are numbered like the others (`Query 2`) (for Redis it is set per tab; see [Redis key browser](05-redis.md)). If nothing has been chosen, the connection's default Database is used.
- MySQL results are fetched from the server one page at a time (100 rows by default) and paged through ([Viewing results](04-results.md)). MongoDB `find` and `aggregate` are also fetched one page at a time (100 documents by default). Statements that cannot be paged (MySQL `SHOW`, `EXPLAIN`, `CALL`, etc.; other MongoDB commands such as `count`) and Redis fetch at most 1000 rows (1000 documents for MongoDB), and if there are more, the right end of the result toolbar shows `Truncated: only the first N rows are shown`. Use `LIMIT` or conditions to fetch only what you need.

## Double-clicking tables and collections

Double-clicking a table (MySQL, PostgreSQL, SQLite) or collection (MongoDB) in the sidebar opens a query tab with that name, puts a read-only default query in the editor, and runs it right away. If a tab with the same name already exists, you are taken to it. If that tab's editor is empty or still holds the default query, the query runs again; if you have written your own, your query and its results are left as they are.

| Engine     | Default query inserted                      |
| ---------- | ------------------------------------------- |
| MySQL      | ``SELECT * FROM `db`.`table` LIMIT 100;``   |
| PostgreSQL | `SELECT * FROM "schema"."table" LIMIT 100;` |
| SQLite     | `SELECT * FROM "table" LIMIT 100;`          |
| MongoDB    | `db.collection.find({}).limit(100)`         |

Double-clicking a Redis key opens a key tab instead of running a query. See [Redis key browser](05-redis.md).

## MySQL

Type ordinary SQL.

```sql
SELECT id, name, email
FROM shop.users
WHERE created_at >= '2024-01-01'
ORDER BY id DESC
LIMIT 50;
```

- You can write several statements at once and run them one at a time or all together using the methods above. With two or more statements, each gets its own result tab.
- **`USE <db>` changes this tab's database.** When it succeeds, the name in the database chip changes, and later statements in the same script and later runs use that database. The name may be in backticks (`` `my db` ``). A result remembers the database it ran in, so paging and Count use that database even if a `USE` came later.
- If a statement such as `SELECT` produces a result table, it is shown as a grid; statements such as `INSERT`, `UPDATE`, and `DELETE` show `Statement executed, N rows affected.`
- Statements that change data run immediately without confirmation. Always check the condition (`WHERE`) before running.
- How values are displayed is described in [Viewing results](04-results.md).

## MongoDB

Write with the same syntax as the mongo shell (mongosh).

```js
db.users
  .find({ age: { $gt: 30 } })
  .sort({ name: 1 })
  .limit(10);
```

DBique **only reads the text and does not execute it.** So variables (`var x = 1`), functions, loops, and arithmetic (`1 + 2`) cannot be used; if you use them you get an error that tells you where the problem is, such as `line 3, column 9: …`. The older style of **JSON command documents** (`{"find": "users", …}`) also runs as is; if the text starts with `{` it is read as a JSON command document.

- A database to run against is required. Choose one in the sidebar or set the connection's Database. Without one you get the error `Select a database to run the MongoDB command on`.
- **Splitting statements**: a `;` or a blank line ends a statement. Writing a chain across several lines is fine (for example `.sort(…)` on the next line), but put a `;` or a blank line between statements. With neither, just a line break gives the error `separate statements with ; or a blank line`. A `{ … }` JSON command document is one statement up to its closing `}`.
- **Comments** may use `//` and `/* */`, and trailing commas in objects and arrays, unquoted keys, and single-quoted strings are accepted too.
- Write statements (`insertOne`, `updateMany`, `deleteMany`, etc.) run immediately without confirmation. However, Production connections ask first and Read-only connections refuse ([Getting started](01-start.md)). When you run several statements at once, it asks if any of them writes.

### Querying

```js
db.users
  .find({ age: { $gt: 30 } }, { name: 1, age: 1 })
  .sort({ age: -1 })
  .limit(50)
  .skip(0);
db.users.findOne({ _id: ObjectId("65a1b2c3d4e5f60718293a4b") });
db.users.countDocuments({ status: "active" });
db.users.estimatedDocumentCount();
db.users.distinct("city", { age: { $gte: 18 } });
```

After `find` you can chain `.sort()`, `.limit()`, `.skip()`, `.project()`, `.hint()`, `.collation()`, `.maxTimeMS()`, `.batchSize()`, `.min()`, and `.max()`; `.toArray()` and `.pretty()` are accepted but do nothing.

Use `aggregate` for aggregation (you can chain `.hint()`, `.collation()`, `.maxTimeMS()`, `.batchSize()`, and `.allowDiskUse()`).

```js
db.orders.aggregate([
  { $match: { status: "paid" } },
  { $group: { _id: "$customer", total: { $sum: "$amount" } } },
  { $sort: { total: -1 } },
]);
```

If a collection name is not a valid identifier, write `db.getCollection("my-orders")` or `db["my-orders"]`. A name with a dot such as `db.system.users` is the collection `system.users`.

### Insert, update, delete

```js
db.users.insertOne({ name: "Kim", age: 31 });
db.users.insertMany([{ name: "Lee" }, { name: "Park" }], { ordered: false });
db.users.updateOne({ name: "Kim" }, { $set: { age: 32 } });
db.users.updateMany(
  { age: { $lt: 18 } },
  { $set: { minor: true } },
  { upsert: false },
);
db.users.replaceOne({ name: "Kim" }, { name: "Kim", age: 33 });
db.users.deleteOne({ name: "Kim" });
db.users.deleteMany({ minor: true });
```

The second argument of `updateOne`/`updateMany` must contain an operator such as `$set` (or an aggregation pipeline array). Writing `{ age: 32 }` without an operator would replace the whole document, so you get an error telling you to use `replaceOne`. Conversely, the new document of `replaceOne` must not contain operators. `deleteOne`/`deleteMany` require a filter (`{}` counts).

The number of affected documents appears at the right end of the result toolbar as `N affected`.

### Indexes and other commands

```js
db.users.createIndex({ email: 1 }, { unique: true })
db.users.getIndexes()
db.users.dropIndex("email_1")
db.runCommand({ ping: 1 })
db.getName()
show dbs
show collections
use shop
```

- If you give no name, `createIndex` names the index like the shell does, in the form `email_1` or `a_1_b_-1`.
- With `db.runCommand({ … })` you can send any other database command the server understands (a single string such as `db.runCommand("ping")` works too).
- **`use <db>` changes this tab's database.** The name in the database chip changes, and later statements in the same script also run in that database. A result remembers the database it ran in, so even if another `use` came later, paging fetches from the same database.
- `show dbs` shows the list of databases, and `show collections` the collections of the current database, as documents.

### Writing values

| Type                    | How to write                                                                                                    |
| ----------------------- | --------------------------------------------------------------------------------------------------------------- |
| String, boolean, null   | `"abc"`, `'abc'`, `true`, `false`, `null` (`undefined` is null)                                                 |
| Number                  | `5`, `-2.5`, `1e3`, `NaN`, `Infinity`                                                                           |
| Regular expression      | `/^kim/i` (flags `i m s x u`)                                                                                   |
| ObjectId                | `ObjectId("65a1b2c3d4e5f60718293a4b")`; `ObjectId()` makes a new ID                                             |
| Date                    | `ISODate("2024-01-31T10:00:00Z")`, `new Date("2024-01-31")`, `new Date(ms)`                                     |
| 64-bit / 32-bit integer | `NumberLong("9007199254740993")`, `NumberInt(5)` (aliases `Long`, `Int32`)                                      |
| Double, decimal         | `Double(1)`, `NumberDecimal("1.25")` (alias `Decimal128`)                                                       |
| UUID, binary, others    | `UUID("123e4567-e89b-12d3-a456-426614174000")`, `BinData(0, "AQID")`, `Timestamp(1, 2)`, `MinKey()`, `MaxKey()` |

- Date strings without a time zone are read as UTC (the same as `ISODate()`).
- A whole number is stored as **Int32** (within `±2147483647`), as **Int64** if larger, and as **double** if larger still or if it has a decimal point or exponent. `1.0` is a double.
- Extended JSON values such as `{"$oid": "…"}` and `{"$numberLong": "…"}` are read as they are.

### JSON command documents

A statement starting with `{` is read as one command document. **The first key is the command name** and its value is the collection name. It behaves like the same command in shell syntax.

```json
{
  "find": "users",
  "filter": { "age": { "$gt": 30 } },
  "sort": { "age": -1 },
  "limit": 50
}
```

```json
{ "insert": "users", "documents": [{ "name": "Kim", "age": 31 }] }
```

The `insert`, `update`, and `delete` commands show the affected count at the right end of the result toolbar. Other commands, such as `{ "create": "equipment" }` to create a collection, can be sent too. A response that is not a document (such as `{"ok": 1}`) is shown as a single document.

### Paging and the total document count

`find` and `aggregate` results are fetched from the server **one page** at a time (50/100/200 documents, 100 by default). Choose the page size in the bar above the results (in List, JSON, and Table alike) and move with previous/next. Changing the size fetches again from the first page. Results with more than 1000 documents can be viewed to the end.

- To keep pages from overlapping or skipping, documents are fetched in **`_id` order**. When you use `sort`, its order is used as is (sorting on a field with many equal values can make pages overlap at their edges). For aggregation, an `_id` sort is appended at the end. It is not appended when there is a stage where order matters (`$sort`, `$sortByCount`, `$setWindowFields`, `$fill`, `$densify`, `$geoNear`, `$search`, `$sample`, and so on) or a stage that reshapes documents (`$project`, `$unwind`, `$addFields`/`$set`, `$unset`, `$replaceRoot`/`$replaceWith`, `$unionWith`), because a sort after those would rerun the whole pipeline for every page. If the order matters there, add a `$sort` yourself.
- For **views** and **time-series collections** no `_id` sort is appended and documents come in the server's order (a view's own pipeline order). A view has no `_id` index, so the sort would cover the whole view for every page, and a time-series collection has no `_id` index.
- If `find` uses `.limit(250)` or `.skip(10)`, paging happens within that range.
- The bar shows the total together with the first page, like `1 – 100 of ~1,234`. With no filter it is an estimate from collection metadata, so **`~`** is placed in front (hover for an explanation); with a filter it is actually counted and exact. If counting takes more than 5 seconds it is shown as **`1,234+`** (at least the number found so far). A view or a time-series collection is counted by reading its documents even without a filter, so the 5-second limit applies there too. Once you reach the last page the exact value is known. `aggregate` would have to run the pipeline once more to count, so it does not count the total, and tells you when you reach the last page.
- If you page with unapplied changes, it first asks whether to discard them, like editing in [Viewing results](04-results.md).

### Execution plans and stopping

- **Explain current** appends `.explain("executionStats")` to the statement at the cursor and runs it (JSON commands are wrapped as `{"explain": …}`). Only `find`, `aggregate`, `countDocuments`, and `distinct` can be explained, and it does not change data.
- **Stop** aborts the statement running on the server (`killOp`). The aborted statement is recorded as `Cancelled` in the Log, and later statements do not run. At the moment a write statement was sent, the server may already have processed it. It also stops an `EXPLAIN` and the count of the total. If you wrote a `comment` yourself, it is sent to the server wrapped as a `{dbique: …, comment: …}` document, so look for that shape when you search the server log or profiler by `comment`. MongoDB 4.4 or later is required.

## Redis

A Redis query tab is a **CLI** instead of an editor and a result grid. The commands you ran and their responses pile up at the top, and the `db0>` in front of the input line at the bottom is this tab's DB. There is no Run button; press `Enter` in the input line to run. Commands use the same format as `redis-cli`.

```
GET session:xyz
HGETALL user:1
SCAN 0 MATCH user:* COUNT 100
SET greeting "hello world"
```

| Action                         | How                                                                                                                                                             |
| ------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Run                            | `Enter`. An `Enter` that only confirms a character during IME (e.g. Korean) composition does not run                                                            |
| New line                       | `Shift+Enter`                                                                                                                                                   |
| Previous/next command          | `↑` / `↓` (on the first/last line of the input). Going all the way down returns to what you were typing                                                         |
| Search history                 | `Ctrl+R` → type a search term (case-insensitive). Press `Ctrl+R` again for older commands, `Enter` to bring it to the input line (does not run), `Esc` to close |
| Complete command and key names | `Tab`                                                                                                                                                           |
| Clear the screen               | `Ctrl+L`, type `clear`, or the **Clear** icon in the card header (does not go to the server)                                                                    |
| Clear history                  | **Clear history** in the tool row                                                                                                                               |
| Run several commands at once   | Paste several lines, or write several lines with `Shift+Enter`, then press `Enter`                                                                              |

### Input rules

- Arguments are separated by whitespace. Wrap values that contain spaces in quotes.
- Inside double quotes you can use the escapes `\n`, `\r`, `\t`, `\\`, `\"`, and `\xHH` (one byte in hexadecimal).
- Inside single quotes only `\'` is an escape; everything else is literal.
- A backslash outside quotes is passed through as is, so a pattern such as `user\*` works unchanged.
- If a quote is not closed you get `(error) Unterminated double quote` or `Unterminated single quote`.
- Commands run in this tab's DB (`db0`, `db1`…). Running `SELECT 3` changes the prompt and the DB chip in the card header to `db3`, and later commands run in DB 3. You can also pick the DB from the chip. It moves independently of the sidebar's DB. A new query tab opens with the sidebar's DB ([Redis key browser](05-redis.md)).
- When you paste several lines, each line runs in order and each response is shown. It **stops at the first error** and tells you how many lines did not run. A line break inside quotes is part of the string. Pasting a single command does not run it; it goes into the input line.
- Server errors look like `redis-cli`'s: `(error) WRONGTYPE Operation against a key holding the wrong kind of value`.

### Reading responses

Responses are shown with their types visible, like `redis-cli`.

| Response         | Appearance                                                                                               |
| ---------------- | -------------------------------------------------------------------------------------------------------- |
| String           | `"hello"` (`\n`, `\"`, etc. are escaped inside the quotes; non-ASCII text such as Korean is shown as is) |
| Non-UTF-8 string | `"\xff\xfe"`                                                                                             |
| Integer          | `(integer) 3`                                                                                            |
| Nothing          | `(nil)`                                                                                                  |
| Status           | `OK`, `PONG`                                                                                             |
| Array            | `1) "a"`, `2) "b"` (nested arrays are indented under the number)                                         |
| Hash (RESP3 map) | `1# "name" => "Kim"`                                                                                     |
| Set (RESP3)      | `1~ "member"`                                                                                            |
| Error            | `(error) …` (red)                                                                                        |

- This app connects with RESP3, so `HGETALL` appears as `1# "field" => "value"` instead of `1) "field"`, `2) "value"`, and `SMEMBERS` appears with `1~`. Scores from `ZRANGE … WITHSCORES` appear as `(double) 1.5`.
- If the command actually sent to the server differs from what you typed, it appears in small gray text below the command line, like `→ HSCAN user:1 0 COUNT 100`.
- **Double-clicking** a string inside a response opens the key of that name in the preview tab (in this tab's DB). If it is not a key, you only get the notice `"…" is not a key in db0`.
- With more than 100 items, only the first 100 are shown, with `… 150 more items` and **Show all**. **Show as table** turns the same response into a result table ([Viewing results](04-results.md)) (hashes get `key`/`value` columns). **Show as text** goes back.
- For a response where the server returns more than 1000 items at once, only the first 1000 are shown and you are told `Only the first 1000 items were fetched`. If a single string exceeds 1 MiB, only the beginning is shown with `… [N bytes]` appended.

### Fetching large collections in pages

So that reading even a very large key does not freeze the server or the screen, commands that read a whole collection are turned into equivalent paged commands and fetched one page (about 100 items) at a time. Clicking **Load more** below the response appends the next page.

| You type                                              | What is actually sent                                                                                                                                                |
| ----------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `HGETALL key`                                         | Starting with `HSCAN key 0 COUNT 100` (100 fields/values at a time)                                                                                                  |
| `SMEMBERS key`                                        | Starting with `SSCAN key 0 COUNT 100`                                                                                                                                |
| `LRANGE key 0 -1` (a range that may exceed 100 items) | `LRANGE key 0 99`, `100 199`… in windows of 100                                                                                                                      |
| `ZRANGE key 0 -1 [WITHSCORES]` (`REV` works too)      | `ZRANGE key 0 99 …` in windows of 100. Commands with `BYSCORE`/`BYLEX`, and `ZRANGEBYSCORE`/`ZRANGEBYLEX`, run with `LIMIT 0 1001` added (a smaller `LIMIT` is kept) |
| `KEYS pattern`                                        | `SCAN 0 MATCH pattern COUNT 1000` until 100 have been collected (up to 2 seconds). `KEYS` is never sent to the server                                                |
| `SCAN 0 …`, `HSCAN`, `SSCAN`, `ZSCAN`                 | Run as written, and the server response (including the cursor) is shown as is. **Load more** continues with the new cursor                                           |

- Ranges of 100 items or fewer (`LRANGE key 0 49`) and commands like `MGET` run as written. `XRANGE`/`XREVRANGE` get `COUNT 1001` added.
- Other reads that have no pages are changed so the reply stays within 1000 items (the line that was sent is shown above the reply). `XREAD`/`XREADGROUP` get `COUNT 1001` before `STREAMS` (when `COUNT` is missing, 0, or above 1000), `SORT` gets `LIMIT 0 1001` (unless it has `STORE`), and `GEOSEARCH`/`GEORADIUS` get `COUNT 1001` (unless they store the result). The count of `SRANDMEMBER`/`ZRANDMEMBER`/`HRANDFIELD` is cut to ±1001, and the `COUNT` of `SCAN`/`HSCAN`/`SSCAN`/`ZSCAN` to 100,000. Nested replies (such as the entries `XREAD` returns) are also cut at 1000 items on every level.
- `HKEYS`, `HVALS`, `SUNION`, `SINTER`, `SDIFF`, `ZUNION`, `ZINTER`, and `ZDIFF` first check the key size (`HLEN`/`SCARD`/`ZCARD`); if the result could exceed 100,000 items they are refused with a pointer to `HSCAN`/`SSCAN`.
- `SCAN`-family commands can return the same element twice, so elements already present are dropped when appending.
- If the collection changes between pages, the `LRANGE`/`ZRANGE` windows can shift.

### History and completion

- History keeps the last **500** commands per connection on this computer (the app's localStorage). Running the same command repeatedly keeps it only once. **Values inside commands (passwords, tokens, etc.) are stored exactly as typed.** If you do not want that, clear it with **Clear history** in the tool row (a confirmation appears). The screen (response log) is not saved and disappears when you close the tab; only the text in the input line comes back when tabs are restored.
- `Tab` on the first word completes the **command name**. If you type in lowercase, it completes in lowercase. With a single candidate it completes it; with several it fills in the common part and lists the candidates above the input line. Pressing `Tab` more cycles through the candidates one by one. The command list is the core set built into the app, so commands of newer servers or modules may be missing (you can still type them).
- Pressing `Tab` on the **first argument** of a command that takes a key (`GET`, `HGETALL`, `DEL`, etc.) completes the **key name**. It sends `SCAN MATCH prefix*` with the prefix you typed and uses the first 20 names in order as candidates. Keys containing spaces and the like are inserted wrapped in quotes.

### Commands that cannot be used, and safeguards

- `MONITOR`, `SUBSCRIBE`, and `PSUBSCRIBE` stream endlessly, so they do not run in the CLI. Use the **Monitor** and **Pub/Sub** panels from the connection menu ([Redis tools](08-redis-tools.md)).
- Commands that would block or change the state of the connection shared by all tabs are also refused: `MULTI`/`EXEC`/`WATCH`, `HELLO`, `RESET`, `QUIT`, blocking commands such as `BLPOP`, `XREAD … BLOCK`, and `CLIENT REPLY`.
- On a **Production** connection, if any command writes, you are asked once before running (only the writing lines are shown; lines that only read are not questioned). If you cancel, the input stays as it was. **Read-only** connections refuse writes before sending them to the server.
- A command inserted from elsewhere (the AI panel's **Insert**) only goes into the input line, and you must press `Enter` to run it.

For viewing and editing a single key, a [key tab](05-redis.md) is more convenient than a query tab. The **Show command** button of a key tab copies the command that reads that key to the clipboard. Paste it into the CLI and run it.

## Autocomplete

The editor suggests names from the schema. A list appears as you type, and what is suggested depends on the position. You can also invoke it manually with `Ctrl+Space`. Suggestions use names only; data values are neither read nor sent. The small text next to a suggestion is the column type, field type, or kind such as table/view.

### MySQL

| Position                                                          | Suggestions                                                                                                                              |
| ----------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------- |
| After `FROM`, `JOIN`, `UPDATE`, `INTO`, `TABLE`; after `FROM a, ` | Tables and views of the current DB, and database names. The list appears as soon as you type a space                                     |
| After `db.`                                                       | That database's tables                                                                                                                   |
| After `USE`                                                       | Database names                                                                                                                           |
| After `table.` or `alias.`                                        | That table's columns. Aliases are read from the same statement's `FROM`/`JOIN`/`UPDATE` (`users u`, `users AS u`, `shop.users u`)        |
| Inside `INSERT INTO t (`                                          | `t`'s columns                                                                                                                            |
| `SELECT`, `WHERE`, `ON`, `ORDER BY`, `GROUP BY`, `HAVING`, `SET`  | Columns of the tables in that statement's `FROM` clause, keywords, and functions (inserted in lowercase if you are writing in lowercase) |

- The current DB is the database shown in the database chip. To pick tables from another DB, write `db.` in front.
- Names with spaces or special characters, or reserved words, are inserted wrapped in backticks (`` ` ``).
- No suggestions appear inside strings (`'…'`) or comments.

### MongoDB

| Position                                                                                              | Suggestions                                                                               |
| ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| After `db.`                                                                                           | Collection names of the current DB and `db` methods (`getCollection`, `runCommand`, etc.) |
| After `db.collection.`, or after a cursor such as `find(…).`                                          | Collection methods (`find`, `aggregate`, etc.) and cursor methods (`sort`, `limit`, etc.) |
| Inside `getCollection("`, inside a JSON command's `"find": "`                                         | Collection names                                                                          |
| Inside the braces of `find`'s filter/projection/sort, a JSON command's `filter`, `projection`, `sort` | That collection's field paths (`address.city`) and query operators such as `$and`, `$or`  |
| `{ }` after a field name                                                                              | Comparison operators such as `$gt`, `$in`, `$exists`                                      |
| Inside `aggregate`'s `[{`, inside a JSON command's `"pipeline": [{`                                   | Stage names (`$match`, `$group` …). Inside `$match`: fields and query operators           |
| `updateOne`'s second argument, `"u": {`                                                               | Update operators such as `$set`, `$inc`, and fields inside them                           |
| A `"$` string inside an aggregation                                                                   | Field paths (`"$price"`)                                                                  |

- The field list is built by picking 100 documents at random from the collection and collecting only paths and types (values are discarded). It is fetched once per collection, the first time it is needed.
- In JSON command documents, keys are inserted wrapped in quotes; in shell form, names that can be identifiers are inserted as they are.

### When are the name lists fetched again?

Names are fetched once per connection and database and remembered. In the following cases they are cleared and fetched again at the next suggestion.

- When you refresh the sidebar (**Refresh** on a connection or database, or the refresh button at the top)
- After running `CREATE`, `ALTER`, `DROP`, `RENAME`, or `TRUNCATE` (for MongoDB, `create`, `drop`, etc.)
- When 2 minutes have passed since the last fetch (to keep up with schemas changed in other tools)

For MySQL, at most 2000 tables and 50,000 columns per database are fetched. Beyond that, only the first ones are suggested.

## Query history

Statements run in query tabs are recorded per connection. Open and close the history panel to the right of the editor with the **History** icon in the editor card header or `Ctrl+H` (it also works inside the editor). Drag the border to adjust its width.

![Query history panel: a list by date and a preview of the chosen statement](../images/query-history.png)

- **What is recorded**: one entry per statement run (with Run all, each statement separately): the database it ran in, the start time, the elapsed time, success or not (for an error, the first line of the message), and the number of rows returned or affected. MySQL statements, MongoDB commands, and Redis commands are all recorded. Skipped statements, paging through results, **Count**, applying result edits, and the AI's Run card are not recorded.
- **List**: grouped by today, yesterday, and earlier dates, most recent on top. Each row shows a success/failure mark, the time, the database, the elapsed time, and the statement shortened to one line. The search box at the top looks for text inside statements (case-insensitive), and the dropdown next to it narrows by database.
- **A single click** shows the full statement and its result (row count, error message) at the bottom of the panel. **Copy** copies the statement to the clipboard.
- **A double-click** (or the **Insert** button) **inserts the statement at the cursor position** in the editor, replacing the selected text if there is a selection. **It does not run it.** Check it and run with `Ctrl+Enter`. You can undo the insertion with `Ctrl+Z`.
- **Clear history** deletes all of that connection's records after confirmation.

Records are kept in the app's settings folder on this computer (`history/<connection id>.jsonl`), only the last 1000 per connection, and a single statement is stored up to 20000 bytes. Deleting a connection deletes its history too. The connection's password does not go into the history, and statements that set or send a password (`CREATE USER … IDENTIFIED BY`, MongoDB `createUser`, Redis `AUTH`, etc.) are not recorded. Other values written in statements (such as `WHERE email = '…'`) are stored as they are.

**Production** connections are never recorded, because production queries contain real data and the history is a plain-text file. For them, **Record query history** in the connection settings ([Getting started](01-start.md)) is off and locked. Saving a connection as Production also deletes what was recorded for it so far; when there is any, the settings dialog says how many statements will be deleted before you save. Other connections record by default, and you can turn it off in the same place. When it is off, the records already kept stay (clear them with **Clear history**), and only new statements are not recorded. The panel of a connection that does not record says so.
