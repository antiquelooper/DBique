# Screen layout

A sidebar on the left, a workspace in the middle (tabs, editor, results), and an AI panel on the right.

There is no title bar: the top row (the sidebar's `Connections` row, the tab bar, and the AI panel header) acts as one. Drag an empty spot to move the window; double-click to maximize or restore. On Windows and Linux the right end of that row has **Minimize**, **Maximize** (**Restore** while maximized), and **Close** buttons. On macOS the system's window buttons are at the top left. Drag a window edge to resize.

![The whole DBique window: connection tree on the left, query tab and result grid in the middle, AI panel on the right](../images/layout.png)

## Sidebar

- Buttons in the `Connections` row: **New connection** (`+`), **New folder**, **Refresh** (everything).
- Connections carry an engine logo; hover for `host:port` (SQLite: file path). The dot at the logo's bottom right is the state: **green** is connected, **red** is failed (server stopped or network dropped). Connected servers are checked every 30 seconds, and right away when an action fails. Using a red connection reconnects. DBique connects when you first expand a connection or run a query, so there is no dot before that.
- Production connections carry a `PROD` tag ("Production protection" in [Getting started](01-start.md)).
- A connection's context menu: **Connect** with no dot, **Reconnect** with red, **Disconnect** with a dot. Disconnecting collapses the connection and stops its Redis monitor and subscriptions; a running query still finishes. Expanding or running a query connects again.
- The path of the tab you are viewing (folders, connection, database, schema, table) is bold and other rows are dimmed. Showing another tab expands its path and scrolls to it. Rows you collapse yourself stay collapsed until you show another tab.
- Clicking a connection makes it current and expands its databases. Clicking a database expands its tables (collections) and moves the connection's query tab to that database. A tab opened from a table or collection keeps that table's database. Only one database per connection stays expanded; expanding another collapses the first.
- **Collapse all** (right of the search box) collapses everything and clears the search text.
- Lists load from the server only when expanded; a failure shows an error line. **Refresh** reloads while keeping the expanded state.
- The search box (`Filter by name`) keeps only folders, connections, databases, and tables/views/collections whose name contains the text (case-insensitive), plus the rows above them. Only lists already loaded are searched, so tables of a never-expanded database do not show. Redis keys are not filtered; use the key search in the [Redis key browser](05-redis.md).
  - Click, double-click, right-click menus, and dragging work as usual while filtering.
  - `Ctrl+P` (default) jumps to the box; `Esc` in the box clears it and returns to the tree. **Reveal in sidebar** in a tab's menu clears the filter and shows its row.
- The ▶ button on a table, collection, or Redis key does the same as a double-click. A MySQL table or MongoDB collection opens a read-only default query and runs it; a Redis key opens a pinned key tab (a single click opens the preview tab). See [Running queries](03-query.md) and [Redis key browser](05-redis.md).
- A Redis connection shows a key browser instead of the usual tree. See [Redis key browser](05-redis.md).
- At the bottom left are **Settings** ([Settings](10-settings.md)) and **Help** (`F1`). See [Shortcuts and tips](11-tips.md). When a new version is out, an **Update** button appears at the bottom right. Click it to download; once downloaded it turns into a **Restart** icon that updates and restarts. See Updates in [Getting started](01-start.md).

## Tab bar

Tabs stack like in a browser, with all connections' tabs in one row. Picking a tab switches to its connection.

| Tab type    | Shows                                            | Contents                                                                                                                                                                                                                                                                                                |
| ----------- | ------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Query tab   | Engine logo, title                               | The query editor and its results. Unnamed tabs are numbered `Query 2`, `Query 3`, across all connections. While query tabs are open on more than one connection, the connection name precedes the title (`dev-mysql · Query 2`). A Production connection's tab gets a small red dot on its engine logo. |
| Key tab     | Type badge, key name                             | One Redis key's value. A preview tab has an italic title.                                                                                                                                                                                                                                               |
| Compare tab | `left ↔ right`                                   | A MySQL or SQLite schema comparison. See [MySQL tools](06-mysql-tools.md) and [SQLite](12-sqlite.md#schema-compare-and-sync).                                                                                                                                                                           |
| Panel tab   | Engine logo, panel name, DB (or connection name) | Screens such as server status and process list. See "Panel tabs" below.                                                                                                                                                                                                                                 |

- **Closing a tab**: its `×`, a middle-click, or `Ctrl+W`. Closing the viewed tab shows the one to its right, or to its left if none. With no tabs, `No open tabs.` and a **New query tab** button appear.
- **New query tab**: the `+` button at the end of the tab bar opens a query tab on the current connection. It is disabled when no connection is selected.
- Clicking a connection that already has tabs goes to its most recently viewed query tab; otherwise it opens a new one.
- Each query tab keeps its own editor content, results, and current DB. Results disappear when you quit; the rest can carry over with **Restore tabs on startup** (see "Saving and restoring tabs").
- The same table/collection or Redis key opens in the tab already open.
- **Preview tab**: a single click on a Redis key opens it in the connection's one preview tab; opening another key the same way replaces it. A double-click, a double-click on the tab title, editing the value/TTL/name, or **Keep open** makes it a normal tab.
- A Redis query tab's DB moves independently of the sidebar's DB; a new query tab opens with the sidebar's DB. See "Query tab DB vs. sidebar DB" in [Redis key browser](05-redis.md).
- Deleting a connection closes its tabs.
- Connection and DB show in the card header chips for the viewed tab, and in a tooltip for other tabs. Tabs sharing a name get a dim DB (or connection) next to it.

The **AI** button at the end of the tab bar opens and closes the AI panel (it has no close button) and remembers the state. The Run button is in the query editor card's header (see "Editor").

### Tab context menu

The right-clicked tab does not become active (only **Reveal in sidebar** brings it into view). Items with no tab to close are dimmed.

| Item                              | Action                                                                                                                                            |
| --------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Close** (`Ctrl+W`)              | Closes that tab.                                                                                                                                  |
| **Close other tabs**              | Closes all but that tab.                                                                                                                          |
| **Close tabs to the right**       | Closes everything to its right.                                                                                                                   |
| **Close tabs of connection-name** | Closes all tabs of that connection, including compare tabs that use it. Not on compare tabs.                                                      |
| **Close all tabs**                | Closes every tab.                                                                                                                                 |
| **Pin tab** / **Unpin tab**       | Pins or unpins the tab.                                                                                                                           |
| **Reveal in sidebar**             | Brings the tab into view and expands its connection, database, and table/collection (Redis key tab: the key) in the sidebar. Not on compare tabs. |

- **Pinned tabs** gather on the left, show only the engine logo (key tabs: type badge), and have no `×`. Pinning moves a tab to the right end of the pinned tabs; unpinning, to the left end of the normal tabs. **Close other tabs**, **Close tabs to the right**, **Close tabs of …**, and **Close all tabs** skip pinned tabs; **Close**, `Ctrl+W`, and a middle-click close them. Pinning a preview key tab makes it a normal key tab.
- Tab-type items follow below a separator.

| Tab type              | Items                                                                                                                                                                                |
| --------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Query tab             | **Rename…** (empty restores the default name), **Duplicate** (copies editor content and DB into a new tab right next to it; results are not copied), **Copy query** (editor content) |
| Panel tab             | **Refresh** (only if the panel supports it)                                                                                                                                          |
| Redis preview key tab | **Keep open** (makes it a pinned tab)                                                                                                                                                |
| Compare tab           | **Reload**, **Swap sides**                                                                                                                                                           |

If any tab you are closing has unapplied changes (result edits, Table info edits), you are asked once (`N tabs have unapplied changes. They will be lost.`) and the tabs close only after you confirm.

### Reopening closed tabs

`Ctrl+Shift+T` reopens the last closed tab. A query tab returns with its editor content, DB, title, and pinned state (no results); key, panel, and compare tabs reopen too. The last 20 are remembered (lost when you quit); tabs whose connection was deleted are skipped. `Ctrl+W` and `Ctrl+Shift+T` do not work while Settings, Help, or a dialog is open.

### All tabs list

The `▾` button (**All tabs**) at the end of the tab bar lists every open tab. Filter by part of a title, connection, or DB; move with `↑` `↓` and go with `Enter`.

### Saving and restoring tabs

Under Appearance in [Settings](10-settings.md), set **Restore tabs on startup** to **Always**, **Ask** (default), or **Never** to reopen the tabs saved when you closed the window.

- With **Ask**, closing the window with query tabs open asks `Keep your tabs for next time?`. **Never** and **Always** are remembered in settings. **Not this time** skips saving just once and also removes tabs saved earlier. `Esc` does not close the window. With no query tab, it neither asks nor saves.
- Saved: query tabs (connection, DB, title, editor content, pinned state, order, the viewed tab), panel tabs, Redis key tabs, and schema compare tabs. Results and unapplied edits are not saved. Restoring does not run queries and skips tabs whose connection was deleted.
- Editor content is stored as is in this computer's WebView localStorage, so anything like a password you typed in a query stays too (connection passwords and the AI key live only in the OS keyring). Only 100,000 characters per tab and 1,000,000 in total are saved; the rest is cut off.

## Editor

The upper part of a query tab. You type SQL for MySQL, JSON for MongoDB, and plain text for Redis. See [Running queries](03-query.md).

The card header holds:

- Left: the **connection chip** (engine icon, connection name), the **database chip**, and connection badges (`PROD`, `RO`, `SSH`). Hover the connection chip for the engine and `host:port` (SQLite: file path).
- The **database chip** opens the connection's database list (Redis: the sidebar's list); picking one changes the tab's default database. Results already shown stay. It is disabled while a query runs. A SQLite chip only shows the file name.
- Right: the icon buttons **Run all**, **Explain**, **Continue on errors**, **History**, and at the end the **Run** button. While a query runs, **Run** becomes a red **Stop**.
- A Redis tab (CLI) has a **Clear** icon instead of **Run**.
- A Redis key tab has the same header (connection chip, a `dbN` chip you cannot pick) with delete, refresh, show command, reveal in sidebar, and keep open icons.

## Results area

Below the editor. MySQL and Redis show a table, MongoDB a document view. See [Viewing results](04-results.md).

## Run status

There is no status bar. Run status is at the right end of the toolbar above the results (Redis tab: `Running…` in the card header).

| Situation                | Shows                                                       |
| ------------------------ | ----------------------------------------------------------- |
| Running                  | `Running…`                                                  |
| Failed                   | `Failed` (details in the error box in the results area)     |
| Stopped                  | `Cancelled`                                                 |
| Query succeeded          | `N rows` (or `1 row`), elapsed time `N ms`                  |
| Change succeeded         | `N affected`, elapsed time                                  |
| Transaction undone       | `Transaction rolled back`                                   |
| Result can be edited     | `Editable` or `Read-only`                                   |
| Log tab                  | Statement count, failure count, total time                  |
| Result exceeds 1000 rows | Yellow warning `Truncated: only the first N rows are shown` |

## AI panel

Chat with the AI, tied to the connection of the tab you are viewing. See [AI assistant](09-ai.md).

## Resizing panels

Drag the three borders to resize: sidebar width, results height, and AI panel width. Double-click a border to restore the default; focus it and use the arrow keys to adjust. Sizes are remembered. Font sizes are in [Settings](10-settings.md).

## Right-click menus

Right-clicking a sidebar tree item opens DBique's own menu at the cursor. Choose with the arrow keys and `Enter`; close with `Esc` or by clicking outside.

![Right-click menu of a MySQL table with a submenu](../images/tree-menu-mysql.png)

Common items come first, then below a separator the **engine-specific items**.

| Target                                  | Common items                                                                                                  | Engine-specific items                                                                                                                                                                                                                                                                                                                                                                                                |
| --------------------------------------- | ------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Empty area                              | **New connection**, **New folder** (at the top level)                                                         | None                                                                                                                                                                                                                                                                                                                                                                                                                 |
| Folder                                  | **New connection**, **New folder**, **Rename**, **Delete**                                                    | None                                                                                                                                                                                                                                                                                                                                                                                                                 |
| Connection                              | **New query tab**, **Connect**/**Reconnect**/**Disconnect**, **Edit**, **Duplicate**, **Delete**, **Refresh** | Server status panel, create database, PostgreSQL **Roles**, etc. (none for SQLite)                                                                                                                                                                                                                                                                                                                                   |
| Database                                | **New query tab**, **Refresh**                                                                                | MySQL: **Dump…**, **Restore…**, **Compare schema…**, **Database info**, **Drop database…**, etc. / PostgreSQL: **Dump…**, **Restore…**, **Notifications**, **Extensions** / SQLite: **Dump…**, **Restore…**, **Compare with…**, **Database info**, **Create table…**, **Integrity check**, **Vacuum…**, **Optimize…**, **Backup…** / MongoDB: **Create collection…**, **Database stats**, **Export database…**, etc. |
| Schema (PostgreSQL)                     | **Refresh**                                                                                                   | **Compare with…**                                                                                                                                                                                                                                                                                                                                                                                                    |
| Table, collection, Redis key            | **Open in tab**, **Copy name**                                                                                | Varies by engine                                                                                                                                                                                                                                                                                                                                                                                                     |
| Redis DB selector row, Redis key folder | None                                                                                                          | Redis-only items                                                                                                                                                                                                                                                                                                                                                                                                     |

- **New query tab**: opens on that connection (or on that database, if you right-clicked one). **Open in tab** is the same as a double-click.
- Engine-specific items are in [MySQL tools](06-mysql-tools.md), [MongoDB tools](07-mongodb-tools.md), [Redis tools](08-redis-tools.md), [PostgreSQL](13-postgres.md#menus-at-a-glance), and [SQLite](12-sqlite.md#sidebar).

### Submenus

An item with `›` is a submenu (for example **Generate** ›, **Copy** › **Row as** › **CSV**). Hover, or press `Enter` or `→`, to open it; `←` goes back one level and `Esc` closes the menu. Dimmed items cannot be used now (the label sometimes says why); dangerous items such as delete are red.

### Right-click menus in the results area

- Cells and column headers of a **MySQL, PostgreSQL, or SQLite result grid**: copy formats, filter by value, follow a foreign key, copy SQL statements, and so on ([MySQL tools](06-mysql-tools.md))
- Documents and fields of a **MongoDB result**: copy, filter and sort by field, generate queries ([MongoDB tools](07-mongodb-tools.md))
- Table rows of a **Redis key tab**: copy, edit, delete, command templates ([Redis tools](08-redis-tools.md))

**Write queries generated by a menu (`INSERT`, `UPDATE`, `DELETE`, etc.) are only placed in a new editor tab and are not run.** Only read-only lookups (filter by value, follow a foreign key) run immediately in the new tab.

Text inputs and the query editor keep their own default menus.

## Panel tabs

Screens such as server status, process list, and collection info open as **panel tabs**, not query tabs, when you pick them from the right-click menu (for example **Server info**, **Process list**, **Collection info**).

- Opening the same panel of the same connection again goes to the open tab. Panels with several targets, such as table info, open one tab per target.
- While you look at another tab, the content stays but **auto-refresh and live streams (Pub/Sub, Monitor) pause.** Auto-refresh exists only on monitoring panels (MySQL Server info and Process list, MongoDB Server status and Current operations, Redis Server info and Clients); the interval is 10 s / 30 s / 1 min. It is on by default for Server info and Server status (MySQL, MongoDB) and off for the rest.

| Engine  | Panels                                                                                                  |
| ------- | ------------------------------------------------------------------------------------------------------- |
| MySQL   | **Server info**, **Process list**, **Users & grants**, **Database info**, **Table info**                |
| MongoDB | **Server status**, **Current operations**, **Users and roles**, **Database stats**, **Collection info** |
| Redis   | **Server info**, **Slow log**, **Clients**, **Pub/Sub**, **Monitor**                                    |
