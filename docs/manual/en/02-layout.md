# Screen layout

The DBique window consists of a sidebar on the left, a workspace in the middle (tabs, editor, results), and an AI panel on the right.

The window has no separate title bar: the top row (the sidebar's `Connections` row, the tab bar, and the AI panel header) doubles as one. Drag an empty spot of that row to move the window, and double-click it to maximize or restore. On Windows and Linux the right end of that row has **Minimize**, **Maximize** (**Restore** while maximized), and **Close** buttons (at the end of the AI panel header when the panel is open, at the end of the tab bar when it is closed). On macOS the system's window buttons are at the top left. Drag a window edge to resize it.

![The whole DBique window: connection tree on the left, query tab and result grid in the middle, AI panel on the right](../images/layout.png)

## Sidebar

On the left is the connection tree.

- The `Connections` row at the top starts with the DBique icon and has three buttons: **New connection** (`+`), **New folder**, and **Refresh** (refresh everything).
- Folders and connections appear as a tree. Each connection carries its engine logo (MySQL, PostgreSQL, SQLite, MongoDB, Redis), and hovering over it shows `host:port` (for SQLite, the path of its database file). The dot at the bottom right of a connection's logo shows its state: **green** means connected, **red** means the connection failed (the server stopped or the network dropped), and hovering adds `· Connected` / `· Connection failed`. Connected servers are checked every 30 seconds, and right away when an action fails. Using a red connection again reconnects, and it turns green once that works. DBique connects the first time you expand a connection or run a query on it, so there is no dot before that.
- A Production connection's row carries a soft red `PROD` tag ("Production protection" in [Getting started](01-start.md)).
- A connection's context menu connects and disconnects it yourself. With no dot it shows **Connect**, with a red dot **Reconnect**, and with any dot **Disconnect**. Disconnecting clears the dot and the error, collapses the connection, and stops its Redis monitor and subscriptions; a query that is running still finishes. Expanding the connection or running a query connects again.
- The path of the tab you are looking at (folders, connection, database, schema for PostgreSQL, table) is shown in bold, its deepest row with a gray background, and the other rows are dimmed. A dimmed row turns clear again when you hover over it. When you show another tab, the sidebar expands that tab's path and scrolls to its row. Rows you collapse yourself stay collapsed until you show another tab.
- Clicking a connection makes it the current connection and expands its database list. Clicking a database expands its list of tables (or collections) and moves the connection's query tab to that database. A tab opened from a table or collection keeps that table's database: while you look at one, the click only expands the tree. From another connection's tab, the click shows that connection's plain query tab, or opens a new one. A connection keeps one database expanded: expanding another one collapses the first, and expanding it again shows the rows you had open below it.
- The **Collapse all** button to the right of the search box collapses every folder, connection, and database and clears the search text, keeping the path of the tab you are looking at.
- Lists are loaded from the server only when you expand them. If loading fails, an error line appears below. **Refresh** reloads the lists while keeping the expanded state.
- Typing in the box above the tree (`Filter by name`) keeps only the folders, connections, databases, and tables/views/collections whose name contains the text (ignoring case), plus the rows leading to them, and highlights the matching letters. The rows above a match expand so it shows; when nothing matches, `No matches` appears. Only lists already loaded are searched, so the tables of a database you never expanded do not show up (expanding one while filtering loads and searches it). Redis keys are not filtered; use the key search of the [Redis key browser](05-redis.md).
  - Click, double-click, right-click menus, and dragging work as usual while filtering. A row you expand yourself while filtering shows everything below it unfiltered when nothing below it matches.
  - Clearing the text brings back the tree as it was expanded before filtering. `Ctrl+P` (default) jumps to the box, and `Esc` in the box clears the text and goes back to the tree. **Reveal in sidebar** in a tab's right-click menu clears the filter and shows its row.
- Hovering over a table, collection, or Redis key shows a ▶ button, which does the same as a double-click. Double-clicking a MySQL table or MongoDB collection opens a read-only default query and runs it immediately; double-clicking a Redis key opens a pinned key tab (a single click opens the key in the preview tab). See [Running queries](03-query.md) and [Redis key browser](05-redis.md) for details.
- A Redis connection shows a dedicated key browser instead of the usual tree. See [Redis key browser](05-redis.md).
- At the bottom left are the gear-shaped **Settings** button and the question-mark **Help** button (hover to see their names). **Settings** opens the [Settings](10-settings.md) screen; **Help** (or `F1`) opens this user manual. See [Shortcuts and tips](11-tips.md). When a new version has been downloaded, a green download-arrow **Update** button with a dot appears at the bottom right end (hover to see the version); clicking it updates and restarts. See Updates in [Getting started](01-start.md).

## Tab bar

Tabs stack at the top right of the sidebar, like in a browser. Tabs of all connections are in one row, and picking a tab switches to that connection.

| Tab type    | Shows                                                    | Contents                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| ----------- | -------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Query tab   | Engine logo, title                                       | The query editor and its results. A tab with no name is titled `Query` (`쿼리` in a Korean UI); more tabs are numbered `Query 2`, `Query 3`, across all connections (Redis tabs too). A tab opened by double-clicking a table or collection is numbered the same way. While query tabs are open on more than one connection, a dim connection name comes before the title (`dev-mysql · Query 2`). A Production connection's tab gets a small red dot on its engine logo (the tab itself does not turn red). |
| Key tab     | Type badge, key name                                     | Views and edits the value of one Redis key. The card header at the top shows the key's connection and `dbN`. A preview tab has an italic title.                                                                                                                                                                                                                                                                                                                                                              |
| Compare tab | `left ↔ right`                                           | The result of a MySQL schema comparison. See [MySQL tools](06-mysql-tools.md).                                                                                                                                                                                                                                                                                                                                                                                                                               |
| Panel tab   | Engine logo, panel name, DB (or connection name if none) | Screens opened from the right-click menu, such as server status, process list, indexes, and schema analysis. See "Panel tabs" below.                                                                                                                                                                                                                                                                                                                                                                         |

- **Closing a tab**: click the tab's `×` button, middle-click the tab, or press `Ctrl+W`. When you close the tab you are viewing, the tab to its right is shown, or the one to the left if there is none on the right. With no tabs at all, an empty screen with `No open tabs.` and a **New query tab** button appears. To close several tabs at once, see "Tab context menu" below.
- **New query tab**: the `+` button (**New query tab**) at the end of the tab bar opens one more query tab on the current connection. It is disabled when no connection is selected.
- When you click a connection and it already has tabs, you are taken to its most recently viewed query tab; otherwise a new one is opened.
- Each query tab keeps its own editor content, results, and current DB. They stay as they are while you look at other tabs. Results disappear when you quit the app. The editor content and DB can be carried over to the next launch with **Restore tabs on startup** in [Settings](10-settings.md) (see "Saving and restoring tabs" below).
- Opening the same table/collection or the same Redis key again takes you to the tab that is already open instead of creating a new one.
- **Preview tab**: opening a Redis key with a single click puts it in the preview tab (italic title), one per connection; opening another key the same way replaces the key in that tab. Pin it with a double-click, a double-click on the tab title, editing the value/TTL/name, or the **Keep open** button, and it becomes a normal tab. Opening a key that is already open in a pinned tab takes you to that tab.
- The DB of a Redis query tab moves independently of the sidebar's DB. A new query tab opens with the sidebar's DB. See "Query tab DB vs. sidebar DB" in [Redis key browser](05-redis.md).
- When there are many tabs, they shrink in width and then scroll horizontally. You can also scroll the row sideways with the mouse wheel.
- Deleting a connection also closes its tabs (including panel, key, and compare tabs).
- A tab shows only its name (the key, the panel, a name you gave it, or `Query` when it has no name). Only while query tabs of several connections are open does a connection name come before a query tab's name; when room runs out, the connection name shrinks first. For the query tab or key tab you are looking at, the connection and DB appear in the chips of the card header under the tab strip; for other tabs, hover to see them in a tooltip. When several tabs share a name (the same table in two DBs, the same Redis key in two DBs), a dim DB (or connection) is added next to each to tell them apart. Unnamed tabs have different numbers, so they get nothing added. The tab list (`⌄`) shows the connection and DB for every entry.

At the end of the tab bar (to the right of `+` and `▾`) is the **AI** button. It opens and closes the AI panel on the right (the panel has no close button of its own), and its open state is remembered. The Run button is not in the tab bar but in the header of the query editor card (see "Editor" below).

### Tab context menu

Right-clicking a tab opens a menu. The right-clicked tab does not become the active one (only **Reveal in sidebar** brings that tab into view). Items with no tab to close are dimmed. Item names are shown in the UI language.

| Item                              | Action                                                                                                                                                                              |
| --------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Close** (`Ctrl+W`)              | Closes that tab.                                                                                                                                                                    |
| **Close other tabs**              | Closes all tabs except that one.                                                                                                                                                    |
| **Close tabs to the right**       | Closes everything to the right of that tab.                                                                                                                                         |
| **Close tabs of connection-name** | Closes all tabs of that connection, including compare tabs that use that connection. Compare tabs do not have this item.                                                            |
| **Close all tabs**                | Closes every tab.                                                                                                                                                                   |
| **Pin tab** / **Unpin tab**       | Pins or unpins the tab.                                                                                                                                                             |
| **Reveal in sidebar**             | Brings that tab into view, then finds and expands its connection, database, and table/collection in the sidebar. For a Redis key tab it finds the key. Compare tabs do not have it. |

- **Pinned tabs**: they gather on the left, show only the engine logo (key tabs show the type badge), and have no `×` button. Pinning moves a tab to the right end of the pinned tabs; unpinning moves it to the left end of the normal tabs. **Close other tabs**, **Close tabs to the right**, **Close tabs of …**, and **Close all tabs** do not close pinned tabs. A pinned tab can still be closed with **Close**, `Ctrl+W`, or a middle-click. Pinning a preview key tab turns it into a normal (pinned-open) key tab.
- Items specific to the tab type follow below a separator.

| Tab type              | Items                                                                                                                                                                                                               |
| --------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Query tab             | **Rename…** (rename the tab; empty restores the default name), **Duplicate** (copies the editor content and DB into a new tab right next to it; results are not copied), **Copy query** (copies the editor content) |
| Panel tab             | **Refresh** (only appears when the panel supports refreshing)                                                                                                                                                       |
| Redis preview key tab | **Keep open** (makes it a pinned tab)                                                                                                                                                                               |
| Compare tab           | **Reload** (fetch again), **Swap sides** (swap left and right)                                                                                                                                                      |

If any tab you are about to close has unapplied changes (result edits, Table info edits), you are asked once, along the lines of `N tabs have unapplied changes. They will be lost.`, and the tabs close only after you confirm.

### Reopening closed tabs

`Ctrl+Shift+T` reopens the most recently closed tab. A query tab returns with its editor content, DB, title, and pinned state (without results); key tabs, panel tabs, and compare tabs are reopened as well. The last 20 are remembered (they are lost when you quit the app), and tabs whose connection has been deleted are skipped. If the key/panel/compare tab is already open, you are taken to that tab. `Ctrl+W` and `Ctrl+Shift+T` do not work while Settings or Help is open or a dialog is showing.

### All tabs list

The `▾` button (**All tabs**) at the end of the tab bar (next to `+`) opens a list of every open tab. Type part of a title, connection, or DB in the input at the top to filter the list. Move with `↑` `↓` and go to the tab with `Enter` or a click. The tab you are viewing is marked; close the list with `Esc` or by clicking outside. Use it to find tabs that no longer fit in the row.

### Saving and restoring tabs

When you close the window, the open tabs can be saved and reopened the next time. In Appearance in [Settings](10-settings.md), choose **Restore tabs on startup**: **Always**, **Ask** (the default), or **Never**.

- With **Ask**, closing the window while query tabs are open asks `Keep your tabs for next time?` once. **Never** means don't save from now on, **Not this time** means don't save just this once (tabs saved earlier are also removed), and **Always** means save from now on without asking. **Never** and **Always** are remembered in settings. Pressing `Esc` does not close the window. If there are no query tabs and only panel or key tabs, it does not ask and does not save.
- What is saved: query tabs (connection, DB, title, editor content, pinned state, order, the tab you were viewing), panel tabs, Redis key tabs, and schema compare tabs. Results and unapplied edits are not saved.
- On the next launch, once the connection list has been read, the saved tabs open in the same order, skipping tabs whose connection was deleted. Queries are not run.
- Tab data goes into this computer's app storage (the WebView's localStorage). The editor content is stored as is, so be aware that if you wrote something like a password in a query, it stays too (connection passwords and the AI key are separate from tabs and live only in the OS keyring). Only up to 100,000 characters per tab and 1,000,000 in total are saved; anything beyond that is cut off.

## Editor

The upper part of a query tab is the query editor. You type SQL for MySQL, JSON for MongoDB, and plain text mode for Redis. How to write queries is described in [Running queries](03-query.md).

The editor sits in a rounded card, and one header row on the card holds:

- On the left: the **connection chip** (engine icon and connection name), the **database chip**, and the connection badges (`PROD`, `RO`, `SSH`). Hovering over the connection chip shows the engine and `host:port` (for SQLite, the database file's path).
- On the right: the icon buttons **Run all**, **Explain**, **Continue on errors**, and **History**, and at the very end the **Run** button (a play icon and the word). Hover over an icon to see its name and shortcut. While a query runs, the **Run** spot becomes a red **Stop**.
- The **database chip** (MySQL, PostgreSQL, MongoDB, Redis) is a button with a `⌄`. Click it to open the connection's list of databases (for Redis the same list as the sidebar's DB picker, like `db0 (12)`); picking one changes the tab's default database. The current one has a check. Names written without a database are looked up there, and results already shown stay as they are. The chip is disabled while a query or command runs. A SQLite chip only shows the file name and cannot be clicked.
- A Redis tab (CLI) uses the same header but has no **Run** button; it has a **Clear** icon instead. `Running…` appears before the icons only while a command runs.
- A Redis key tab uses the same header at its top too (the connection chip and the `dbN` chip), with the delete, refresh, show command, reveal in sidebar, and keep open icons on its right. A key lives in one DB, so this DB chip cannot be picked.

## Results area

Below the editor is the results area. MySQL and Redis show a table (grid), and MongoDB shows a document view. Before anything runs you see the hint `Press Ctrl+Enter to run the query, or the selected part of it.` How to read results is described in [Viewing results](04-results.md).

## Run status

There is no status bar at the bottom of the screen. The run status appears at the right end of the toolbar above the results (for a Redis tab, `Running…` in the card header).

| Situation                | Shows                                                                |
| ------------------------ | -------------------------------------------------------------------- |
| Running                  | `Running…`                                                           |
| Failed                   | `Failed` (details are in the error box in the results area)          |
| Stopped                  | `Cancelled`                                                          |
| Query succeeded          | `N rows` (or `1 row`), and the elapsed time `N ms`                   |
| Change succeeded         | `N affected`, and the elapsed time                                   |
| Transaction undone       | `Transaction rolled back`                                            |
| Result can be edited     | `Editable` or `Read-only`                                            |
| Log tab                  | The number of statements, the number that failed, and the total time |
| Result exceeds 1000 rows | A yellow warning `Truncated: only the first N rows are shown`        |

The engine and `host:port` are in the tooltip of the connection chip in the editor card header (for SQLite, the database file's path).

## AI panel

You chat with the AI in the right-hand panel. It is tied to the connection of the tab you are viewing. Details are in [AI assistant](09-ai.md).

## Resizing panels

Drag the borders in three places to change sizes.

- Between the sidebar and the workspace (sidebar width)
- Between the editor and the results area (results height)
- Between the workspace and the AI panel (AI panel width)

| Action                   | How                                                   |
| ------------------------ | ----------------------------------------------------- |
| Change the size          | Drag the border. There are minimum and maximum sizes. |
| Restore the default size | Double-click the border.                              |
| Adjust with the keyboard | Focus the border and press the arrow keys.            |

Sizes are remembered and kept the next time you launch. Font sizes are changed in [Settings](10-settings.md).

## Right-click menus

Right-clicking an item in the sidebar tree opens DBique's own menu. The menu opens at the cursor and never goes off screen. Choose with the arrow keys and `Enter`; close with `Esc` or by clicking outside. If the menu is taller than the screen, it scrolls.

![Right-click menu of a MySQL table with a submenu](../images/tree-menu-mysql.png)

Common items come first, followed below a separator by **engine-specific items** (different for MySQL, MongoDB, and Redis; SQLite and PostgreSQL have only the common items).

| Target                                  | Common items                                                                                                  | Engine-specific items                                                                                                                                                              |
| --------------------------------------- | ------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Empty area (below the items)            | **New connection**, **New folder** (at the top level)                                                         | None                                                                                                                                                                               |
| Folder                                  | **New connection**, **New folder**, **Rename**, **Delete**                                                    | None                                                                                                                                                                               |
| Connection                              | **New query tab**, **Connect**/**Reconnect**/**Disconnect**, **Edit**, **Duplicate**, **Delete**, **Refresh** | Server status panel, create database                                                                                                                                               |
| Database                                | **New query tab**, **Refresh**                                                                                | MySQL: **Dump…**, **Restore…**, **Compare schema…**, **Database info**, **Drop database…**, etc. / MongoDB: **Create collection…**, **Database stats**, **Export database…**, etc. |
| Schema (PostgreSQL)                     | **Refresh**                                                                                                   | None                                                                                                                                                                               |
| Table, collection, Redis key            | **Open in tab**, **Copy name**                                                                                | Varies by engine                                                                                                                                                                   |
| Redis DB selector row, Redis key folder | None                                                                                                          | Redis-only items                                                                                                                                                                   |

- **New query tab**: opens a new query tab on that connection (or on that database, if you right-clicked a database).
- **Open in tab**: the same as a double-click. Tables/collections run the default query, and Redis keys open a key tab.
- **Copy name**: copies the name to the clipboard.
- Engine-specific items are described in [MySQL tools](06-mysql-tools.md), [MongoDB tools](07-mongodb-tools.md), and [Redis tools](08-redis-tools.md).

### Submenus

An item with `›` on its right is a submenu (for example **Generate** ›, **Export** ›, **Copy** ›).

- Hovering, or pressing `Enter` or `→`, opens it to the side. At the right edge of the screen it opens to the left.
- `←` goes back one level, and `Esc` closes the menu.
- Submenus can go one level deeper (for example **Copy** › **Row as** › **CSV**).
- Dimmed items cannot be used right now. Sometimes the label says why.
- Dangerous items such as delete are shown in red.

### Right-click menus in the results area

- Cells and column headers of a **MySQL result grid**: copy formats, filter by value, follow a foreign key, copy SQL statements, and so on ([MySQL tools](06-mysql-tools.md))
- Documents and fields of a **MongoDB result**: copy, filter and sort by field, generate queries ([MongoDB tools](07-mongodb-tools.md))
- Table rows of a **Redis key tab**: copy, edit, delete, command templates ([Redis tools](08-redis-tools.md))

**Write queries generated by a menu (`INSERT`, `UPDATE`, `DELETE`, etc.) are only placed in a new editor tab and are not run.** Only read-only lookups built by the app (filter by value, follow a foreign key) run immediately in the new tab.

Text input fields and the query editor keep their own default menus (copy, paste, and so on).

## Panel tabs

Screens such as server status, process list, and collection info open as **panel tabs**, not query tabs. Choose the item from the right-click menu (for example **Server info**, **Process list**, **Collection info**).

- The tab shows the engine logo, the panel name, and the database (or the connection name if there is none).
- Opening the same panel of the same connection again takes you to the tab that is already open instead of creating a new one. For panels with several targets, such as table info, one tab opens per target.
- While you look at another tab, the panel's content stays as is, but **auto-refresh and live streams (Pub/Sub, Monitor) pause.** This avoids putting needless load on the server. Auto-refresh exists only on monitoring panels (MySQL Server info and Process list, MongoDB Server status and Current operations, Redis Server info and Clients), and the interval is chosen from 10 s / 30 s / 1 min. Server info and Server status (MySQL, MongoDB) have it on by default; the others have it off.
- Close a tab with the `×` button or a middle-click.

| Engine  | Panels                                                                                                  |
| ------- | ------------------------------------------------------------------------------------------------------- |
| MySQL   | **Server info**, **Process list**, **Users & grants**, **Database info**, **Table info**                |
| MongoDB | **Server status**, **Current operations**, **Users and roles**, **Database stats**, **Collection info** |
| Redis   | **Server info**, **Slow log**, **Clients**, **Pub/Sub**, **Monitor**                                    |
