# Redis key browser

When you expand a Redis connection, a dedicated key browser appears instead of the usual tree. You can browse keys like folders, and open a single key in a tab to view and edit its value.

## Choosing a database and the key tree

Click a Redis connection to expand it, and a tool row appears at the top with the key tree below it.

- **Database dropdown**: shows the DB number and key count, like `db0 (318)`. A DB with no keys is shown without a count, like `db2`. Initially the connection's Database (or `db0` if none) is selected.
- Changing the DB reloads the key tree. The sidebar's DB changes only in the sidebar, and does not change the DB of query tabs that are already open. New query tabs and keys opened from the sidebar use the sidebar's DB. See "Query tab DB vs. sidebar DB" below for details.
- Keys are grouped into a folder tree by `:`. For example, `cache:item:1` lives in the `cache` folder → `item` folder.
  - The `(3)` to the right of a folder is the number of keys under it. Folders start out collapsed and expand when clicked.
  - The colored badge in front of a key is its type (STR, HASH, LIST, SET, ZSET, STRM, JSON).
  - If a key is also the beginning of another key (`user` and `user:1`), it appears both as a key and as a folder.
  - Numbers inside names are sorted by numeric value (`cache:item:2` comes before `cache:item:10`).
  - A key whose name is not UTF-8 (such as the Java-serialized keys Spring's default `RedisTemplate` writes) is shown the way redis-cli prints it, like `\xac\xed\x00\x05t…`. Such a key cannot be opened or changed in the app; trying to tells you how to use it from the query tab (CLI): write the name as shown inside double quotes (`TYPE "\xac\xed\x00\x05t…"`). **Copy name** copies the name, and right-click **Copy** › **Read command** copies a command in this form.
- Keys are loaded with `SCAN`, **at most 5000** per DB are shown, and the scan stops after **10 seconds**. When it reaches 5000, the notice `Showing the first 5,000 keys; search to narrow down` appears; when time runs out first, the notice `The scan took too long and stopped; showing the keys found so far. Search to narrow down` appears. Either way, narrow down with search. If no key matches within 10 seconds, an error is shown instead of a list.
- Right-clicking a key shows **Open in tab**, **Copy name**, **Reveal in sidebar**, and key tools such as rename, copy, move, TTL, and delete. The DB selector row and folders can be right-clicked too. See [Redis tools](08-redis-tools.md).
- The target button in the tool row (**Reveal keys from commands**) turns on and off the feature that expands the tree to the keys used by commands you run in a query tab. See "Finding keys from commands" below.

## Searching keys

Type in the `Search keys (Enter)` box of the tool row and press `Enter` to search.

| Input                                | Behavior                                               |
| ------------------------------------ | ------------------------------------------------------ |
| `user` (no pattern characters)       | Finds keys whose name contains `user` (partial match). |
| `user:*` (contains `*`, `?`, or `[`) | Searches with a glob pattern.                          |

- Clear the search with `Esc` or the clear button inside the box (**Clear search**).
- If there are no results you see `No matching keys`, and if the DB is empty, `No keys`.
- When looking for a rare pattern in a DB with very many keys, the server has to scan to the end, so it can take a while.

## Creating a new key

1. Click the **New key** button in the tool row (right-clicking the DB selector row and choosing **New key…** opens the same dialog). The key is created in the DB chosen in the sidebar.
2. Fill in the values in the `New key in db0` dialog.

| Field         | Description                                                                                           |
| ------------- | ----------------------------------------------------------------------------------------------------- |
| Type          | One of String, Hash, List, Set, ZSet, Stream, JSON. JSON requires the RedisJSON module on the server. |
| Key           | The key name. Required. If the name already exists, the key is not created and you get an error.      |
| TTL (seconds) | Seconds until expiry. Empty means it never expires (`No expiry`). Values over 100 years are refused.  |
| Value         | String and JSON have a single input. For the others, enter several rows as described below.           |

3. Click **Create** and the key is created in one go (the items and TTL go in a single `MULTI`) and a tab for the new key opens. If it fails midway, no key is left behind.

Hash, List, Set, ZSet, and Stream take several items in a row table.

| Type   | Cells of a row                                                                 |
| ------ | ------------------------------------------------------------------------------ |
| Hash   | Field, Value                                                                   |
| List   | Value (change the order with the ↑ ↓ buttons; they are `RPUSH`ed from the top) |
| Set    | Member                                                                         |
| ZSet   | Member, Score                                                                  |
| Stream | ID (optional, the box above the table) and the first entry's Field, Value      |

- Typing in the last empty row creates the next empty row. The `×` on a row deletes that row.
- `Enter` in a cell moves to the next cell, or to the next row from the last cell of a row. In a Value cell, `Shift+Enter` inserts a line break. An `Enter` that only confirms a character during IME (e.g. Korean) composition does not move.
- Duplicate Field in Hash, or duplicate Member in Set and ZSet, are marked in red. You can still create with duplicates, and the later row wins.
- A ZSet Score that is not a number (`inf` and `-inf` are allowed), or an empty Field/Member, is marked red and **Create** is disabled. It is also disabled when there is no row with a value.

## Key tabs

**A single click** on a key opens it in that connection's **preview tab**. There is one preview tab per connection and its title is **italic**. Opening another key with a single click does not create a new tab; that tab switches to the new key. This is good for browsing.

- Double-clicking a key, clicking the ▶ button or **Open in tab**, double-clicking the preview tab's title, or clicking **Keep open** (the pin icon) in the top row **pins** the tab (it becomes a normal tab). Editing the value, TTL, or name pins it too. A pinned key tab does not switch to the next key.
- If the same key is already open, no new tab is created and you are taken to that one.
- Double-clicking a string in a response of a query tab (CLI) (`KEYS`, `SCAN` results, etc.), or a cell of a table opened with **Show as table**, opens that value in the preview tab if it is a key name in this DB. If it is not a key, you only get the notice `"…" is not a key in db0`. Values over 200 characters or containing line breaks are not treated as keys. See [Redis in Running queries](03-query.md).

The tab title is the key name. The connection and DB the key lives in are in the `connection / dbN` chips of the card header at the top of the tab, next to the connection badges (`PROD`, …). A key lives in one DB, so this DB chip only shows it and cannot be picked.

### Top row

The card header holds the icon buttons (delete, refresh, show command, reveal in sidebar, keep open) on its right; the type badge, key name box, and TTL box are on the row below.

| Item                                  | Description                                                                                                                                                                                                      |
| ------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Type badge                            | Hash, List, Set, ZSet, String, Stream, JSON                                                                                                                                                                      |
| Key name box                          | Edit the name and press ✓ (**Rename**) or `Enter` to rename. A name that already exists is refused.                                                                                                              |
| TTL box                               | In seconds. `-1` means no expiry. After editing the value, apply with ✓ (**Apply TTL**) or `Enter`, and revert with ↺ (**Reset TTL**). Applying `-1` removes the expiry; other values of 0 or below are refused. |
| Trash can (**Delete key**)            | Deletes the key after a confirmation dialog.                                                                                                                                                                     |
| Refresh (**Refresh**)                 | Reloads the key information and value.                                                                                                                                                                           |
| Code button (**Show command**)        | Copies the Redis command that reads this key (`GET`, `HGETALL`, `LRANGE k 0 99` …) to the clipboard (`Copied the read command`). It does not touch the query tab, so paste it into the CLI and run it.           |
| Target button (**Reveal in sidebar**) | Expands the sidebar tree down to this key and selects it. If this key's DB differs from the sidebar's DB, the sidebar switches to that DB.                                                                       |
| Pin button (**Keep open**)            | Shown only on a preview tab. Pins the tab.                                                                                                                                                                       |

After a rename or delete, the sidebar's key list and the DB key count are refreshed. The search term and expanded folders stay as they were.

### Viewing values: Hash, List, Set, ZSet, Stream

A table appears per type. The first column header shows the total count, like `ID (Total: 3)` (`Index` for List).

| Type   | Columns                                  |
| ------ | ---------------------------------------- |
| Hash   | ID, Field, Value                         |
| List   | Index, Value                             |
| Set    | ID, Member                               |
| ZSet   | ID, Member, Score (in score order)       |
| Stream | ID, Fields (the fields as a JSON object) |

- Large keys are loaded 200 at a time. Click **Load more** below the table to load more; progress is shown like `200 of 1000 loaded`.
- The table shows only the first 300 characters of a value. The eye button on a row (**View the whole value**) shows the whole value in a popup, nicely formatted if it is JSON. Copy with **Copy** in the popup.
- Clicking a column title sorts the loaded rows. One click is ascending, two clicks descending, three clicks the original order.
- Search rows with the `Search (Enter)` box at the top right of the table. For Hash, Set, and ZSet the server searches by partial match or glob pattern (`user:*`); for List and Stream it searches among the rows already loaded. Clear with `Esc`. A server search looks for at most 10 seconds at a time and shows the rows found by then. If it has found none yet, `No matches so far; Load more searches further` appears; click **Load more** to keep searching.
- Each row has four buttons: view, **Edit**, **Delete**, and **Copy the value**.
- Right-clicking a row also gives the same actions plus a menu of copy formats and command templates. See [Redis tools](08-redis-tools.md).

### Viewing values: String, JSON

Shown as text. JSON is nicely formatted, and the size is shown like `1.5 KiB`. A String in JSON format gets a `· JSON` mark.

### Editing values

| What you want to do | How                                                            |
| ------------------- | -------------------------------------------------------------- |
| Add a row           | **Add row** above the table                                    |
| Edit a row          | The row's **Edit** button                                      |
| Delete a row        | The row's **Delete** button → confirmation (`Delete row`)      |
| Edit String, JSON   | **Edit** → change the text and **Save** (**Cancel** to cancel) |

The input fields of the **Add row** dialog depend on the type.

| Type          | Input fields                                                                    |
| ------------- | ------------------------------------------------------------------------------- |
| Hash          | Field, Value                                                                    |
| List          | Value, Position (`Tail (RPUSH)` or `Head (LPUSH)`)                              |
| Set           | Member                                                                          |
| ZSet          | Member, Score                                                                   |
| Stream        | ID (Redis decides if empty), Fields (a JSON object such as `{"item": "W-001"}`) |
| String / JSON | Value / JSON                                                                    |

- A Hash field name, or a Set or ZSet member name, can also be changed with **Edit**. If the new name already exists, it is refused.
- Stream entries cannot be edited, only added and deleted.
- Even in a List with several identical values, exactly the row you clicked is deleted.
- Deleting the last element makes Redis delete the key too. The tree is then refreshed, and the tab shows an error that the key does not exist.
- Saving reloads the key information and rows.

### When editing is not possible

- A non-UTF-8 value (binary) is shown as garbled characters, and **Edit** and **Delete** on that row are disabled. For a String, **Edit** is disabled and a warning appears.
- A String or JSON over 1 MiB shows only the first 1 MiB and cannot be edited (`Only the first 1 MiB is shown; values this large cannot be edited here.`).
- If the value was changed or removed elsewhere after you opened the screen, you get an error like `no longer exists; refresh to see the current value`. Press **Refresh** to see the current value.
- If the key was deleted, you get `Key "…" does not exist` (Not found).

## Query tab DB vs. sidebar DB

A Redis query tab (CLI) has its own DB, shown in the DB chip of the card header like `db3`, and the prompt in front of the input line (`db3>`) is that DB too.

- If you run `SELECT 3` in the tab and it succeeds, that tab's DB chip and prompt become 3, and later commands in that tab run in DB 3. In pasted multiple lines, DB 3 applies from the line after `SELECT`. Other tabs and the sidebar are not affected.
- You can also click the DB chip (`⌄`) and pick from the list (`db0 (12)`, the same list as the sidebar's DB picker). The chip is disabled while a command runs.
- The sidebar's DB dropdown changes only in the sidebar. It does not follow you when you move between tabs or when a query tab's DB differs, and choosing a DB in the sidebar leaves open query tabs' DB as it is. Nothing tells you when the two differ.
- To bring the sidebar to a query tab's DB, right-click the tab and choose **Reveal in sidebar**.
- New query tabs (`+`) and keys opened from the sidebar use the sidebar's DB. **Show command** on a key tab only copies the command. If the key's DB differs from the CLI's prompt DB, align them with `SELECT` before pasting.

## Finding keys from commands

When you run a command that handles keys in a query tab (`GET`, `SET`, `HGET`, `HSET`, `LPUSH`, `SADD`, `ZADD`, `XADD`, `EXPIRE`, `TTL`, `TYPE`, `DEL`, etc.), it can be reflected in the sidebar tree. Turn it on and off with the target button in the tool row (**Reveal keys from commands**). It is off by default, and the chosen value is kept for the next launch.

- **When on**, if the DB of the tab you are viewing is the same as the sidebar's DB, the tree expands the `:` folders down to the command's **first key**, selects it, and scrolls it into view. The same happens when you switch the key tab you are viewing. A key that is not in the loaded list (in a DB with more than 5000 keys, for example) is inserted into the list if it exists on the server. The whole key list is not reloaded.
- **Whether on or off**, when a command run in the sidebar DB creates a key (`SET`, `HSET`, etc.), it appears in the tree and the folder count increases, and `DEL` and `UNLINK` remove it from the tree. Commands such as `RENAME`, `MOVE`, and `FLUSHDB` reload the tree.
- If a search term is active, the tree is a filtered list, so new keys are not inserted. A command that makes a key disappear by removing its last element, such as `LPOP`, is not reflected in the tree right away, so refresh.
- Regardless of the toggle, you can always find a key in the tree with **Reveal in sidebar** in the key tab's top row and the key's right-click menu.

If you want to type commands yourself, see the Redis part (CLI) of [Running queries](03-query.md). You can clear the screen with `Ctrl+L`, recall earlier commands with `↑`/`Ctrl+R`, complete command and key names with `Tab`, and read a large key 100 at a time with `Load more`.
