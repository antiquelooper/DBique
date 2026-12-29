# Settings

Change the look (Appearance), shortcuts (Keyboard), and the AI, and check the version and updates in About.

## Opening and closing the Settings screen

- **Open**: the gear-shaped **Settings** button at the bottom left of the sidebar. The **AI settings** button in the AI panel opens the AI section directly.
- **Close**: the **Back** button or `Esc`. Your queries, results, open tabs, AI conversations, and tree state stay as they are.

## Finding a setting

- `Ctrl+F` goes to the search box. As you type, only matching settings from all sections remain, and you can change them right there.
- It searches names, descriptions, and group names, ignoring case; with several words, only settings containing all of them remain. Shortcuts are also found by action name and current key (for example `ctrl+w`), and the AI by provider name (for example `claude`).
- The section list shows the number of matches. Clicking a section clears the search and goes to it.
- **Modified only** keeps only settings that differ from the defaults.
- `Esc` in the search box clears the search first; in an empty box it closes Settings.

## Settings that differ from the default

A setting that differs from its default has an amber dot at the left of its line. In the Appearance section, hovering over the line shows **Reset to default**, which resets just that setting. For shortcuts, use the **Reset** on each line.

## Appearance section

Changes apply and are saved immediately. There is no save button.

### Language

Choose **English** (the default) or **한국어**. It switches without a restart, and so does this manual. A page with no English version is shown in Korean.

### Theme

| Choice | Behavior                                                       |
| ------ | -------------------------------------------------------------- |
| System | Follows the operating system's light/dark setting. The default |
| Light  | Always light                                                   |
| Dark   | Always dark                                                    |

### Tabs

**Restore tabs on startup** decides whether the open tabs are saved when you close the window and reopened next launch.

| Choice | Behavior                                                                                                            |
| ------ | ------------------------------------------------------------------------------------------------------------------- |
| Always | Saves and restores without asking.                                                                                  |
| Ask    | Asks once when you close the window with query tabs open (**Never** / **Not this time** / **Always**). The default. |
| Never  | Does not save. Tabs saved earlier are also deleted.                                                                 |

For what is saved, see "Saving and restoring tabs" in [Screen layout](02-layout.md). Query content is saved as is, so if you tend to write passwords in queries, **Ask** or **Never** is better.

### Font

One font name for the whole app; sizes (9px ~ 32px) are set per area.

| Size item                          | Scope                                                              |
| ---------------------------------- | ------------------------------------------------------------------ |
| Interface (toolbar, tabs, dialogs) | The basic screen: toolbar, tabs, editor card header, dialogs, etc. |
| Sidebar                            | The connection tree on the left                                    |
| Query editor                       | The query editor                                                   |
| Results and key view               | Result grids, the MongoDB document view, Redis key tabs            |
| AI panel                           | The AI panel on the right                                          |

- Pick an installed font in the **Font family** box (monospace fonts come first). A name that is not installed is not applied and the default font is used.
- The editor and result grid align columns, so a **monospace font** is best. A proportional font shows a note but is not blocked.
- An empty name (`Default`) uses the default UI font for text and a monospace font for code.
- **Reset all fonts** returns the font name and all sizes to their defaults (name empty, 13px). Theme and tab settings are unchanged.

## Keyboard section

Change shortcuts per action. Changes apply and are saved immediately. The actions are split into **Common** and one tab per engine (**MySQL**, **MariaDB**, **PostgreSQL**, **SQLite**, **MongoDB**, **Redis**). MariaDB, PostgreSQL, and SQLite have the same actions and default keys as MySQL.

| Tab     | Where it works       | Actions (default keys)                                                                                                                                                                                               |
| ------- | -------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Common  | All tabs             | Close tab `Ctrl+W`, reopen closed tab `Ctrl+Shift+T`, open/close query history `Ctrl+H`, search in results `Ctrl+F`, review and apply edits `Ctrl+S`, filter the connection tree `Ctrl+P`, open the user manual `F1` |
| MySQL   | MySQL query tabs     | Run the current statement (or selection) `Ctrl+Enter`, run all `Ctrl+Shift+Enter`, Explain `Ctrl+Shift+E`, stop `Ctrl+.`, format query `Alt+Shift+F`                                                                 |
| MongoDB | MongoDB query tabs   | The same five as MySQL, with the same default keys.                                                                                                                                                                  |
| Redis   | Redis CLI input line | Run a line `Enter`, new line `Shift+Enter`, previous command `↑`, next command `↓`, search command history `Ctrl+R`, autocomplete `Tab`, clear the screen `Ctrl+L`                                                   |

### Changing a shortcut

1. Click the action's shortcut box. It shows `Press keys…`.
2. Press the new combination. It is saved and applied at once, and the old key no longer does that action.
   - `Esc` cancels (Settings does not close).
   - `Backspace` clears the shortcut (`Unassigned`). The action is then available only through buttons or menus.
3. **Reset** on a row resets that action; **Reset <tab name>** below the list resets the whole tab; **Reset all shortcuts** resets everything.

Shortcuts shown in tooltips and menus follow the keys you set. An action whose key was cleared shows only its name.

### When you try to use the same key for two actions

- **Within the same tab**, two actions cannot share a key. Choose **Swap** (the other action gets my old key), **Clear the other**, or **Cancel**. With two or more others, **Swap** does not appear.
- If an **engine tab and Common** use the same key, _inside that engine's tabs the engine's shortcut takes precedence_ (for example, if you give Stop `Ctrl+W` in a MySQL tab, `Ctrl+W` stops instead of closing the tab; in MongoDB or Redis tabs it still closes it). Choose **Keep both**, **Swap**, or **Clear the other**.
- Engines work only in different tabs, so using the same key across engines is not a conflict.

### Keys that cannot be used

These are refused with an explanation. You can press another key in the same box.

- Keys taken by the operating system or the web view: `Alt+F4`, `Ctrl+Alt+Delete`, `Alt+Tab`, `F12`, `Ctrl+Shift+I`, `Ctrl+Shift+J`, `Ctrl+Shift+C`, and combinations containing the Windows key
- Keys that clash with typing: a letter, digit, symbol, or `Space` without `Ctrl` or `Alt` (F1–F12 are fine alone). The **Redis** tab is only for its input line, so `Enter`, `Tab`, and the arrow keys are fine alone.
- `Esc`

### Good to know

- Shortcuts such as `Ctrl+W` also work in Korean input mode (non-Latin characters are judged by the physical key).
- On macOS, `Cmd` is used in place of `Ctrl`.
- Only one key can be set per action.
- Cannot be changed: `Esc`/arrow keys/`Enter` inside dialogs, menus, and lists; `Enter`/`Shift+Enter` in the AI input box and the results search bar; and the editor's (Monaco) built-in keys (`Ctrl+Z`, `Ctrl+/`, etc.).
- If an action has the same key as an editor built-in, the action wins. For example, the default `Ctrl+Enter` (run) hides "insert line below", and `Ctrl+H` (history) hides "replace". Change or clear the action's key to get the built-in back.

## AI section

Choose the AI and check the connection. For login, API keys, **Test**, and **Save**, see [AI assistant](09-ai.md).

- The saved one is marked **In use**, and the OpenAI-compatible API shows `Key stored` when a key is stored.
- **Data sent to the AI > Send query results to the AI** (on by default): whether the result of a query you run from a Run card (up to 50 rows) goes to the AI. It applies to every AI and takes effect at once (no **Save** needed). **While it is on, real data is sent to the AI provider.** When off, only column names and row counts go. Production connections never send results, whatever this is set to. See [AI assistant](09-ai.md).
- It is saved only when you click **Save**. When the form differs from what is saved, `Unsaved changes` appears; moving to another section or closing the screen without saving discards what you entered.
- With the saved coding agent picked, **Models** appears. An agent that is not saved must be saved before you can choose its models.

## About section

- **Updates**: **Check for updates** only checks. If there is a newer version, the button becomes **Download**; once downloaded, it becomes **Restart to update**, which installs the update and restarts DBique. For automatic checks, see Updates in [Getting started](01-start.md).
- **Links**: **GitHub**, **Release notes**, **Report a bug**, **User manual**. They open in your default browser.
- **Troubleshooting**: **Data folder** holds connections, settings, and query history; **Open** shows it in the file manager. Passwords and API keys are in the OS keyring, not there. **System info › Copy** copies version information only (DBique, OS, WebView, AI agent), with no connections, commands, addresses, or keys. Paste it into a bug report.
- **License**: MIT OR Apache-2.0 (choose either).

## Other settings

Panel sizes (sidebar, results area, AI panel) are changed by dragging the borders. See [Screen layout](02-layout.md).
