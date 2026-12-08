# Redis tools

Right-click a Redis connection, the DB selector row, a key folder, a key, or a row in a key tab to use tools such as server status, bulk key operations, export and import, and copying keys. These tools appear only on Redis connections. For how to use the key browser itself, read [Redis key browser](05-redis.md) first.

> **Safety note**: tools that delete keys are protected like this.
>
> - **Flush db…** and **Delete by pattern…** enable the confirm button only when you **type `db0` or the pattern (`cache:*`) exactly**.
> - **Delete…** (a single key), **Disconnect**, and **Reset…** go through a confirmation dialog.
> - **Commands that recreate a key**, **read commands**, and **row commands such as HSET/HDEL** are **only copied to the clipboard, neither put in the editor nor run.** Paste them into a query tab, read them, and run them yourself.
>
> The full list is in "Operations that need confirmation" at the end of this page.

## Menus at a glance

An item with `›` on its right is a submenu. Open it by hovering or with `Enter` or `→`, and go back with `←`.

| Target           | Where to right-click                                                                                              | Menu items                                                                                                                                                                                                               |
| ---------------- | ----------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Connection       | The connection in the sidebar                                                                                     | **New query tab**, **Server info**, **Slow log**, **Clients**, **Pub/Sub**, **Monitor**, **Edit**, **Delete**, **Refresh**                                                                                               |
| DB               | The DB selector row above the key list (the row with the dropdown and the **New key** button; not the search box) | **Count keys**, **New key…**, **Export keys…**, **Import keys…**, **Flush db…**                                                                                                                                          |
| Folder           | A key folder grouped by `:`                                                                                       | **Count keys**, **Memory usage**, **Set TTL for all…**, **Remove TTL for all…**, **Export keys…**, **Copy pattern**, **Delete by pattern…**                                                                              |
| Key              | A key                                                                                                             | **Open in tab**, **Copy name**, **Reveal in sidebar**, **Rename…**, **Copy to…**, **Move to DB…**, **Duplicate…**, **Set TTL…**, **Remove TTL**, **Copy** ›, **Inspect** ›, **Copy to another connection…**, **Delete…** |
| Row in a key tab | A table row of Hash, List, Set, ZSet, Stream                                                                      | **Copy value** etc., **Edit…**, **Delete…**, **Copy command** ›                                                                                                                                                          |

## Server panels

Right-click a connection to open five panels as tabs. Opening the same panel again takes you to the tab that is already open.

### Server info

![Server info panel](../images/redis-info.png)

Shows the server's state as cards: **Server** (version, mode, uptime), **Clients**, **Memory** (usage, maximum, fragmentation ratio), **Stats** (commands per second, hits/misses and hit rate, etc.), **Keyspace** (key count per DB), **Replication** (role, etc.).

- `Auto refresh` is off by default. When on, it refreshes at 10 s / 30 s / 1 min intervals (it cannot be shorter than 10 seconds). Refresh by hand with **Refresh**. It pauses while you look at another tab.
- Below, the raw `INFO` is folded by section. Filter keys and values with the `Search the raw INFO (keys and values)` box.

### Slow log

Shows the slow commands the server recorded, up to the latest 128, in a table (ID, Time, Duration, Command, Client). Long arguments of commands are truncated. If it is empty, `The slow log is empty: …` appears.

- Refresh with **Refresh**.
- **Reset…** clears all of the server's slow log.

> **Caution**: **Reset…** shows a confirmation dialog. The server cannot bring back records you cleared.

### Clients

Shows the clients connected to the server (`CLIENT LIST`) in a table: ID, Address, Name, User, Age, Idle, DB, Last command. Up to 1000 are shown, and you are told if there are more. DBique's own connection is marked `(DBique)`.

- At the top are the **Refresh** button and `Auto refresh` (off by default, 10 s / 30 s / 1 min).
- Clicking **Kill** on a row shows a confirmation dialog (`Disconnect client`), and that connection is disconnected only after you click **Disconnect**.

> **Caution**: disconnecting another client cuts off what that client was doing. DBique's own connection reconnects automatically even if it is disconnected.

### Pub/Sub

Look at the channel list, receive messages in real time, and send messages.

- Expand **Active channels** (folded) to see channels that have subscribers, the subscriber count (Subscribers), and the number of pattern subscriptions. Filter and refresh with the `Glob filter, e.g. news.*` box and **Refresh**. Clicking **Use** on a channel row puts the channel name in the subscribe box below. Up to 500 are shown.
- Subscribe: write channels separated by commas in the box (`orders, alerts`) and click **Subscribe**. If you check **Pattern**, the value in the box is subscribed to as a pattern (`news.*`, `h?llo`). Received messages pile up with time, channel, and content. Stop with **Unsubscribe**. **Copy** copies the received messages.
- Send: write in the `Channel` and `Message` boxes at the bottom and click **Publish**, and the message is published and the notice `Delivered to N subscribers` appears. It publishes immediately without a confirmation dialog.

Limits and things to note:

- Subscribing happens on a dedicated connection that DBique opens separately.
- **Only the latest 1000 messages are kept**, and when it overflows, the oldest are discarded (`… older messages were dropped.`).
- **After at most 10 minutes** it stops by itself and shows the reason.
- **Looking at another tab stops the subscription** (`Stopped because the tab was hidden; subscribe again to continue`), and closing the panel stops it too. When you come back, you have to click **Subscribe** again.

### Monitor

Shows every command the server runs in real time (`MONITOR`).

> **Warning**: `MONITOR` echoes every command the server runs, so it **slows the server down.** The busier the server, the slower it gets, so on a production server use it only when really needed, and briefly. Commands may contain **sensitive values** such as passwords and personal information. This warning is always shown at the top of the panel.

- Choosing **Monitor** from the connection menu first shows the confirmation dialog `Open Monitor on "connection"?`. It contains the warning above, and the panel opens only after you click **Open Monitor**.
- On a connection marked **Production** (see "Production protection" in [Getting started](01-start.md)), it does not open and tells you why (`MONITOR is refused on …, a production connection …`). The server also refuses to start `MONITOR` for the same reason, so **Start** in a panel that was already open ends in an error too. Use another connection, or turn off Production in the connection settings.
- It starts only when you click **Start** and stops with **Stop**. It does not start automatically.
- It stops by itself after **30 seconds** or **5000 lines**, whichever comes first, and shows the reason.
- Looking at another tab or closing the panel also stops it (`Stopped because the tab was hidden. …`).
- Filter lines with the `Filter lines (substring)` box and copy with **Copy**.

## DB menu

Right-click the DB selector row above the key list (the row with the `db0 (318)` dropdown). Right-clicking in the search box shows the default menu such as copy/paste.

| Item                 | Action                                                                                                                                                                                                                                                                                            |
| -------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Count keys**       | Shows the number of keys in that DB as a notice (`db0 has 317 keys`).                                                                                                                                                                                                                             |
| **New key…**         | Opens the same dialog as the **New key** button. Enter Type, Key, and TTL (seconds), and for Hash/List/Set/ZSet/Stream enter several rows; it creates the key in one go and opens a key tab. A name that already exists is refused. See "Creating a new key" in [Redis key browser](05-redis.md). |
| **Memory analysis…** | Opens a tab that analyzes which keys and prefixes use a lot of memory. See "Memory analysis…" below.                                                                                                                                                                                              |
| **Export keys…**     | Exports all keys of this DB to a file. See "Export and import" below.                                                                                                                                                                                                                             |
| **Import keys…**     | Imports an exported file into this DB.                                                                                                                                                                                                                                                            |
| **Flush db…**        | **Deletes all** keys of this DB.                                                                                                                                                                                                                                                                  |

### Flush db

> **Warning**: **all keys of the selected DB (`db0`, etc.) are deleted.** This cannot be undone. Other DBs are not affected.

The `Flush db0` confirmation dialog says `Deletes every key in db0 on "connection". This cannot be undone.` The **Flush database** button turns on only when you **type the DB name exactly, like `db0`,** in the input box. It deletes asynchronously so that the server does not stall even with very many keys. When done, the tree refreshes.

![A confirmation dialog that turns on only after typing the name](../images/typed-confirm.png)

### Memory analysis

See which keys, which prefixes (the part before `:`, like `user:` or `cache:page:`), and which types use a lot of memory. One tab opens per DB. Clicking again on the same DB takes you to the tab that is already open.

1. Choose **Memory analysis…** from the DB menu.
2. In **Keys to sample**, choose how many keys to measure (1,000 / 10,000 / 50,000 / 100,000; default 10,000). Next to it appears `N keys in db0: sampling 10,000 of them.` or `N keys in db0: the whole database is scanned.` If the DB has no more keys than the chosen number, everything is scanned.
3. Click **Analyze**. While running, `N of M keys measured` is shown, and clicking **Stop** shows the result for the keys measured so far (it tells you `Stopped early: figures cover the keys measured.`). Closing the tab stops the analysis. It keeps going even if you look at another tab during the analysis.

The result has four parts.

- **Summary**: the number of keys measured and the total keys in the DB, the memory used by the measured keys, the **estimate for the whole DB** (for a sample, the measured size scaled to the total key count), and the server-wide `used_memory` (all DBs included).
- **Biggest keys**: the name, type, size, element count (length for a String), and remaining TTL of the 50 largest keys. **Double-clicking** a row opens that key in the preview tab.
- **Prefixes**: key count and size per prefix, and the share of the measured size (a bar and %). Switch the unit between `a:`, `a:b:`, and `a:b:c:` with **Depth 1/2/3**. Keys without `:` are grouped as `(no prefix)`. If there are more than 500 prefixes, only the big ones are shown.
- **Types**: key count and size per type.

**Copy as CSV** on each table copies the table to the clipboard as CSV (the first line is the header). Sizes go in as numbers of bytes.

> **Caution**: analysis puts load on the server. It asks `MEMORY USAGE` for each key, so the bigger the sample and the busier the server, the bigger the effect. On a **connection marked as production**, a confirmation dialog appears before starting. It does not read values and does not use `KEYS` (only `SCAN`), and it processes 1000 at a time.

Limits and things to note:

- The sample is the keys that `SCAN` returns first. They are spread evenly regardless of name order, but with a small sample you may miss a very large key that is rare. To be sure, increase the sample.
- The estimate assumes the sample represents the whole.
- The size of collections such as Hash and List is the server's approximation from a sample of 5 elements.
- It runs for at most 5 minutes at a time and shows the result up to then.

## Folder menu: bulk operations by pattern (prefix)

Right-click a folder grouped by `:`. For the folder `cache:item:`, the pattern is `cache:item:*`, and **all keys** under it are targeted. This includes more keys than the tree shows (5000 per DB).

| Item                    | Action                                                                                                                                                                          |
| ----------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Count keys**          | Counts the keys matching the pattern exactly and shows it as a notice (`cache:*: 300 keys in db0`). If it stops counting because there are too many, it says `at least N keys`. |
| **Memory usage**        | Adds up and shows the memory usage of the first 10000 keys (`cache:*: 14.1 KB across 300 keys`). If there are more, it tells you the value counts only the first part.          |
| **Set TTL for all…**    | Asks for seconds, goes through a confirmation dialog showing the number of targets, then sets an expiry on all keys. When the time passes, the keys are deleted.                |
| **Remove TTL for all…** | After a confirmation dialog, removes the expiry of all keys. The keys will stay forever.                                                                                        |
| **Export keys…**        | Exports only keys matching this pattern.                                                                                                                                        |
| **Copy pattern**        | Copies the `cache:item:*` pattern to the clipboard (glob characters are escaped).                                                                                               |
| **Delete by pattern…**  | **Deletes all** keys matching the pattern.                                                                                                                                      |

### Delete by pattern

> **Warning**: **all keys matching the pattern are deleted.** This cannot be undone.

![Delete by pattern confirmation dialog](../images/redis-delete-pattern.png)

1. Right-click a folder and choose **Delete by pattern…**.
2. First the notice `Counting keys matching …` appears and the keys are counted. If no key matches, `No keys match …` appears and it ends.
3. The preview dialog (`Delete keys by pattern`) shows, along with `Deletes 3 keys matching it:ui:* in db0 on "connection". This cannot be undone.`, **the first 20 key names** and the number of the rest. Check that these are keys you really want to delete.
4. The **Delete N keys** button turns on only when you type **the pattern exactly** (for example `it:ui:*`) in the input box.
5. Deletion starts only when you click it. The notice `Deleting …` appears, and when finished `Deleted 3 keys matching it:ui:*` appears. The tree refreshes. If it hits the 10-minute time limit, you are told `Stopped at the time limit; run it again for the rest`, so run it once more.

## Key menu

Appears when you right-click a key. When a key is renamed, deleted, or newly created, the tree refreshes.

| Item                                            | Action                                                                                                                                                     |
| ----------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Rename…**                                     | Enter a new name. Unless you check **Replace a key that already has this name**, it will not rename to a name that already exists.                         |
| **Copy to…**                                    | Copies the key within the same server (the original stays). You set New name, Database, and the overwrite checkbox. The value and TTL are copied together. |
| **Move to DB…**                                 | Moves the key to another DB (the original disappears). If the same name exists in the target DB, it is refused.                                            |
| **Duplicate…**                                  | Copies into the same DB. The default name is `key:copy`.                                                                                                   |
| **Set TTL…**                                    | Asks for seconds and sets an expiry. When the time passes, the key is deleted. 0 or below is refused.                                                      |
| **Remove TTL**                                  | Removes the expiry (`PERSIST`).                                                                                                                            |
| **Copy** › **Value (string or JSON)**           | Copies the value to the clipboard. Enabled only for String and JSON keys, up to 1 MiB.                                                                     |
| **Copy** › **Read command**                     | Copies the read command that fits the type to the clipboard (`Copied the read command`). It does not run it.                                               |
| **Copy** › **Command to recreate**              | Copies the commands that recreate this key (explained below). It does not run them.                                                                        |
| **Inspect** › **Memory usage**                  | Shows this key's memory usage as a notice (`app:version uses 40 B`).                                                                                       |
| **Inspect** › **Encoding, refcount, idle time** | Shows the internal encoding, reference count, and idle time as a notice.                                                                                   |
| **Copy to another connection…**                 | Copies to another Redis connection (or another DB of the same server). See below.                                                                          |
| **Delete…**                                     | Deletes the key.                                                                                                                                           |

- **Read command** is, depending on the type, one of `GET`, `HGETALL`, `LRANGE key 0 -1`, `SMEMBERS`, `ZRANGE key 0 -1 WITHSCORES`, `XRANGE key - +`, and `JSON.GET`. For a large List or Set it reads all elements, so check the key's size before running it.
- **Command to recreate** builds `SET`, `HSET`, `RPUSH`, `SADD`, `ZADD`, `XADD`, `JSON.SET`, and `PEXPIRE` commands, one per line, from the key's value and TTL. It includes only the first 500 elements and up to 256 KiB in total, and if truncated, the notice says `first elements only`. A String over 256 KiB would rewrite a truncated value, so it is refused. After copying, the notice `Copied the command that recreates the key` (`Copied a command with the first elements only` if truncated) appears. Paste it into a query tab and run it and the key is recreated.
- **Delete…** goes through only a `Delete "key" from db0?` confirmation dialog (typing the name is not needed). Check the name before deleting even a single key.

### Copy to another connection

1. Right-click a key and choose **Copy to another connection…**.
2. In the `Copy key to another connection` dialog, set **Connection** (the list of Redis connections; the current one is `(this one)`), **Database**, **New name**, and the overwrite checkbox, and click **Next**.
3. The confirmation dialog shows `Copy "key" (db0 on "A") to "name" in db0 on "B"?`. If you checked overwrite, `replacing a key of that name` is appended and the button turns red. Click **Copy** to copy.

The key is moved by serializing it with a server feature (`DUMP`/`RESTORE`), so the value and TTL are kept. If the same name exists in the target, it is refused unless you checked overwrite. It may not be compatible between different server versions. The source connection is only read, so it can be read-only; only the target connection must be writable.

## Export and import

Use **Export keys…** in the DB menu or folder menu and **Import keys…** in the DB menu to move keys to and from a file (`.jsonl`). It is a format that does not depend on the server version.

### Export keys

1. Choose **Export keys…** from the DB menu (everything) or the folder menu (only that pattern).
2. A dialog asks where to save. Cancelling does nothing.
3. The notice `Exporting keys…` appears, and when finished `Exported 300 keys (45.1 KB) to path` appears. If some keys were skipped because they could not be read, the count and the first reason are shown too, and if the time limit was hit, `keys may be missing` is appended.

- It contains String, Hash, List, Set, ZSet, Stream, and JSON keys, and their TTLs.
- Even keys with large values are read in small chunks and written straight to the file, so it does not use much memory.
- Unsupported types (module types other than JSON) and empty Streams are skipped. A key with a single element (a field value, a member, …) that takes over 64 MiB in the file (binary values are written as hex, so from about 32 MiB) is skipped too, with the reason, because an import could not read it back.
- Stream consumer groups are not included. TTLs are set again relative to the time of import.

### File format (JSON lines)

It is a text file, so you can open and look at it. The first line is the format marker, and after that each line is one key (large keys take several lines).

```
{"format":"dbique-redis-jsonl","version":1}
{"key":"user:1","type":"hash","ttlMs":null,"value":[["name","Kim"],["age","30"]]}
```

- `key`: the key name. If it is not UTF-8, it is written as `{"hex":"…"}`.
- `type`: `string`, `hash`, `list`, `set`, `zset`, `stream`, `ReJSON-RL`
- `ttlMs`: the remaining expiry time (milliseconds). `null` if there is no expiry
- `value`: the value by type. This file **contains the keys' values as they are**, so if the data is sensitive, keep the file safe.

### Import keys

1. Choose **Import keys…** from the DB menu.
2. In the `Import keys into db0` dialog, choose under **Existing keys**.
   - `Keep them (skip the file's version)`: keys that already exist are left as they are and the file's version is skipped.
   - `Replace them with the file's version`: **replaces** keys that already exist with the file's version.
3. Click **Choose file…** and choose a file. If you chose to overwrite, a confirmation dialog (`Replace existing keys?`) appears first once more. Cancelling does nothing.
4. The notice `Importing keys…` appears, and when finished the result appears, like `Imported 300 of 300 keys from path. 2 already existed and were kept`. If some keys failed, the count and the first reason are shown. The tree refreshes.

> **Caution**: choosing **Replace them…** **overwrites keys of the same name with the file's values, and the original values are lost.** A file whose first line is not in this format (`dbique-redis-jsonl`) is refused. Bad lines and failed keys are skipped and the rest continue to be imported; it stops when 100 have accumulated. It also stops at a line longer than 64 MiB. When it stops, the key it was writing is removed rather than left half written (a key it was replacing keeps its old value), and the keys before it stay imported.

## Right-click menu for rows in a key tab

Right-clicking a row in a key tab's table (Hash, List, Set, ZSet, Stream) opens a menu. It also contains the same actions as the buttons on the right of a row.

| Item                                           | Action                                                                                      |
| ---------------------------------------------- | ------------------------------------------------------------------------------------------- |
| **Copy value** (**Copy member** for Set, ZSet) | Copies the value.                                                                           |
| **Copy field** / **Copy index** / **Copy ID**  | Only what exists for that type appears, such as a Hash field, a List index, or a Stream ID. |
| **Copy score**                                 | Appears only for ZSet.                                                                      |
| **Copy row as JSON**                           | Copies that row as JSON.                                                                    |
| **Edit…**                                      | Opens the row edit dialog. Disabled for binary values and Stream entries.                   |
| **Delete…**                                    | Opens the row delete confirmation dialog. Disabled for binary values.                       |
| **Copy command** ›                             | Copies a command template for this row to the clipboard. **It does not run it.**            |

The items of **Copy command** differ by type.

| Type   | Commands available                                                               |
| ------ | -------------------------------------------------------------------------------- |
| Hash   | `HSET (set this field)`, `HDEL (remove it)`                                      |
| List   | `LSET (replace this element)`, `LREM (remove the first element with this value)` |
| Set    | `SADD (add it)`, `SREM (remove it)`                                              |
| ZSet   | `ZADD (set its score)`, `ZREM (remove it)`                                       |
| Stream | `XADD (add an entry like this)`, `XDEL (remove it)`                              |

> **Safety note**: copied commands must be pasted, read and checked, and then run by yourself. `LREM` removes by **value**, not by index, so if the same value exists several times, the first one is removed.

## Operations that need confirmation

| Operation                                     | How it is confirmed                                                                                       |
| --------------------------------------------- | --------------------------------------------------------------------------------------------------------- |
| **Flush db…**                                 | The button turns on only after you **type** the DB name like `db0`                                        |
| **Delete by pattern…**                        | Shows the target count and the first 20 keys, and the button turns on only after you **type** the pattern |
| **Set TTL for all…**, **Remove TTL for all…** | A confirmation dialog showing the target count                                                            |
| **Delete…** (a single key)                    | A confirmation dialog                                                                                     |
| **Import keys…** (overwrite)                  | A confirmation dialog after choosing the mode                                                             |
| **Copy to another connection…**               | A confirmation dialog                                                                                     |
| Slow log **Reset…**, client **Kill**          | A confirmation dialog                                                                                     |

**Rename…**, **Copy to…**, **Move to DB…**, **Set TTL…**, and **Remove TTL** run right after the input dialog (no separate confirmation dialog). **Rename…** and **Copy to…** do not touch a key of the same name unless you check overwrite. With **Move to DB…**, the original key disappears from its original DB.

See also [MySQL tools](06-mysql-tools.md), [MongoDB tools](07-mongodb-tools.md), and [Running queries](03-query.md).
