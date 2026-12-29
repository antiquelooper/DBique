# Running queries

## How to run

Shortcuts are defaults and can be changed in **Settings → Keyboard** ([Settings](10-settings.md)).

| Action                     | How                                                          |
| -------------------------- | ------------------------------------------------------------ |
| Run                        | `Ctrl+Enter` or the **Run** button                           |
| Run only the selected part | Select it in the editor, then run                            |
| Run all statements         | `Ctrl+Shift+Enter` or the **Run all** icon                   |
| Show the execution plan    | `Ctrl+Shift+E` or the **Explain** icon                       |
| Keep going after errors    | The **Continue on errors** icon. The setting is remembered   |
| Stop a running query       | The red **■ Stop** button shown while running, or `Ctrl+.`   |
| Format the query           | `Alt+Shift+F` or **Format query** in the right-click menu    |
| Open/close history         | The **History** icon or `Ctrl+H` (see "Query history" below) |

- **MySQL** runs statements split on `;`. A `;` inside strings, backticks, and comments does not split, and a `DELIMITER $$` line changes the delimiter, so procedures can be pasted as they are.
  - `Ctrl+Enter` runs **only the statement under the cursor** (it is lightly highlighted). On a blank line or comment between statements it is the statement just above; before the first statement, the first one.
  - With a selection, only the statements inside it run, in order (**Run all** too). A `DELIMITER` line above the selection still applies.
  - **Run all** runs top to bottom on the same connection, so after `SET @x = 1;` you can use `@x` on the next line. Results appear in **Result 1, 2…** tabs, one per statement, and the record in the **Log** tab ([Viewing results](04-results.md)). By default it stops at the first error and the rest are marked `Skipped`.
  - **Explain current** runs the statement with `EXPLAIN` in front (not `EXPLAIN ANALYZE`, which actually executes it). A statement already starting with `EXPLAIN` or `DESCRIBE` runs as is.
  - MariaDB also has an **Analyze current** icon. It **runs the query** and shows the plan with the rows it really read. Only queries that read are allowed.
  - **Stop** aborts the query on the server (`KILL QUERY`). The aborted statement is recorded as `Cancelled` in the Log and later statements do not run. The connection stays usable.
  - **Format query** formats the selection, or everything when nothing is selected (upper-case keywords, 2-space indents, one blank line between statements). Strings, comments, backtick names, and `?` placeholders stay as they are. One `Ctrl+Z` undoes it. Text it cannot parse and text with `DELIMITER` lines are left unchanged, with a notice. You can still select the statements between `DELIMITER` lines and format those.
- **MongoDB** also runs statement by statement. Statements are separated by `;` or a **blank line** (not inside brackets, strings, or comments). The actions above work as in MySQL. **Format query** expands objects and arrays one key per line; blank lines between statements are kept (several fold into one) and none are added. Strings and shell commands such as `use` and `show` stay as they are. Details are in [MongoDB](#mongodb).
- **SQLite** runs like MySQL, with SQLite's own splitting rules (no `#` comments, no `DELIMITER`; a `CREATE TRIGGER … BEGIN … END;` is one statement). **Explain current** shows `EXPLAIN QUERY PLAN`. See [SQLite](12-sqlite.md) for what carries over between runs.
- **PostgreSQL** is the same, with PostgreSQL's rules (a `;` inside a dollar quote such as `$$…$$` does not split). See [PostgreSQL](13-postgres.md) for what carries over between runs.
- **Redis** has no editor or Run button; the query tab is a command line (CLI). See "Redis" below.
- Queries run in the current DB, shown in the database chip of the editor header. It changes when you click a database in the sidebar or pick one from the chip's list (`⌄`); the chip is disabled while a query runs. A tab opened from a table or collection is tied to its database: a sidebar click does not move it, only the chip, MySQL `USE`, or MongoDB `use` does. A tab moved that way is no longer that table's tab: the sidebar highlight moves to the new database, and opening the table again opens a new tab. If nothing has been chosen, the connection's default Database is used.
- MySQL and MongoDB (`find`, `aggregate`) fetch one page at a time (100 by default) ([Viewing results](04-results.md)). Statements that cannot be paged (MySQL `SHOW`, `EXPLAIN`, `CALL`, etc.; other MongoDB commands such as `count`) and Redis fetch at most 1000 rows (1000 documents for MongoDB); beyond that, `Truncated: only the first N rows are shown` appears. Use `LIMIT` or conditions.

## Double-clicking tables and collections

Double-clicking a table (MySQL, PostgreSQL, SQLite) or collection (MongoDB) in the sidebar opens a query tab with that name and runs a read-only default query right away. If a tab with that name exists, you are taken to it. If its editor is empty or still holds the default query, it runs again; if you wrote your own query, the query and results are left as they are.

| Engine     | Default query                               |
| ---------- | ------------------------------------------- |
| MySQL      | ``SELECT * FROM `db`.`table` LIMIT 100;``   |
| PostgreSQL | `SELECT * FROM "schema"."table" LIMIT 100;` |
| SQLite     | `SELECT * FROM "table" LIMIT 100;`          |
| MongoDB    | `db.collection.find({}).limit(100)`         |

Double-clicking a Redis key opens a key tab ([Redis key browser](05-redis.md)).

## MySQL

```sql
SELECT id, name, email
FROM shop.users
WHERE created_at >= '2024-01-01'
ORDER BY id DESC
LIMIT 50;
```

- **`USE <db>` changes this tab's database.** The chip's name changes, and later statements and runs use that database. The name may be in backticks (`` `my db` ``). A result remembers the database it ran in, so paging and Count use it even if a `USE` came later.
- Statements without a result table (`INSERT`, `UPDATE`, `DELETE`, etc.) show `Statement executed, N rows affected.`
- Statements that change data run immediately without confirmation. Check the `WHERE` first.
- When a run ends, its connection is reset. `SET`, `@variables`, temporary tables, and prepared statements do not carry over, and a transaction still open is **rolled back**. Turn on [Keep session](#keep-session) to keep them.

### Keep session

Turning on **Keep session** in the card header gives the tab a connection of its own. A transaction, `SET`, `@variables`, temporary tables, and prepared statements carry over between runs. The connection opens on the first run, and the toggle is restored with the tab. MariaDB works the same.

- While a transaction is open, the header shows `Transaction open` with **Commit** and **Rollback**. It is the state the server reports: DDL such as `CREATE TABLE` commits the transaction, so the indicator goes away, and with `SET autocommit = 0` even reading a table opens one. When the server rolls back after a deadlock, `Transaction rolled back` appears.
- Paging, **Count**, and result **Export** run on that connection too, so they see its temporary tables and uncommitted rows. Once the connection has ended, these and editing are off for the results it made: run again.
- While a transaction is open, result editing is off (it would run on another connection). Results of a temporary table can never be edited.
- An open transaction holds the locks on the rows it changed. Other tabs and programs that change the same rows wait until it ends.
- **Stop** ends only the running statement. The connection and an open transaction stay.
- Moving to another database with the database chip or `USE` keeps the connection.
- Turning it off, closing the tab, disconnecting, saving the connection, quitting, or restarting for an update closes the connection and rolls back. With a transaction open, DBique asks first.
- If the server dropped the connection (`wait_timeout`, `KILL`), the next run opens a new one and shows `Session lost`. The open transaction was rolled back, so the statements that follow run outside it.
- Production confirmations and Read-only refusals work as before.

## MongoDB

Same syntax as the mongo shell (mongosh).

```js
db.users
  .find({ age: { $gt: 30 } })
  .sort({ name: 1 })
  .limit(10);
```

DBique **only reads the text and does not execute it.** Variables (`var x = 1`), functions, loops, and arithmetic (`1 + 2`) cannot be used; they give an error with the position, such as `line 3, column 9: …`. Text starting with `{` is read as a **JSON command document** (`{"find": "users", …}`).

- A database is required. Choose one in the sidebar or set the connection's Database. Without one you get `Select a database to run the MongoDB command on`.
- **Splitting statements**: a `;` or a blank line ends a statement. A chain may span several lines, but statements need a `;` or blank line between them; otherwise you get `separate statements with ; or a blank line`. A `{ … }` command document is one statement up to its closing `}`.
- `//` and `/* */` comments, trailing commas, unquoted keys, and single-quoted strings are accepted.
- Write statements (`insertOne`, `updateMany`, `deleteMany`, etc.) run immediately without confirmation. Production connections ask first and Read-only connections refuse ([Getting started](01-start.md)). With several statements, it asks if any of them writes.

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

After `find` you can chain `.sort()`, `.limit()`, `.skip()`, `.project()`, `.hint()`, `.collation()`, `.maxTimeMS()`, `.batchSize()`, `.min()`, and `.max()` (`.toArray()` and `.pretty()` do nothing).

Use `aggregate` for aggregation (`.hint()`, `.collation()`, `.maxTimeMS()`, `.batchSize()`, and `.allowDiskUse()` can be chained).

```js
db.orders.aggregate([
  { $match: { status: "paid" } },
  { $group: { _id: "$customer", total: { $sum: "$amount" } } },
  { $sort: { total: -1 } },
]);
```

If a collection name is not a valid identifier, write `db.getCollection("my-orders")` or `db["my-orders"]`. `db.system.users` is the collection `system.users`.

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

The second argument of `updateOne`/`updateMany` must contain an operator such as `$set` (or be an aggregation pipeline array). Without one it would replace the whole document, so you get an error telling you to use `replaceOne`. Conversely, the new document of `replaceOne` must not contain operators. `deleteOne`/`deleteMany` require a filter (`{}` counts).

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

- Without a name, `createIndex` names the index like the shell does: `email_1`, `a_1_b_-1`.
- `db.runCommand({ … })` sends any other server command (`db.runCommand("ping")` works too).
- **`use <db>` changes this tab's database.** The chip's name changes and later statements run in that database. A result remembers the database it ran in, so paging fetches from it even if another `use` came later.
- `show dbs` lists databases, and `show collections` the collections of the current database.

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

- Dates without a time zone are UTC.
- A whole number is **Int32** within `±2147483647`, **Int64** if larger, and **double** if larger still or if it has a decimal point or exponent. `1.0` is a double.
- Extended JSON such as `{"$oid": "…"}` and `{"$numberLong": "…"}` is read as is.

### JSON command documents

**The first key is the command name** and its value is the collection name.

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

`insert`, `update`, and `delete` show the affected count at the right end of the result toolbar. Other commands such as `{ "create": "equipment" }` can be sent too, and a response that is not a document (such as `{"ok": 1}`) is shown as a single document.

### Paging and the total document count

`find` and `aggregate` results are fetched **one page** at a time (50/100/200 documents, 100 by default). Choose the page size in the bar above the results and move with previous/next; changing the size fetches again from the first page.

- To keep pages from overlapping or skipping, documents come in **`_id` order**. With `sort`, its order is used (sorting on a field with many equal values can make pages overlap at their edges). Aggregation gets an `_id` sort appended, except when there is a stage where order matters (`$sort`, `$sortByCount`, `$setWindowFields`, `$fill`, `$densify`, `$geoNear`, `$search`, `$sample`, etc.) or a stage that reshapes documents (`$project`, `$unwind`, `$addFields`/`$set`, `$unset`, `$replaceRoot`/`$replaceWith`, `$unionWith`), because a sort after those would rerun the whole pipeline for every page. If order matters there, add a `$sort` yourself.
- **Views** and **time-series collections** have no `_id` index, so no `_id` sort is appended and documents come in the server's order (a view's own pipeline order).
- If `find` uses `.limit(250)` or `.skip(10)`, paging happens within that range.
- The total appears like `1 – 100 of ~1,234`. With no filter it is an estimate from collection metadata, marked with **`~`**; with a filter it is counted and exact. If counting takes more than 5 seconds it is shown as **`1,234+`** (at least the number found so far). Views and time-series collections are counted by reading documents even without a filter, so the 5-second limit applies. Reaching the last page gives the exact value. `aggregate` does not count the total, and tells you when you reach the last page.
- Paging with unapplied changes first asks whether to discard them, like editing in [Viewing results](04-results.md).

### Execution plans and stopping

- **Explain current** appends `.explain("executionStats")` to the statement at the cursor and runs it (JSON commands are wrapped as `{"explain": …}`). Only `find`, `aggregate`, `countDocuments`, and `distinct` can be explained, and it does not change data.
- **Stop** aborts the running statement on the server (`killOp`). The aborted statement is recorded as `Cancelled` in the Log and later statements do not run. A write statement may already have been processed when it was sent. It also stops an `EXPLAIN` and the total count. If you wrote a `comment` yourself, it is sent wrapped as a `{dbique: …, comment: …}` document, so search the server log or profiler for that shape. MongoDB 4.4 or later is required.

## Redis

A Redis query tab is a **CLI**. The `db0>` before the input line is this tab's DB. Commands use the `redis-cli` format.

```
GET session:xyz
HGETALL user:1
SCAN 0 MATCH user:* COUNT 100
SET greeting "hello world"
```

| Action                       | How                                                                                                                                                       |
| ---------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Run                          | `Enter` (an `Enter` that only confirms an IME character, e.g. Korean, does not run)                                                                       |
| New line                     | `Shift+Enter`                                                                                                                                             |
| Previous/next command        | `↑` / `↓` (on the first/last line of the input). Going all the way down returns to what you were typing                                                   |
| Search history               | `Ctrl+R` → type a search term (case-insensitive). `Ctrl+R` again for older commands, `Enter` to bring it to the input line (does not run), `Esc` to close |
| Complete commands and keys   | `Tab`. The candidates shown as you type can also be clicked; `Esc` closes them                                                                            |
| Clear the screen             | `Ctrl+L`, type `clear`, or the **Clear** icon in the card header (does not go to the server)                                                              |
| Clear history                | **Clear history** in the tool row                                                                                                                         |
| Run several commands at once | Paste several lines, or write several with `Shift+Enter`, then press `Enter`                                                                              |

### Input rules

- Arguments are separated by whitespace. Quote values that contain spaces.
- Inside double quotes the escapes `\n`, `\r`, `\t`, `\\`, `\"`, and `\xHH` (one hex byte) work. Inside single quotes only `\'` is an escape. A backslash outside quotes is passed through (`user\*`).
- An unclosed quote gives `(error) Unterminated double quote` or `Unterminated single quote`.
- Commands run in this tab's DB (`db0`, `db1`…). `SELECT 3` changes the prompt and DB chip to `db3`; you can also pick the DB from the chip. It moves independently of the sidebar's DB, and a new query tab opens with the sidebar's DB ([Redis key browser](05-redis.md)).
- Pasting several lines runs each in order and shows each response. It **stops at the first error** and tells you how many lines did not run. A line break inside quotes is part of the string. Pasting a single command does not run it; it goes into the input line.

### Reading responses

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
| Error            | `(error) WRONGTYPE …` (red)                                                                              |

- The app connects with RESP3, so `HGETALL` appears as `1# "field" => "value"` and `SMEMBERS` with `1~`. Scores from `ZRANGE … WITHSCORES` appear as `(double) 1.5`.
- If the command actually sent differs from what you typed, it appears below the command line, like `→ HSCAN user:1 0 COUNT 100`.
- **Double-clicking** a string in a response opens the key of that name in the preview tab (in this tab's DB). If it is not a key, you only get the notice `"…" is not a key in db0`.
- With more than 100 items, only the first 100 are shown, with `… 150 more items` and **Show all**. **Show as table** turns the response into a result table ([Viewing results](04-results.md)) (hashes get `key`/`value` columns); **Show as text** goes back.
- If the server returns more than 1000 items, only the first 1000 are shown with `Only the first 1000 items were fetched`. A single string over 1 MiB shows only its beginning with `… [N bytes]` appended.

### Fetching large collections in pages

Commands that read a whole collection are turned into equivalent paged commands and fetched about 100 items at a time. **Load more** below the response appends the next page.

| You type                                              | What is actually sent                                                                                                                                           |
| ----------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `HGETALL key`                                         | Starting with `HSCAN key 0 COUNT 100` (100 fields/values at a time)                                                                                             |
| `SMEMBERS key`                                        | Starting with `SSCAN key 0 COUNT 100`                                                                                                                           |
| `LRANGE key 0 -1` (a range that may exceed 100 items) | `LRANGE key 0 99`, `100 199`… in windows of 100                                                                                                                 |
| `ZRANGE key 0 -1 [WITHSCORES]` (`REV` works too)      | `ZRANGE key 0 99 …` in windows of 100. Commands with `BYSCORE`/`BYLEX`, and `ZRANGEBYSCORE`/`ZRANGEBYLEX`, get `LIMIT 0 1001` added (a smaller `LIMIT` is kept) |
| `KEYS pattern`                                        | `SCAN 0 MATCH pattern COUNT 1000` until 100 are collected (up to 2 seconds). `KEYS` is never sent to the server                                                 |
| `SCAN 0 …`, `HSCAN`, `SSCAN`, `ZSCAN`                 | Run as written, and the response (including the cursor) is shown as is. **Load more** continues with the new cursor                                             |

- Ranges of 100 items or fewer (`LRANGE key 0 49`) and commands like `MGET` run as written. `XRANGE`/`XREVRANGE` get `COUNT 1001`.
- Other reads are changed so the reply stays within 1000 items (the line sent is shown above the reply). `XREAD`/`XREADGROUP`/`GEOSEARCH`/`GEORADIUS` get `COUNT 1001` (when `COUNT` is missing, 0, or above 1000; `GEO*` only without `STORE`), `SORT` gets `LIMIT 0 1001` (without `STORE`), the count of `SRANDMEMBER`/`ZRANDMEMBER`/`HRANDFIELD` is cut to ±1001, and the `COUNT` of `SCAN`-family commands to 100,000. Nested replies are also cut at 1000 items on every level.
- `HKEYS`, `HVALS`, `SUNION`, `SINTER`, `SDIFF`, `ZUNION`, `ZINTER`, and `ZDIFF` are refused, with a pointer to `HSCAN`/`SSCAN`, if the key size (`HLEN`/`SCARD`/`ZCARD`) could exceed 100,000 items.
- Duplicates returned by `SCAN`-family commands are dropped when appending. If the collection changes between pages, the `LRANGE`/`ZRANGE` windows can shift.

### History and completion

- History keeps the last **500** commands per connection on this computer (the app's localStorage); repeating a command keeps it once. **Values inside commands (passwords, tokens, etc.) are stored exactly as typed.** Clear them with **Clear history** (a confirmation appears). The screen (response log) disappears when you close the tab; only the input line's text comes back when tabs are restored.
- Candidates appear above the input line as you type (20 at most): **commands** for the first word, **subcommands** for the second word of a command like `CONFIG`, and after that the **options** (`NX`, `EX`, etc.) that start with what you typed. `Esc` closes them until you change the text. While they are shown, `Enter` still **runs what you typed** and `↑`/`↓` are still the history.
- `Tab` completes the word. With several candidates it fills in the common part, and more `Tab`s cycle through them.
- `Tab` on the **first argument** of a command that takes a key (`GET`, `HGETALL`, `OBJECT ENCODING`, etc.) completes the **key name** (the first 20 names of `SCAN MATCH prefix*`, in order). Keys containing spaces are quoted. Key names are looked up only when you press `Tab`.
- The commands are read from the server (`COMMAND DOCS`), so those of modules are included. On servers before Redis 7.0, or for a user who may not run it, only core commands and key names are completed.

### Commands that cannot be used, and safeguards

- `MONITOR`, `SUBSCRIBE`, and `PSUBSCRIBE` stream endlessly, so they do not run in the CLI. Use the **Monitor** and **Pub/Sub** panels from the connection menu ([Redis tools](08-redis-tools.md)).
- Commands that would block or change the state of the connection shared by all tabs are refused: `MULTI`/`EXEC`/`WATCH`, `HELLO`, `RESET`, `QUIT`, blocking commands such as `BLPOP`, `XREAD … BLOCK`, and `CLIENT REPLY`.
- On a **Production** connection, if any command writes, you are asked once before running (only the writing lines are shown). If you cancel, the input stays as it was. **Read-only** connections refuse writes before sending them to the server.
- A command inserted from the AI panel's **Insert** only goes into the input line; press `Enter` to run it.

For viewing and editing a single key, a [key tab](05-redis.md) is more convenient. Its **Show command** button copies the command that reads that key to the clipboard.

## Autocomplete

The editor suggests names from the schema. `Ctrl+Space` invokes it manually. Only names are used; data values are neither read nor sent.

### MySQL

| Position                                                          | Suggestions                                                                                                                              |
| ----------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------- |
| After `FROM`, `JOIN`, `UPDATE`, `INTO`, `TABLE`; after `FROM a, ` | Tables and views of the current DB, and database names. The list appears as soon as you type a space                                     |
| After `db.`                                                       | That database's tables                                                                                                                   |
| After `USE`                                                       | Database names                                                                                                                           |
| After `table.` or `alias.`                                        | That table's columns. Aliases are read from the same statement's `FROM`/`JOIN`/`UPDATE` (`users u`, `users AS u`, `shop.users u`)        |
| Inside `INSERT INTO t (`                                          | `t`'s columns                                                                                                                            |
| `SELECT`, `WHERE`, `ON`, `ORDER BY`, `GROUP BY`, `HAVING`, `SET`  | Columns of the tables in that statement's `FROM` clause, keywords, and functions (inserted in lowercase if you are writing in lowercase) |

- To pick tables from another DB, write `db.` in front. Names with spaces, special characters, or reserved words are inserted in backticks.
- No suggestions appear inside strings (`'…'`) or comments.
- A MariaDB connection also suggests sequence names and MariaDB's own keywords and functions (`RETURNING`, `NEXTVAL`, `FOR SYSTEM_TIME`, …).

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

- The field list is built from 100 random documents of the collection, keeping only paths and types (values are discarded).
- In JSON command documents, keys are inserted in quotes.

### When are the name lists fetched again?

Names are fetched once per connection and database and remembered. They are cleared and fetched again at the next suggestion:

- When you refresh the sidebar (**Refresh**)
- After running `CREATE`, `ALTER`, `DROP`, `RENAME`, or `TRUNCATE` (for MongoDB, `create`, `drop`, etc.)
- When 2 minutes have passed since the last fetch

For MySQL, at most 2000 tables and 50,000 columns per database are fetched; beyond that, only the first ones are suggested.

## Query history

Executed statements are recorded per connection. Open and close the history panel to the right of the editor with the **History** icon or `Ctrl+H`.

![Query history panel: a list by date and a preview of the chosen statement](../images/query-history.png)

- **What is recorded**: one entry per statement run (with Run all, each statement separately): the database, start time, elapsed time, success or not (for an error, the first line of the message), and the number of rows returned or affected. MySQL statements, MongoDB commands, and Redis commands are all recorded. Skipped statements, paging through results, **Count**, applying result edits, and the AI's Run card are not.
- **List**: grouped by date, most recent on top. The search box looks for text inside statements (case-insensitive), and the dropdown filters by database.
- **A single click** shows the full statement and its result (row count, error message) below. **Copy** copies the statement to the clipboard.
- **A double-click** (or **Insert**) **inserts the statement at the cursor** (replacing any selection) and **does not run it.** Check it and run with `Ctrl+Enter`. `Ctrl+Z` undoes the insertion.
- **Clear history** deletes all of that connection's records after confirmation.

Records are kept in the app's settings folder (`history/<connection id>.jsonl`), the last 1000 per connection, with each statement stored up to 20000 bytes. Deleting a connection deletes its history. The connection's password and statements that set or send a password (`CREATE USER … IDENTIFIED BY`, MongoDB `createUser` and `db.auth(…)`, Redis `AUTH`, a connection URL such as `mongodb://user:password@…`, etc.) are not recorded. Other values written in statements (such as `WHERE email = '…'`) are stored as they are.

**Production** connections are never recorded, because production queries contain real data and the history is a plain-text file. **Record query history** in the connection settings ([Getting started](01-start.md)) is off and locked for them. Saving a connection as Production also deletes what was recorded so far; when there is any, the settings dialog says how many statements will be deleted before you save. Other connections record by default and you can turn it off in the same place. When it is off, existing records stay (clear them with **Clear history**) and only new statements are not recorded.
