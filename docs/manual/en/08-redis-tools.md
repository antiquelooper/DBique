# Redis tools

Right-click a Redis connection, the DB selector row, a key folder, a key, or a row in a key tab. These tools appear only on Redis connections. For the key browser itself, read [Redis key browser](05-redis.md) first.

> **Safety note**
>
> - **Flush db…** and **Delete by pattern…** enable the confirm button only when you **type `db0` or the pattern (`cache:*`) exactly**.
> - **Delete…** (a single key), **Disconnect**, and **Reset…** go through a confirmation dialog.
> - **Commands that recreate a key**, **read commands**, and **row commands such as HSET/HDEL** are **only copied to the clipboard, never run.** Paste them into a query tab, read them, and run them yourself.
>
> The full list is in "Operations that need confirmation".

## Menus at a glance

`›` marks a submenu. Open it by hovering or with `Enter` or `→`, and go back with `←`.

| Target           | Where to right-click                                        | Menu items                                                                                                                                                                                                               |
| ---------------- | ----------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Connection       | The connection in the sidebar                               | **New query tab**, **Server info**, **Slow log**, **Clients**, **Pub/Sub**, **Monitor**, **Edit**, **Delete**, **Refresh**                                                                                               |
| DB               | The DB selector row above the key list (not the search box) | **Count keys**, **New key…**, **Export keys…**, **Import keys…**, **Flush db…**                                                                                                                                          |
| Folder           | A key folder grouped by `:`                                 | **Count keys**, **Memory usage**, **Set TTL for all…**, **Remove TTL for all…**, **Export keys…**, **Copy pattern**, **Delete by pattern…**                                                                              |
| Key              | A key                                                       | **Open in tab**, **Copy name**, **Reveal in sidebar**, **Rename…**, **Copy to…**, **Move to DB…**, **Duplicate…**, **Set TTL…**, **Remove TTL**, **Copy** ›, **Inspect** ›, **Copy to another connection…**, **Delete…** |
| Row in a key tab | A table row of Hash, List, Set, ZSet, Stream                | **Copy value** etc., **Edit…**, **Delete…**, **Copy command** ›                                                                                                                                                          |

## Server panels

Right-click a connection to open five panels as tabs. If a panel is already open, you go to its tab.

### Server info

![Server info panel](../images/redis-info.png)

Shows server state as cards: **Server**, **Clients**, **Memory**, **Stats**, **Keyspace**, **Replication**.

- `Auto refresh` is off by default. Choose 10 s / 30 s / 1 min. It pauses while you look at another tab.
- The raw `INFO` is folded by section below. Filter it with the `Search the raw INFO (keys and values)` box.

### Slow log

Shows the latest 128 slow commands in a table. Long arguments are truncated.

- **Reset…** clears the server's slow log.

> **Caution**: **Reset…** asks for confirmation. Cleared records cannot be brought back.

### Clients

Shows connected clients (`CLIENT LIST`) in a table, up to 1000. DBique's own connection is marked `(DBique)`. `Auto refresh` is off by default.

- **Kill** on a row shows a confirmation dialog, and the connection is cut only after you click **Disconnect**.

> **Caution**: disconnecting another client cuts off what it was doing. DBique's own connection reconnects automatically.

### Pub/Sub

Browse channels, receive messages in real time, and publish.

- **Active channels** (folded): channels that have subscribers and their subscriber counts, up to 500. Filter with the `Glob filter, e.g. news.*` box. **Use** on a row puts the channel name in the subscribe box.
- Subscribe: write channels separated by commas (`orders, alerts`) and click **Subscribe**. Check **Pattern** to subscribe by pattern (`news.*`, `h?llo`). **Unsubscribe** stops, and **Copy** copies the received messages.
- Publish: fill in `Channel` and `Message` and click **Publish**. It publishes immediately, without confirmation.

Limits:

- **Only the latest 1000 messages are kept**; the oldest are dropped.
- It **stops by itself after 10 minutes**.
- **Looking at another tab or closing the panel stops the subscription.** Click **Subscribe** again when you return.

### Monitor

Shows every command the server runs, in real time (`MONITOR`).

> **Warning**: `MONITOR` **slows the server down.** On a production server, use it only when needed, and briefly. Commands may contain **sensitive values** such as passwords and personal information.

- Choosing **Monitor** shows a confirmation dialog with the warning above; the panel opens only after you click **Open Monitor**.
- On a connection marked **Production** (see "Production protection" in [Getting started](01-start.md)) it does not open. The server also refuses `MONITOR`, so **Start** in an already open panel ends in an error. Use another connection, or turn off Production in the connection settings.
- It runs only after you click **Start**, and **Stop** ends it.
- It stops after **30 seconds** or **5000 lines**, whichever comes first, and also when you look at another tab or close the panel.
- Filter lines with the `Filter lines (substring)` box and copy with **Copy**.

## DB menu

Right-click the DB selector row above the key list (the row with the `db0 (318)` dropdown).

| Item                 | Action                                                                                               |
| -------------------- | ---------------------------------------------------------------------------------------------------- |
| **Count keys**       | Shows the number of keys in that DB as a notice.                                                     |
| **New key…**         | Same dialog as the **New key** button. See "Creating a new key" in [Redis key browser](05-redis.md). |
| **Memory analysis…** | Opens a tab that analyzes which keys and prefixes use a lot of memory.                               |
| **Export keys…**     | Exports all keys of this DB to a file.                                                               |
| **Import keys…**     | Imports an exported file into this DB.                                                               |
| **Flush db…**        | **Deletes all** keys of this DB.                                                                     |

### Flush db

> **Warning**: **all keys of the selected DB (`db0`, etc.) are deleted.** This cannot be undone. Other DBs are not affected.

The **Flush database** button turns on only when you **type the DB name exactly, like `db0`**. Deletion is asynchronous so the server does not stall on very large DBs. The tree refreshes when it is done.

![A confirmation dialog that turns on only after typing the name](../images/typed-confirm.png)

### Memory analysis

Shows which keys, prefixes (the part before `:`, like `user:` or `cache:page:`), and types use the most memory. One tab opens per DB.

1. Choose **Memory analysis…** from the DB menu.
2. In **Keys to sample**, choose how many keys to measure (1,000 / 10,000 / 50,000 / 100,000; default 10,000). If the DB has no more keys than that, everything is scanned.
3. Click **Analyze**. **Stop** shows the result for the keys measured so far. Closing the tab stops it; looking at another tab does not.

The result:

- **Summary**: keys measured, memory used by them, the **estimate for the whole DB** (for a sample, scaled to the total key count), and the server-wide `used_memory` (all DBs).
- **Biggest keys**: name, type, size, element count, and remaining TTL of the 50 largest keys. **Double-click** a row to open the key in the preview tab.
- **Prefixes**: key count, size, and share per prefix. **Depth 1/2/3** switches between `a:`, `a:b:`, and `a:b:c:`. Keys without `:` are grouped as `(no prefix)`. Above 500 prefixes, only the big ones are shown.
- **Types**: key count and size per type.

**Copy as CSV** on each table copies it as CSV with a header line. Sizes are in bytes.

> **Caution**: analysis loads the server. It asks `MEMORY USAGE` for each key, so a bigger sample and a busier server mean more impact. On a **connection marked as production**, a confirmation dialog appears first. It does not read values and uses only `SCAN` (never `KEYS`).

Limits:

- The sample is the keys `SCAN` returns first. A small sample may miss a rare, very large key; increase the sample to be sure.
- The estimate assumes the sample represents the whole.
- The size of collections such as Hash and List is the server's approximation from 5 sampled elements.
- It runs for at most 5 minutes and shows the result up to then.

## Folder menu: bulk operations by pattern (prefix)

Right-click a folder grouped by `:`. For the folder `cache:item:`, the pattern is `cache:item:*`, and **all keys** under it are targeted, including more than the tree shows (5000 per DB).

| Item                    | Action                                                                                                                                               |
| ----------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Count keys**          | Counts the keys matching the pattern. If there are too many, it says `at least N keys`.                                                              |
| **Memory usage**        | Adds up the memory of the first 10000 keys. If there are more, the value covers only the first part.                                                 |
| **Set TTL for all…**    | Asks for seconds, then after a confirmation dialog showing the target count, sets an expiry on all keys. When the time passes, the keys are deleted. |
| **Remove TTL for all…** | After a confirmation dialog, removes the expiry of all keys. The keys stay forever.                                                                  |
| **Export keys…**        | Exports only keys matching this pattern.                                                                                                             |
| **Copy pattern**        | Copies `cache:item:*` (glob characters escaped).                                                                                                     |
| **Delete by pattern…**  | **Deletes all** keys matching the pattern.                                                                                                           |

### Delete by pattern

> **Warning**: **all keys matching the pattern are deleted.** This cannot be undone.

![Delete by pattern confirmation dialog](../images/redis-delete-pattern.png)

1. Right-click a folder and choose **Delete by pattern…**.
2. The keys are counted. If none match, it says so and ends.
3. The preview dialog shows **the first 20 key names** and the number of the rest. Check that you really want to delete them.
4. The **Delete N keys** button turns on only when you type **the pattern exactly** (for example `it:ui:*`).
5. Deletion starts only when you click it, and the tree refreshes when done. If it hits the 10-minute time limit, you are told; run it once more.

## Key menu

Right-click a key. When a key is renamed, deleted, or created, the tree refreshes.

| Item                                            | Action                                                                                                |
| ----------------------------------------------- | ----------------------------------------------------------------------------------------------------- |
| **Rename…**                                     | Without **Replace a key that already has this name** checked, it will not rename to an existing name. |
| **Copy to…**                                    | Copies within the same server (the original stays). Value and TTL are copied together.                |
| **Move to DB…**                                 | Moves the key to another DB (the original disappears). Refused if the target DB has the same name.    |
| **Duplicate…**                                  | Copies into the same DB. The default name is `key:copy`.                                              |
| **Set TTL…**                                    | Asks for seconds and sets an expiry. When the time passes, the key is deleted. 0 or below is refused. |
| **Remove TTL**                                  | Removes the expiry (`PERSIST`).                                                                       |
| **Copy** › **Value (string or JSON)**           | Copies the value. Enabled only for String and JSON keys, up to 1 MiB.                                 |
| **Copy** › **Read command**                     | Copies the read command for the type. Does not run it.                                                |
| **Copy** › **Command to recreate**              | Copies the commands that recreate this key. Does not run them.                                        |
| **Inspect** › **Memory usage**                  | Shows this key's memory usage as a notice.                                                            |
| **Inspect** › **Encoding, refcount, idle time** | Shows them as a notice.                                                                               |
| **Copy to another connection…**                 | Copies to another Redis connection (or another DB of the same server). See below.                     |
| **Delete…**                                     | Deletes the key.                                                                                      |

- **Read command** is, by type, one of `GET`, `HGETALL`, `LRANGE key 0 -1`, `SMEMBERS`, `ZRANGE key 0 -1 WITHSCORES`, `XRANGE key - +`, `JSON.GET`. For a large List or Set it reads all elements, so check the key's size before running it.
- **Command to recreate** builds `SET`, `HSET`, `RPUSH`, `SADD`, `ZADD`, `XADD`, `JSON.SET`, and `PEXPIRE` commands, one per line, from the value and TTL. It includes only the first 500 elements and up to 256 KiB in total; if truncated, the notice says `first elements only`. A String over 256 KiB is refused, since it would rewrite a truncated value.
- **Delete…** goes through a confirmation dialog only; typing the name is not needed. Check the name before deleting.

### Copy to another connection

1. Right-click a key and choose **Copy to another connection…**.
2. Set **Connection** (the current one is `(this one)`), **Database**, **New name**, and the overwrite checkbox, and click **Next**.
3. Click **Copy** in the confirmation dialog. If you checked overwrite, `replacing a key of that name` is appended and the button turns red.

The key is moved with `DUMP`/`RESTORE`, so value and TTL are kept. If the target has the same name, it is refused unless you checked overwrite. It may not work between different server versions. The source is only read, so it can be read-only; only the target must be writable.

## Export and import

Use **Export keys…** (DB menu, folder menu) and **Import keys…** (DB menu) to move keys to and from a file (`.jsonl`). The format does not depend on the server version.

### Export keys

1. Choose **Export keys…** from the DB menu (everything) or the folder menu (only that pattern).
2. Choose where to save. Cancelling does nothing.
3. When done, a notice shows the key count and size. Keys skipped because they could not be read are reported with the count and the first reason; if the time limit was hit, `keys may be missing` is appended.

- Contains String, Hash, List, Set, ZSet, Stream, and JSON keys, and their TTLs.
- Large keys are read in small chunks and written straight to the file, so memory use stays low.
- Unsupported types (module types other than JSON) and empty Streams are skipped. A key with a single element over 64 MiB in the file (binary values are written as hex, so from about 32 MiB) is skipped too, with the reason, because an import could not read it back.
- Stream consumer groups are not included. TTLs are set again relative to the time of import.

### File format (JSON lines)

A text file. The first line is the format marker, and after that each line is one key (large keys take several lines).

```
{"format":"dbique-redis-jsonl","version":1}
{"key":"user:1","type":"hash","ttlMs":null,"value":[["name","Kim"],["age","30"]]}
```

- `key`: the key name. If it is not UTF-8, it is written as `{"hex":"…"}`.
- `type`: `string`, `hash`, `list`, `set`, `zset`, `stream`, `ReJSON-RL`
- `ttlMs`: remaining expiry time in milliseconds; `null` if none
- `value`: the value by type. This file **contains the values as they are**, so keep it safe if the data is sensitive.

### Import keys

1. Choose **Import keys…** from the DB menu.
2. Under **Existing keys**, choose:
   - `Keep them (skip the file's version)`: existing keys are left as they are.
   - `Replace them with the file's version`: **replaces** existing keys with the file's version.
3. Click **Choose file…** and pick a file. If you chose to replace, a confirmation dialog appears first. Cancelling does nothing.
4. When done, the result appears as a notice. If some keys failed, the count and the first reason are shown. The tree refreshes.

> **Caution**: **Replace them…** **overwrites keys of the same name, and the original values are lost.** A file whose first line is not in the `dbique-redis-jsonl` format is refused. Bad lines and failed keys are skipped and the import continues; it stops when 100 have accumulated or at a line longer than 64 MiB. When it stops, the key being written is removed rather than left half written (a key being replaced keeps its old value), and earlier keys stay imported.

## Right-click menu for rows in a key tab

Right-click a row in a key tab's table (Hash, List, Set, ZSet, Stream).

| Item                                           | Action                                                                    |
| ---------------------------------------------- | ------------------------------------------------------------------------- |
| **Copy value** (**Copy member** for Set, ZSet) | Copies the value.                                                         |
| **Copy field** / **Copy index** / **Copy ID**  | Only what exists for that type appears.                                   |
| **Copy score**                                 | ZSet only.                                                                |
| **Copy row as JSON**                           | Copies that row as JSON.                                                  |
| **Edit…**                                      | Opens the row edit dialog. Disabled for binary values and Stream entries. |
| **Delete…**                                    | Opens the row delete confirmation. Disabled for binary values.            |
| **Copy command** ›                             | Copies a command template for this row. **It does not run it.**           |

Items of **Copy command**:

| Type   | Commands                                                                         |
| ------ | -------------------------------------------------------------------------------- |
| Hash   | `HSET` (set this field), `HDEL` (remove it)                                      |
| List   | `LSET` (replace this element), `LREM` (remove the first element with this value) |
| Set    | `SADD` (add it), `SREM` (remove it)                                              |
| ZSet   | `ZADD` (set its score), `ZREM` (remove it)                                       |
| Stream | `XADD` (add an entry like this), `XDEL` (remove it)                              |

> **Safety note**: paste copied commands, read and check them, then run them yourself. `LREM` removes by **value**, not index, so if the value exists several times, the first one is removed.

## Operations that need confirmation

| Operation                                     | How it is confirmed                                                                               |
| --------------------------------------------- | ------------------------------------------------------------------------------------------------- |
| **Flush db…**                                 | The button turns on only after you **type** the DB name like `db0`                                |
| **Delete by pattern…**                        | Shows the target count and first 20 keys; the button turns on only after you **type** the pattern |
| **Set TTL for all…**, **Remove TTL for all…** | A confirmation dialog showing the target count                                                    |
| **Delete…** (a single key)                    | A confirmation dialog                                                                             |
| **Import keys…** (overwrite)                  | A confirmation dialog after choosing the mode                                                     |
| **Copy to another connection…**               | A confirmation dialog                                                                             |
| Slow log **Reset…**, client **Kill**          | A confirmation dialog                                                                             |

**Rename…**, **Copy to…**, **Move to DB…**, **Set TTL…**, and **Remove TTL** run right after the input dialog. **Rename…** and **Copy to…** do not touch a key of the same name unless you check overwrite. **Move to DB…** removes the original key from its DB.

See also [MySQL tools](06-mysql-tools.md), [MongoDB tools](07-mongodb-tools.md), and [Running queries](03-query.md).
