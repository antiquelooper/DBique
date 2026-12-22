# Shortcuts and tips

## Shortcuts and mouse actions

Keys marked `(default)` can be changed in **Settings → Keyboard**; for the rules see "Keyboard section" in [Settings](10-settings.md). When you change one, the keys in this table and in tooltips change too.

| Action                                        | Where                                             | How                                                                                                      |
| --------------------------------------------- | ------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| Run a query                                   | Query editor                                      | `Ctrl+Enter` (default; only the selected part if there is a selection)                                   |
| Run all statements                            | Query editor (MySQL, PostgreSQL, SQLite, MongoDB) | `Ctrl+Shift+Enter` (default)                                                                             |
| Explain the statement to run                  | Query editor (MySQL, PostgreSQL, SQLite)          | `Ctrl+Shift+E` (default)                                                                                 |
| Stop a running query                          | Query tab (MySQL, PostgreSQL, SQLite, MongoDB)    | `Ctrl+.` (default)                                                                                       |
| Open/close query history                      | Query tab                                         | `Ctrl+H` (default, [Running queries](03-query.md))                                                       |
| Undo an AI query put into the editor          | Query editor                                      | `Ctrl+Z`                                                                                                 |
| Send a message to the AI / new line           | AI panel input box                                | `Enter` / `Shift+Enter`                                                                                  |
| Copy a cell                                   | Result grid                                       | Select the cell and press `Ctrl+C`                                                                       |
| Search in results                             | Result grid, Mongo document view                  | `Ctrl+F` (default)                                                                                       |
| View a cell's whole value                     | Result grid                                       | Double-click the cell                                                                                    |
| Edit a result value / mark a row for deletion | Result grid, Mongo document view                  | Double-click a cell / `Delete` ([Viewing results](04-results.md))                                        |
| Add a row to a result                         | Result grid (MySQL, PostgreSQL, SQLite)           | **Add row** in the toolbar ([Viewing results](04-results.md))                                            |
| Review and apply edits                        | Result grid, Mongo document view                  | `Ctrl+S` (default)                                                                                       |
| Close a tab                                   | Tab bar                                           | The tab's `×`, a middle-click, `Ctrl+W` (default)                                                        |
| Reopen a closed tab                           | Workspace                                         | `Ctrl+Shift+T` (default)                                                                                 |
| Tidy up tabs (close others, pin, etc.)        | Tab bar                                           | Right-click a tab ([Screen layout](02-layout.md))                                                        |
| List of all tabs, find a tab                  | End of the tab bar                                | The `▾` button                                                                                           |
| Open a table, collection, or Redis key        | Sidebar                                           | Double-click (or the ▶ button, or right-click → **Open in tab**)                                         |
| Filter the connection tree                    | Sidebar                                           | `Ctrl+P` (default) to the box, `Esc` to clear it and go back to the tree ([Screen layout](02-layout.md)) |
| Run / clear a key search                      | Redis key search box, a key tab's row search box  | `Enter` / `Esc`                                                                                          |
| Apply a name or TTL immediately               | Top row of a key tab                              | `Enter` in the box                                                                                       |
| Choose from / close a right-click menu        | Menu                                              | Arrow keys and `Enter` / `Esc`                                                                           |
| Resize panels / restore the default size      | Borders                                           | Drag, or focus and use the arrow keys / double-click                                                     |
| Close a dialog or the Settings screen         | Dialog, Settings screen                           | `Esc`                                                                                                    |
| Open the user manual                          | Anywhere                                          | `F1` (default) or the question-mark **Help** button at the bottom of the sidebar                         |
| Close the user manual                         | User manual screen                                | The **Back** button or `Esc`                                                                             |
| Search the user manual                        | User manual screen                                | `Ctrl+K` or the search box at the top right; `↑`/`↓` to pick, `Enter` to open, `Esc` to close            |
| Run a line / new line in the Redis CLI        | Redis tab input line                              | `Enter` / `Shift+Enter` (default, [Redis](05-redis.md))                                                  |
| Previous / next command in the Redis CLI      | Redis tab input line                              | `↑` / `↓` (default)                                                                                      |
| Search command history in the Redis CLI       | Redis tab input line                              | `Ctrl+R` (default)                                                                                       |
| Autocomplete / clear screen in the Redis CLI  | Redis tab input line                              | `Tab` / `Ctrl+L` (default)                                                                               |

## Handy tips

- Write several queries, **select just the part you want**, and run it with `Ctrl+Enter`. Each query tab keeps its own content, so split tabs by purpose.
- Grouping connections into folders (for example development, production) reduces the chance of running something on production by mistake. See [Getting started](01-start.md).
- For production databases, use an account that only has read permission.
- For large tables, add `LIMIT` and conditions. Results are cut off at 1000 rows.
- Before changing MySQL data, back up the database with **Dump…** (right-click it). See [MySQL tools](06-mysql-tools.md).
- Font sizes and shortcuts are changed in **Settings**. See [Settings](10-settings.md).
- In Redis, keys separated by `:` (`cache:item:1`) appear grouped into folders. Narrow with a glob such as `cache:*` in the search box. See [Redis key browser](05-redis.md).
- When asking the AI, write the table names and the result you want concretely. See [AI assistant](09-ai.md).
- **Right-click** result grids, documents, tables, and keys for tools such as copy formats, filter by value, follow a foreign key, and generate query templates. See [MySQL tools](06-mysql-tools.md), [MongoDB tools](07-mongodb-tools.md), and [Redis tools](08-redis-tools.md).

## The Help screen

You can also read this manual inside the app.

![The Help screen: tabs and the search box along the top, the tab's pages and the current page's sections on the left, the selected page in the middle, its outline on the right](../images/help-en.png)

- **Open**: the **Help** button at the bottom of the sidebar, or `F1`.
- The top tabs **Getting started**, **MySQL**, **MongoDB**, **Redis**, **AI**, and **Reference** go to their first page. **Previous** and **Next** at the end of a page go through the whole manual in tab order.
- The left side lists the tab's pages and the current page's sections; when the window is wide, **the page's outline** appears on the right. Click a name to jump to it.
- **Search**: `Ctrl+K` or the **Search the manual** box. It finds sections of the manual in the current language that contain all your words, grouped by tab (case ignored, title matches first, up to 50). Use `↑`/`↓` and `Enter` to go; `Esc` closes only the search box.
- The manual follows the UI language (**Settings → Appearance → Language**).
- **Close**: the **Back** button or `Esc`. Your tabs and results stay as they are.

## Security summary

- **Passwords and API keys are stored only in the operating system keyring.** They are not left in settings files, logs, or error messages.
- **Queries the AI writes are not run automatically.** Only what you put into the editor and run yourself, or approve on a Run card, runs, once per card.
- **Only schema information (names and types) is sent to the AI.** Row values reach it only as the result of a query you approved on a Run card, truncated to at most 50 rows, 200 characters per cell, and 8000 characters in total.
- Logging in to an AI agent is done by each tool; DBique does not read, store, or pass on login tokens. The schema lookup tool attached to agents is read-only and returns only metadata.
- **Tools that delete data go through confirmation.** Deleting a database, table, collection, Redis DB (`Flush db…`), or key pattern (`Delete by pattern…`) turns on the confirm button only when you type the target name exactly. Write queries that menus generate, such as `INSERT`/`UPDATE`/`DELETE`, are only put into the editor and not run. See [MySQL tools](06-mysql-tools.md), [MongoDB tools](07-mongodb-tools.md), and [Redis tools](08-redis-tools.md).
- The web view does not access databases, files, or the network directly; all work goes through the app's core.
- Saved files are written to a temporary file and then swapped in, so they are not corrupted if the app shuts down midway.
- **Query history stays only in this computer's settings folder.** Values written in statements are recorded as they are, so Production connections are not recorded by default. You can turn it off per connection and clear it with **Clear history**. See [Running queries](03-query.md).

## Troubleshooting

### I cannot connect

If `Connection error` appears, check in order:

1. **Host and Port**. The port may not be the engine default (MySQL 3306, MongoDB 27017, Redis 6379).
2. That the server is running and reachable from this computer. Check firewalls, VPNs, and Docker port mappings too.
3. **Username and Password**. Leaving Password empty in the edit dialog keeps the stored password, so if it changed, enter it again.
4. That **Use TLS** matches the server. It fails if the server requires TLS and it is off, or it is on for a server without TLS. For a certificate error (for example `UnknownIssuer`), choose the CA file that signed the server certificate in **CA certificate**.
5. For a `mongodb+srv://` cluster, that **SRV record (mongodb+srv)** is on and Host holds only the host name.
6. `Timed out connecting to MySQL` means no response within 10 seconds. Check the address, port, and network.

### Input-related errors (Invalid input)

| Message                                                                   | Fix                                                                                                                                                                                                 |
| ------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `Port is required`                                                        | Enter a port (not needed for SRV).                                                                                                                                                                  |
| `Redis database must be a non-negative number`                            | Enter only the Redis DB number (0, 1, 2…) in the connection's Database.                                                                                                                             |
| `Select a database to run the MongoDB command on`                         | Choose a MongoDB database in the sidebar or set the connection's Database.                                                                                                                          |
| `line 3, column 9: …`                                                     | The MongoDB query could not be read. Check the line and column the message points to. Variables, functions, arithmetic, and unsupported methods cannot be used. See [Running queries](03-query.md). |
| `unexpected … after the end of the statement; separate statements with …` | Put a `;` or a blank line between MongoDB statements.                                                                                                                                               |
| `a command needs a name, e.g. {find: "users"}`                            | Write a document whose first key is the command name.                                                                                                                                               |
| `Enter a Redis command`                                                   | The editor is empty.                                                                                                                                                                                |
| `Unterminated double quote`, `Unterminated single quote`                  | Close the quote in the Redis command.                                                                                                                                                               |
| `Folder is not empty; move or delete its items first`                     | Move or delete the connections and folders inside the folder first.                                                                                                                                 |
| `A folder cannot be moved into itself or one of its subfolders`           | Choose a different parent folder.                                                                                                                                                                   |
| `Base URL must start with http:// or https://`                            | Fix the Base URL in the AI settings.                                                                                                                                                                |
| `"…" already exists`, `A key named "…" already exists`                    | In Redis, the name already exists. Use a different name.                                                                                                                                            |
| `Whole seconds, or -1 for no expiry`                                      | TTL accepts only a whole number of seconds or `-1`.                                                                                                                                                 |
| `Fields must be a JSON object, like {"item": "W-001"}`                    | Write the Stream entry's Fields as a JSON object.                                                                                                                                                   |

### A keyring error appears

An `Error` starting with `keyring: …` means the operating system's secure storage (Credential Manager on Windows) could not be used.

- Check that the credential store works and your user account has access.
- If saving never works, save without a password or change the server-side settings. DBique does not store passwords in the settings file instead.

### The results look strange

- MySQL and MongoDB results come one page at a time (100 rows by default). Use the page bar under the result; in MySQL, press **Count** to count all rows. Statements that cannot be paged, such as `SHOW` or `EXPLAIN`, stop at 1000 rows (`Truncated`).
- In the MongoDB document view, `of ~N` is the estimated size of an unfiltered collection, and `of N+` means the count did not finish within 5 seconds.
- If you ran several statements and see one result, you used `Ctrl+Enter` (the statement at the caret). To run them all, use `Ctrl+Shift+Enter` (Run all): each result gets a tab and the **Log** tab lists every statement.
- If the Redis key list stops at 5000, narrow it with search.
- If the edit buttons are disabled in a Redis key tab, the value is non-UTF-8 or over 1 MiB. See [Redis key browser](05-redis.md).

### The AI does not answer

See "Common AI errors" in [AI assistant](09-ai.md). The usual causes are not being logged in to the agent (`The AI agent requires sign-in…`) or `npx`/`omp` not being installed. Check with **Test** in Settings first.

### The app does not start and shows an error that the settings file is corrupt

If `connections.json` is broken or in a newer format than this version, DBique does not overwrite it and stops starting. Repair the file named in the error, or use a newer version of DBique.
