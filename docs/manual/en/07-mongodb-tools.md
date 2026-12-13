# MongoDB tools

Right-click tools that appear only on MongoDB connections.

> **Note**: MongoDB queries use **mongo shell syntax** (`db.users.find({…})`). Queries these tools generate use it too, with values written as constructors such as `ObjectId("…")` and `ISODate("…")`. JSON command documents (`{"find": "users", ...}`) also run. See [Running queries](03-query.md).

> **Safety note**: Generate only **copies to the clipboard** and runs nothing. Read the query and run it yourself with `Ctrl+Enter`.

## Menus at a glance

Right-click in the sidebar. `›` marks a submenu. Open it with `Enter` or `→`, go back with `←`.

| Target     | Menu items                                                                                                                                                                |
| ---------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Connection | **New query tab**, **Server status**, **Current operations**, **Users and roles**, **Create database…**, **Edit**, **Delete**, **Refresh**                                |
| Database   | **New query tab**, **Create collection…**, **Database stats**, **Export database…**, **Import JSON…**, **Drop database…**, **Refresh**                                    |
| Collection | **Open in tab**, **Copy name**, **Collection info**, **Generate** ›, **Export** ›, **Import** ›, **Rename…**, **Duplicate…**, **Empty collection…**, **Drop collection…** |

## Server panels

Right-click a connection to open three panels as tabs. A panel that is already open is brought to the front.

**Auto refresh** exists only on **Server status** (default 10 s) and **Current operations** (default off); choose **10 s, 30 s, or 1 min**. It pauses while you look at another tab. Other panels refresh only with **Refresh**.

### Server status

The cards show **per-second rates and average latency**, not totals.

| Card          | Contents                                                                                                                    |
| ------------- | --------------------------------------------------------------------------------------------------------------------------- |
| Operations /s | Per-second insert, query, update, delete, command, and getMore counts. The small line is the trend over the last 6 samples. |
| Latency (avg) | Average latency (ms) of reads, writes, and commands                                                                         |
| Connections   | Current / maximum connections, active connections                                                                           |
| Cache         | WiredTiger cache used / maximum, dirty amount                                                                               |
| Queues        | Reads/writes waiting for locks, active clients                                                                              |
| Network /s    | Bytes received/sent per second                                                                                              |
| Memory        | Resident memory                                                                                                             |
| Replica set   | Node state, set name, member count, lag of the slowest secondary. No card if not a replica set.                             |

- Rates come from the difference from the previous sample. On first open you see `(avg since start)`; from the next refresh on it is the rate over the actual interval.
- A card turning **yellow or red** needs attention (hover for the reason): connections over 80%, cache over 95% full or dirty over 20%, operations waiting for locks.
- Host OS, cores, and memory do not appear without permission.

### Current operations

Running operations, longest first.

- Check **Include idle and system operations** to show idle connections and system operations too.
- Each operation has **Copy JSON** (copies its full information) and **Kill** (`killOp`).

> **Caution**: **Kill** asks for confirmation, then aborts the operation; the client that started it receives an error. On a production server, check what the operation is first.

### Users and roles

Shows the users, roles (`role@db`), and mechanisms of the database chosen in the **Database** list at the top. Passwords and hashes are neither requested nor shown.

#### New user

Click **New user…** at the top and fill in the dialog.

| Field                   | Description                                                                                                                                                       |
| ----------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| User                    | The user name                                                                                                                                                     |
| Password, Confirm       | If they differ, the user is not created.                                                                                                                          |
| Authentication database | The database where the user is created (by default the one chosen in the panel). **A client connecting as this user must specify this database as `authSource`.** |
| Roles                   | One role and its database per line. **Add role**, **Remove**                                                                                                      |

- Roles: `read`, `readWrite`, `dbAdmin`, `userAdmin`, `dbOwner`, and **custom roles** of that database. When the line's database is `admin`, `readAnyDatabase`, `readWriteAnyDatabase`, `clusterMonitor`, and `root` are offered too.
- **Read only / Read-write / Owner** replace the roles with a single `read` / `readWrite` / `dbOwner` on the first line's database.
- **Create…** shows the `createUser` command **with the password masked as `***`** in a confirmation dialog. The user is created only after you click **Create user**.
- If the name already exists, you get an error and **nothing changes**.

> **Note**: to connect from DBique as a user created outside `admin`, enter that database in **Auth database** in the connection dialog. If empty, it is `admin`. See [Getting started](01-start.md).

## Creating and dropping databases and collections

### Create database

Right-click the connection, choose **Create database…**, enter **Database** and **First collection**, and click **Create**. MongoDB creates a database only when its first collection exists.

A name containing spaces or `/ \ . " $ * < > : | ?`, or longer than 63 bytes, is refused before it is sent to the server.

### Create collection

Right-click a database and choose **Create collection…**.

| Field            | Description                                                                               |
| ---------------- | ----------------------------------------------------------------------------------------- |
| Name             | Required                                                                                  |
| Capped size (MB) | If filled in, a fixed-size (capped) collection; empty makes an ordinary one               |
| Max documents    | Maximum documents of a capped collection (optional). Giving it without a size is refused. |
| Validator (JSON) | Document validation rules (optional)                                                      |

### Database stats

Shows collection and document counts, sizes, and index count. Numbers for one collection are in **Collection info**.

### Drop database

> **Warning**: the database and **all its collections and documents are deleted permanently.** This cannot be undone.

Choose **Drop database…** and type the database name exactly to enable **Drop database** (the picture is MySQL, but it works the same way). For `admin`, `local`, and `config` the item is disabled.

![A confirmation dialog that turns on only after typing the name](../images/typed-confirm.png)

### Drop collection

> **Warning**: **all documents and indexes of the collection are deleted permanently.** This cannot be undone.

Choose **Drop collection…** and **type the collection name exactly** to enable **Drop collection**.

### Rename

1. Right-click the collection and choose **Rename…**.
2. Enter **New name** and click **Rename…**.
3. Click **Rename** once more in the confirmation dialog.

Queries and applications that used the old name will no longer find the collection. You cannot rename to an existing or invalid name.

### Duplicate

Copies a collection inside the server.

1. Right-click the collection and choose **Duplicate…**.
2. Enter a name in **New collection** (default `original-name_copy`) and click **Duplicate**.

It copies documents and indexes (except the `_id` index), plus the capped size, validation rules, and collation. If the name exists or the source is a view or time-series collection, nothing is copied. If copying fails, or you stop it with **Cancel** in the notice, the half-created target is deleted.

If existing documents break the validation rules, the copy is retried with validation bypassed. That needs the `bypassDocumentValidation` privilege (for example the `dbAdmin` role); without it nothing is copied and the notice says why.

### Empty collection

> **Warning**: **all documents of the collection are deleted permanently.** This cannot be undone.

Choose **Empty collection…** and **type the collection name exactly** to enable **Empty collection**. Only documents are deleted; **the collection, indexes, and validation rules remain.** A notice shows the number of deleted documents.

Collections starting with `system.` cannot be emptied (emptying `admin.system.users` would remove all users).

## Collection info

**Refresh** reloads every section (the schema with a new sample). If one section fails (for example, views have no statistics), only that section shows the error.

### Summary

Documents, sizes, whether it is capped, and index count and size.

### Indexes

**Create index…**

1. Click **Create index…** at the top of the section.
2. Fill in the dialog.

| Field                 | Description                                                                                                                                           |
| --------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| Keys (JSON)           | Required. Examples: `{"email": 1}`, `{"userId": 1, "createdAt": -1}`. Values are `1`, `-1`, or an index type string such as `"text"` or `"2dsphere"`. |
| Name                  | If empty, the name built from the keys (`email_1`)                                                                                                    |
| Unique, Sparse        | Checkboxes                                                                                                                                            |
| TTL (seconds)         | Empty means no expiry. Only for an index on a single date field. Negative values are refused.                                                         |
| Partial filter (JSON) | Optional. Example: `{"active": true}`                                                                                                                 |

3. Click **Create**.

> **Caution**: on a large collection this loads the server and can take a while.

**Drop**

Click **Drop** on a row, then **Drop index** in the confirmation dialog. Queries that used the index may become slower. The `_id_` index cannot be dropped.

### Schema

Samples documents at random and analyzes fields and types. **Only field names and types are read, never values.**

![Schema section](../images/mongo-schema.png)

- Columns: **Field** (nested fields indented), **Types** (ratio per type), **Present in** (share of documents that have the field).
- Set **Sample ... documents** (default 1000, maximum 10000) and click **Analyze** (or press `Enter`) to analyze a new sample. If the collection is smaller than the sample, it reads everything.
- Filter fields with `Filter paths`. At most 2000 distinct field paths are kept; you are told if there are more.

### Validation rules

1. Click **Edit…**.
   - **Validator**: the rule JSON. Empty or `{}` removes the rules.
   - **Level**: `strict` (all inserts and updates) / `moderate` (only documents that already pass the rules) / `off` (no validation)
   - **Action**: `error` (refuse writes that violate the rules) / `warn` (allow and only log)
2. Click **Apply…**, then **Apply** in the confirmation dialog.

> **Caution**: later writes that violate the rules may be refused. Existing documents do not change.

## Generate

Right-click a collection and choose from **Generate** › to **copy a query template** to the clipboard. Nothing is run. Paste it into a query tab (`Ctrl+V`) and adjust it.

| Item                          | Query copied                                 |
| ----------------------------- | -------------------------------------------- |
| **find**                      | `find` (filter, projection, sort, limit 100) |
| **aggregate**                 | `aggregate` (`$match` → `$group` → `$sort`)  |
| **insert (insertOne)**        | An `insertOne` template                      |
| **update ($set, updateMany)** | An `updateMany` template                     |
| **delete (deleteMany)**       | A `deleteMany` template                      |

The conditions of the write templates are examples such as `{"field": "value"}`, so running them unedited changes no document. Adjust them before running, and check the condition of `update` and `delete` in particular.

## Export and import

### Export

Right-click a collection and choose a format in **Export** ›; a dialog asks where to save.

| Item             | File contents                                                                                                                             |
| ---------------- | ----------------------------------------------------------------------------------------------------------------------------------------- |
| **JSON (array)** | A single array of documents (one line each). ObjectIds and dates are stored as `{"$oid": …}`, `{"$date": …}`, so import can restore them. |
| **JSON lines**   | One document per line                                                                                                                     |
| **CSV**          | The union of top-level fields is the header. Nested values (documents, arrays) go in as JSON text.                                        |

- **Cancel** in the notice stops it. The file is written under a temporary name and renamed when finished, so on failure or cancel any existing file stays.
- Small integers (Int64) cannot be distinguished in JSON, so they may be imported as Int32.
- CSV cannot export a collection with more than 5000 top-level fields.

**Export database…** (database menu) writes all collections into **one** JSON file of the form `{"collection-name": [documents…], …}`. Views and `system.*` collections are left out. It is meant for archiving and review; to restore, split it into per-collection arrays and import them.

### Import

Right-click a collection and choose **Import** ›.

| Item                    | Description                                                                                                                                                                          |
| ----------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| **JSON or JSON lines…** | Detects an array or one per line from the first character. Reads Extended JSON such as `$oid`, `$date`, and `$numberLong`.                                                           |
| **CSV…**                | The first line is the field names. Numbers, `true`/`false`, and `{…}`/`[…]` are read as those types; numbers with leading zeros stay text. An empty field means the field is absent. |

1. Click **Choose file…** in the confirmation dialog. Existing documents stay and documents are **only added**; a document whose `_id` already exists is skipped.
2. Choose a file. When finished, a notice shows the number inserted, the number skipped with the first reason, and the time.

- Documents the server rejects (duplicate `_id`, validation failure, etc.) are counted and skipped; the rest are still inserted.
- An item that is not a document is refused with its position.
- If reading the file fails, the number inserted so far is in the error.
- **Cancel** in the notice stops it. Documents already inserted stay.

**Import JSON…** (database menu) asks for a **Collection** name (created if it does not exist) and lets you choose a JSON or JSON lines file with **Choose file…**.

> **Caution**: an import cannot be undone. When importing into an existing collection, check the file contents.

## Right-click menu for documents in results

Right-click documents in the result of a query such as `find` (see [Viewing results](04-results.md)). The target depends on the view mode.

| View      | Right-click target                                                                                       |
| --------- | -------------------------------------------------------------------------------------------------------- |
| **List**  | An empty area of a document card (document menu), the key or value of a field inside a card (field menu) |
| **JSON**  | A document (document menu)                                                                               |
| **Table** | A cell (field menu plus that row's document menu), a column header (copy path and sort only)             |

In Table view, copy applies to all selected rows.

### Document menu

**Copy** ›

| Item                          | What is copied                                                          |
| ----------------------------- | ----------------------------------------------------------------------- |
| **JSON (relaxed)**            | Easy-to-read JSON (same format as Compass)                              |
| **Extended JSON (canonical)** | A format that preserves all types (`{"$oid": …}`, `{"$numberLong": …}`) |
| **_id value**                 | The `_id` value (an ObjectId as a hexadecimal string)                   |

**Generate** › — **copies to the clipboard** a query that points at that document by `_id`. Nothing is run and no tab opens. Edit and delete documents directly in the result ([Viewing results](04-results.md)).

| Item                             | Generated query                               |
| -------------------------------- | --------------------------------------------- |
| **find by _id**                  | A `find` that looks up the document by `_id`  |
| **insertOne (copy without _id)** | An `insert` that inserts a copy without `_id` |

- Available only when the collection can be determined from the query that produced the result: `find`, and `aggregate` with only `$match`/`$sort`/`$limit`/`$skip`/`$sample` stages. Otherwise `Generate (needs a find query)` is disabled.
- If the document has no `_id`, **find by _id** is disabled.
- In a result with a `projection`, **insertOne** is disabled and `(result is projected)` is added to the label.
- If you selected several rows in Table view, the label becomes `Generate (clicked row)` and it is built only for the clicked row.

### Field menu

Right-click a field's key or value.

![The menu from right-clicking a field in the document view](../images/mongo-field-menu.png)

| Item                                             | Action                                                                                                                                                                                                                                |
| ------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Copy path**                                    | The dot-joined path. Arrays use numbers like `tags.0.name`.                                                                                                                                                                           |
| **Copy value**                                   | Copies the value as JSON                                                                                                                                                                                                              |
| **Filter** › **= this value** / **≠ this value** | **Runs right away in a new tab** a `find` by `{path: value}` (`$ne` for ≠)                                                                                                                                                            |
| **Sort ascending** / **Sort descending**         | Sorts by that field and queries again (runs right away). `find` keeps the original condition.                                                                                                                                         |
| **Follow ObjectId…**                             | Only when the value is an ObjectId (not on the document's own `_id`). Choose a collection (the one guessed from the field name is preselected, e.g. `userId` → `users`) to show the document with that `_id` in a new tab right away. |
| **Document** ›                                   | The **Copy** and **Generate** menus above                                                                                                                                                                                             |

- Filters and sorts are read-only, so they run immediately and the result appears in a new query tab (`limit 100`).
- A Table column header has only **Copy path** and sorting; in a cell without a value, items that need a value are left out.

## Operations that need confirmation

| Operation                          | How it is confirmed                                                                                         |
| ---------------------------------- | ----------------------------------------------------------------------------------------------------------- |
| **Drop database…**                 | The button turns on only after you **type** the database name                                               |
| **Drop collection…**               | The button turns on only after you **type** the collection name                                             |
| **Empty collection…**              | The button turns on only after you **type** the collection name                                             |
| **New user…**                      | A confirmation dialog showing the `createUser` command with the password masked                             |
| **Rename…**                        | A confirmation dialog after typing the new name                                                             |
| Validation rules **Edit…**         | A confirmation dialog before applying                                                                       |
| **Import**                         | A confirmation dialog (collection menu) or typing the collection name (database menu), then choosing a file |
| Index **Drop**, operation **Kill** | A confirmation dialog                                                                                       |

See also [MySQL tools](06-mysql-tools.md), [Redis tools](08-redis-tools.md), and [Screen layout](02-layout.md).
