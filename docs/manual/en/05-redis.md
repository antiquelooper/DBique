# Redis key browser

Expanding a Redis connection shows a key browser instead of the usual tree. Open a key in a tab to view and edit its value.

## Choosing a database and the key tree

- **Database dropdown**: shows the DB number and key count, like `db0 (318)`. Initially the connection's Database (or `db0`).
- Changing the DB reloads the key tree. The sidebar's DB does not change the DB of open query tabs; new query tabs and keys opened from the sidebar use the sidebar's DB. See "Query tab DB vs. sidebar DB" below.
- Keys are grouped into a folder tree by `:`; the `(3)` next to a folder is the number of keys under it, and the badge before a key is its type. A key that is also the beginning of another (`user` and `user:1`) appears both as a key and as a folder.
- A key whose name is not UTF-8 (such as Java-serialized keys from Spring's default `RedisTemplate`) is shown as redis-cli prints it, like `\xac\xed\x00\x05t…`. It cannot be opened or changed in the app; use the query tab (CLI) with the name as shown inside double quotes (`TYPE "\xac\xed\x00\x05t…"`). **Copy name** copies the name, and right-click **Copy** › **Read command** copies a command in this form.
- Keys are loaded with `SCAN`, at most **5000** per DB and for at most **10 seconds**. At the limit you see `Showing the first 5,000 keys. Search to narrow down` or `Scan stopped early; showing keys found so far. Search to narrow down`. If nothing is found within 10 seconds, an error is shown.
- Right-clicking a key shows **Open in tab**, **Copy name**, **Reveal in sidebar**, and key tools such as rename, copy, move, TTL, and delete. The DB selector row and folders can be right-clicked too. See [Redis tools](08-redis-tools.md).
- The target button in the tool row (**Reveal keys from commands**) turns on "Finding keys from commands".

## Searching keys

Type in the `Search keys (Enter)` box and press `Enter`. Text without pattern characters, like `user`, matches keys whose name contains it; text with `*`, `?`, or `[` is a glob pattern (`user:*`). Clear with `Esc` or **Clear search**.

A rare pattern in a DB with very many keys can take a while, since the server scans to the end.

## Creating a new key

1. Click **New key** in the tool row (or right-click the DB selector row → **New key…**). The key is created in the DB chosen in the sidebar.
2. Fill in the `New key in db0` dialog.

| Field         | Description                                                                                    |
| ------------- | ---------------------------------------------------------------------------------------------- |
| Type          | String, Hash, List, Set, ZSet, Stream, JSON. JSON requires the RedisJSON module on the server. |
| Key           | Required. An existing name gives an error and nothing is created.                              |
| TTL (seconds) | Empty means `No expiry`. Values over 100 years are refused.                                    |
| Value         | String and JSON take one input; the others take rows in the table below.                       |

3. Click **Create**: the key is created in one go (items and TTL in a single `MULTI`) and its tab opens. If it fails, no key is left behind.

| Type   | Cells of a row                                                            |
| ------ | ------------------------------------------------------------------------- |
| Hash   | Field, Value                                                              |
| List   | Value (reorder with ↑ ↓; they are `RPUSH`ed from the top)                 |
| Set    | Member                                                                    |
| ZSet   | Member, Score                                                             |
| Stream | ID (optional, the box above the table) and the first entry's Field, Value |

- Typing in the last empty row adds another; `×` deletes a row.
- `Enter` moves to the next cell (the next row from the last cell). In a Value cell, `Shift+Enter` inserts a line break.
- Duplicate Hash fields or Set/ZSet members are marked red but allowed; the later row wins.
- A ZSet Score that is not a number (`inf` and `-inf` are allowed), or an empty Field/Member, is marked red and **Create** is disabled. It is also disabled when no row has a value.

## Key tabs

**A single click** on a key opens it in that connection's **preview tab** (title in **italic**, one per connection). Clicking another key switches that tab instead of opening a new one.

- Double-clicking a key, the ▶ button, **Open in tab**, double-clicking the preview tab's title, or **Keep open** (the pin icon) in the top row **pins** the tab. Editing the value, TTL, or name pins it too. A pinned tab does not switch to another key.
- If the key is already open, you are taken to that tab.
- Double-clicking a string in a query tab (CLI) response (`KEYS`, `SCAN` results, etc.) or a cell of a table opened with **Show as table** opens it in the preview tab if it is a key in this DB; otherwise you get `"…" is not a key in db0`. Values over 200 characters or with line breaks are not treated as keys. See [Redis in Running queries](03-query.md).

The `connection / dbN` chip in the card header only shows the key's DB; it cannot be picked.

### Top row

| Item                                  | Description                                                                                                                                         |
| ------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| Key name box                          | Edit the name and press ✓ (**Rename**) or `Enter`. An existing name is refused.                                                                     |
| TTL box                               | Seconds; `-1` means no expiry. Apply with ✓ (**Apply TTL**) or `Enter`; revert with ↺ (**Reset TTL**). Of values 0 or below, only `-1` is accepted. |
| Code button (**Show command**)        | Copies the command that reads this key (`GET`, `HGETALL`, `LRANGE k 0 99` …). Paste it into the CLI to run it.                                      |
| Target button (**Reveal in sidebar**) | Expands the sidebar tree to this key and selects it. If the sidebar's DB differs, it switches to this key's DB.                                     |

The trash can (**Delete key**) deletes after confirmation. After a rename or delete, the key list and DB key count refresh; the search term and expanded folders stay.

### Viewing values: Hash, List, Set, ZSet, Stream

The first column header shows the total, like `ID (Total: 3)` (`Index` for List). ZSet is in score order; Stream fields are a JSON object.

- Loaded 200 at a time. **Load more** loads more, with progress like `200 of 1000 loaded`.
- Only the first 300 characters of a value are shown. The eye button (**View the whole value**) shows the whole value in a popup (formatted if JSON); copy with **Copy**.
- Clicking a column title sorts the loaded rows (ascending → descending → original order).
- The `Search (Enter)` box searches rows. For Hash, Set, and ZSet the server searches by partial match or glob pattern for at most 10 seconds and shows the rows found by then; List and Stream search among the loaded rows. If nothing has been found yet, `No matches yet; Load more searches further` appears; click **Load more** to keep searching.
- Each row has view, **Edit**, **Delete**, and **Copy the value** buttons. Right-clicking gives the same actions plus copy formats and command templates. See [Redis tools](08-redis-tools.md).

### Viewing values: String, JSON

Shown as text. JSON is formatted.

### Editing values

| What you want to do | How                                                            |
| ------------------- | -------------------------------------------------------------- |
| Add a row           | **Add row** above the table                                    |
| Edit a row          | The row's **Edit**                                             |
| Delete a row        | The row's **Delete** → confirmation (`Delete row`)             |
| Edit String, JSON   | **Edit** → change the text and **Save** (**Cancel** to cancel) |

- The **Add row** fields match the row cells for a new key. For List, choose Position: `Tail (RPUSH)` or `Head (LPUSH)`. For Stream, enter an ID (Redis decides if empty) and Fields (a JSON object such as `{"item": "W-001"}`).
- A Hash field name, or a Set or ZSet member name, can also be changed with **Edit**. An existing new name is refused.
- Stream entries cannot be edited, only added and deleted.
- Deleting the last element makes Redis delete the key too. The tree refreshes and the tab shows an error that the key does not exist.

### When editing is not possible

- A non-UTF-8 value (binary) disables **Edit** and **Delete** on that row. For a String, **Edit** is disabled and a warning appears.
- A String or JSON over 1 MiB shows only the first 1 MiB and cannot be edited.
- If the value was changed or removed elsewhere after you opened it, you get an error like `no longer exists; refresh to see the current value`. Press **Refresh**.
- If the key was deleted, you get `Key "…" does not exist` (Not found).

## Query tab DB vs. sidebar DB

A Redis query tab (CLI) has its own DB, shown in the card header's DB chip (`db3`) and the input prompt (`db3>`).

- After `SELECT 3` succeeds in the tab, its later commands run in DB 3 (in pasted multiple lines, from the line after `SELECT`). Other tabs and the sidebar are not affected. You can also pick from the DB chip (`⌄`) list; it is disabled while a command runs.
- The sidebar's DB dropdown and a query tab's DB do not follow each other, and nothing tells you when they differ. To bring the sidebar to a query tab's DB, right-click the tab and choose **Reveal in sidebar**.
- New query tabs (`+`) and keys opened from the sidebar use the sidebar's DB. **Show command** on a key tab only copies, so if the key's DB differs from the CLI's DB, align them with `SELECT` before pasting.

## Finding keys from commands

Commands that handle keys in a query tab (`GET`, `SET`, `HSET`, `LPUSH`, `SADD`, `ZADD`, `XADD`, `EXPIRE`, `TTL`, `TYPE`, `DEL`, etc.) are reflected in the sidebar tree. Turn it on and off with the target button in the tool row (**Reveal keys from commands**). It is off by default, and the choice is kept.

- **When on**, if the viewed tab's DB is the sidebar's DB, the tree expands the folders down to the command's **first key**, selects it, and scrolls it into view. Switching the viewed key tab does the same. A key not in the loaded list (e.g. in a DB with more than 5000 keys) is inserted if it exists on the server.
- **Whether on or off**, a command run in the sidebar DB that creates a key (`SET`, `HSET`, etc.) adds it to the tree and raises the folder count; `DEL` and `UNLINK` remove it. `RENAME`, `MOVE`, and `FLUSHDB` reload the tree.
- With a search term active, new keys are not inserted. A command that removes a key by deleting its last element, such as `LPOP`, is not reflected right away; refresh.
- Regardless of the toggle, **Reveal in sidebar** always finds the key in the tree.

To type commands, see the Redis part (CLI) of [Running queries](03-query.md).
