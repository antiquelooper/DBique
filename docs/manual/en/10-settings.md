# Settings

In the Settings screen you change the look of the screen (Appearance), shortcuts (Keyboard), and the AI, and in About you check the version and updates.

## Opening and closing the Settings screen

- **Open**: click the gear-shaped **Settings** button (an icon without a label) at the bottom left of the sidebar; it opens the **Appearance** section. The gear button at the top of the AI panel (**AI settings**) opens the AI section of the Settings screen directly.
- When the Settings screen is open it takes up the whole app. Where the sidebar was you see, from the top, the **Back** button, the settings search box, the **Modified only** check box, and the section list in groups: **Appearance** and **Keyboard** under **General**, **AI** under **AI**, and **About** under **App**. The chosen section appears in the remaining space.
- A section shows a large title in a centered column, then boxes with a small group name above each. Each line in a box is one setting: its name and a short description on the left, the button or box that changes it on the right.
- **Close**: click the **Back** button or press `Esc` to return to the original screen. The queries you wrote in the editor, results, open key tabs, AI conversations, and the tree's expanded state stay as they are.

## Finding a setting

You can find a setting by a word, without knowing where it is.

- While the Settings screen is open, `Ctrl+F` takes you to the search box (find in results does not run). You can also click the box.
- As you type, only the matching settings of all sections remain, gathered under headings such as `Appearance › Font`. The matching text gets a light gray background. You can change a value right there.
- The search looks at setting names, descriptions, and group names, ignoring case. With several words separated by spaces, only settings that contain all of them remain (for example `font editor`). Shortcuts are also found by action name and current key (for example `ctrl+w`), and the AI by provider name (for example `claude`). Clicking an AI provider opens the AI section with that provider picked.
- In the section list, a section with matching settings shows their number next to it, and a section with none is dimmed. Clicking a section clears the search and goes to that section.
- Turn on **Modified only** to keep only the settings that differ from the defaults. It works without a search word too, so you can see at a glance what you have changed.
- When nothing matches, `No matching settings.` appears.
- `Esc` in the search box first clears the search. `Esc` in an empty box closes the Settings screen.

## Settings that differ from the default

A setting that differs from its default has a small amber dot at the left of its line. In the Appearance section (language, theme, restore tabs on startup, font family, and each font size), hovering over that line shows **Reset to default**, which returns just that setting to its default. For shortcuts, use the **Reset** on each line.

## Appearance section

Set the language, theme, tab restore, and fonts. Changes apply immediately, so there is no save button, and the values you change are remembered and kept the next time you launch.

### Language

Choose **English** (the default) or **한국어**. The whole UI switches right away without a restart, and so does this user manual: Help shows `docs/manual/en` in English and `docs/manual/` in Korean. If a page has no English version, the Korean one is shown.

### Theme

| Choice | Behavior                                                                                                                 |
| ------ | ------------------------------------------------------------------------------------------------------------------------ |
| System | Follows the operating system's light/dark setting. It changes together when the OS setting changes. This is the default. |
| Light  | Always a light screen                                                                                                    |
| Dark   | Always a dark screen                                                                                                     |

The app screen, the query editor, the result grid, and the window's title bar all change together.

### Tabs

**Restore tabs on startup** decides whether the open tabs are saved when you close the window and reopened the next time.

| Choice | Behavior                                                                                                                    |
| ------ | --------------------------------------------------------------------------------------------------------------------------- |
| Always | Saves the tabs when you close the window without asking, and restores them on the next launch.                              |
| Ask    | Asks once when you close the window with query tabs open (**Never** / **Not this time** / **Always**). This is the default. |
| Never  | Does not save. When you switch to this value, tabs saved earlier are also deleted.                                          |

For what is saved and what to watch out for, see "Saving and restoring tabs" in [Screen layout](02-layout.md). The query content is saved as is, so if you tend to write things like passwords in queries, **Ask** or **Never** is better.

### Font

One font name is set for the whole app, and sizes are set separately per area.

| Size item                          | Scope                                                              |
| ---------------------------------- | ------------------------------------------------------------------ |
| Interface (toolbar, tabs, dialogs) | The basic screen: toolbar, tabs, editor card header, dialogs, etc. |
| Sidebar                            | The connection tree on the left                                    |
| Query editor                       | The query editor                                                   |
| Results and key view               | Result grids, the MongoDB document view, Redis key tabs            |
| AI panel                           | The AI panel on the right                                          |

1. Clicking the **Font family** box shows the list of fonts installed on this computer, and typing filters the list. Monospace (`monospace` marked) fonts come first, then the other fonts. Choose from the list. You can also type a name that is not installed, but that font is not applied and the default font is used instead.
2. In the lines below it, choose a size (9px ~ 32px) for each area.

- The query editor and result grid align columns, so a **monospace font** is best. If you choose an installed proportional font, a one-line note appears: `This is a proportional font…` (columns in the editor and result grid may be misaligned). It does not stop you.
- Leaving the font name empty (`Default`) uses the default font. Text uses the default UI font, and code (the editor, value displays) uses a monospace font.
- When you enlarge the text, tree rows, buttons, tabs, and table row heights grow with it so text is not cut off. Dialogs also widen to fit the font size.
- If you had set different fonts per panel in an older version, on first reading only the one font you had set for Interface remains and the other font names are dropped (sizes are carried over as they are).
- **Reset all fonts** returns the font name and all sizes to their defaults (name empty, 13px). Theme and tab settings are not changed.

## Keyboard section

Change shortcuts per action. Changes apply immediately, so there is no save button, and the values you change are remembered and kept the next time you launch. Only those that differ from the defaults are stored. The **Common**, **MySQL**, **MongoDB**, and **Redis** tabs at the top divide the actions.

| Tab     | Where it works       | Actions (default keys)                                                                                                                                                                                               |
| ------- | -------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Common  | All tabs             | Close tab `Ctrl+W`, reopen closed tab `Ctrl+Shift+T`, open/close query history `Ctrl+H`, search in results `Ctrl+F`, review and apply edits `Ctrl+S`, filter the connection tree `Ctrl+P`, open the user manual `F1` |
| MySQL   | MySQL query tabs     | Run the current statement (or selection) `Ctrl+Enter`, run all `Ctrl+Shift+Enter`, Explain `Ctrl+Shift+E`, stop `Ctrl+.`, format query `Alt+Shift+F`                                                                 |
| MongoDB | MongoDB query tabs   | The same five as MySQL, with the same default keys.                                                                                                                                                                  |
| Redis   | Redis CLI input line | Run a line `Enter`, new line `Shift+Enter`, previous command `↑`, next command `↓`, search command history `Ctrl+R`, autocomplete `Tab`, clear the screen `Ctrl+L`                                                   |

### Changing a shortcut

1. Choose a tab and click the shortcut box of the action to change. The box turns into `Press keys…`.
2. Press the new key combination. It is saved and applied immediately. The editor behaves with the new key without being reopened, and the old key no longer does that action.
   - `Esc` cancels (the Settings screen does not close).
   - `Backspace` clears the shortcut (`Unassigned`). A cleared action can then be used only through buttons or menus, without a key.
3. **Reset** on the right of a row returns only that action to its default key. **Reset <tab name>** below the list returns that whole tab, and **Reset all shortcuts** returns all actions to the defaults.

Shortcuts shown in button tooltips, menu items, and notes (the tooltip of the `Run` button, `Close` in the tab right-click menu, etc.) change to follow the key you set now. For an action whose key was cleared, only the name appears, without parentheses.

### When you try to use the same key for two actions

- **Within the same tab** (for example Run and Run all in MySQL), two actions cannot share one key. Choose among **Swap** (the other action gets the old key I was using), **Clear the other** (clears the other action's key), and **Cancel**. If there are two or more others, **Swap** does not appear.
- If an **engine tab and Common** use the same key, _inside that engine's tabs the engine's shortcut takes precedence_ (for example, if you give Stop `Ctrl+W` in a MySQL tab, `Ctrl+W` stops instead of closing the tab. In MongoDB or Redis tabs it still closes the tab). With the note, you can leave it as is with **Keep both**, or choose **Swap** or **Clear the other**.
- MySQL, PostgreSQL, SQLite, MongoDB, and Redis work only in different tabs from each other, so using the same key is not a conflict (which is why MySQL's, PostgreSQL's, SQLite's, and MongoDB's default keys are the same).

### Keys that cannot be used

The following are refused with an explanation of why. You can continue by pressing another key in the same box.

- Keys taken by the operating system or the web view: `Alt+F4`, `Ctrl+Alt+Delete`, `Alt+Tab`, `F12`, `Ctrl+Shift+I`, `Ctrl+Shift+J`, `Ctrl+Shift+C`, and combinations containing the Windows key
- Keys that would trigger while typing text: just a letter, digit, symbol, or `Space` without `Ctrl` or `Alt` (F1–F12 are fine alone). The **Redis** tab is only for its input line, so non-text keys such as `Enter`, `Tab`, and the arrow keys are fine alone.
- `Esc` is used for cancelling, so it cannot be used as a shortcut.

### Good to know

- Latin letter keys are judged by the letter printed on the key, and when the character is not Latin, as with a Korean input method on, they are judged by the physical key in that position. So shortcuts such as `Ctrl+W` work even in Korean input mode.
- On macOS, `Cmd` is used in place of `Ctrl` and appears as `Cmd` on screen.
- Only one key can be set per action.
- Not in the settings: `Esc`/arrow keys/`Enter` inside dialogs, menus, and lists, `Enter`/`Shift+Enter` in the AI input box, `Enter`/`Shift+Enter` in the results search bar, and the editor's (Monaco) built-in keys (`Ctrl+Z`, `Ctrl+/`, etc.) cannot be changed.
- If you give an action the same key as an editor built-in, the action takes precedence. For example, the default `Ctrl+Enter` (run) hides the editor's "insert line below", and `Ctrl+H` (history) hides "replace". If you change or clear the action's key, the built-in behavior comes back.

## AI section

Choose the AI to use and check the connection. Login, API keys, **Test**, and **Save** are described in detail in [AI assistant](09-ai.md).

- The list on the left has ChatGPT (Codex), Claude, Grok, OMP (Oh My Pi), and below a divider **Custom ACP command** and **OpenAI-compatible API**. The one saved now is marked **In use**, and the OpenAI-compatible API shows `Key stored` when a key is stored.
- Pick one in the list to see it on the right. An agent shows the command it runs (copy it with the button beside it) and how to log in; Custom ACP command shows a **Command** box; the OpenAI-compatible API shows the Base URL, Model, and API key boxes.
- **Test**, at the bottom right, only checks the connection without sending a question. Results and errors appear on the right.
- It is saved only when you click **Save**. When the form differs from what is saved, `Unsaved changes` appears at the left of the **Test** and **Save** buttons. If you move to another section or close the screen without saving, what you entered is discarded.
- With the saved coding agent picked, **Models** appears at the bottom right. With an agent that is not saved, only a note that saving it lets you choose its models appears.
- When you close the Settings screen, the AI name shown at the top of the AI panel is updated to the new settings.

## About section

Check the version, update, and collect the information you need when something goes wrong.

- **Header**: the app logo, `DBique`, the version, and a one-line description. For 0.x versions a **Beta** chip sits next to the version.
- **Updates**: the status reads `Up to date`, `Not checked yet`, `Checking…`, or `DBique X.Y.Z is downloaded and ready to install`. The **Check for updates** button on the right checks right now and downloads a newer version if there is one. When a version is downloaded, the button becomes **Restart to update**; clicking it installs the update and restarts DBique. Below the status are the time of the last check and a note that DBique checks on start and every hour and downloads a new version in the background. See Updates in [Getting started](01-start.md) for how it works.
- **Links**: **GitHub**, **Release notes** (this version's GitHub release), **Report a bug** (a new GitHub issue), and **User manual** (`docs/manual` on GitHub, the Korean or English version by the UI language), one per line. Clicking a line opens it in your default browser.
- **Troubleshooting**: **Data folder** is the path of the folder that holds your connections, settings, and query history; **Open** shows that folder in the file manager. Passwords and API keys are not in it; they are in the operating system keyring. **System info › Copy** puts the DBique version, the operating system and CPU type, the WebView version, the AI provider or agent name in use, and the version the running agent reported on the clipboard. Paste it into a bug report. No connections, commands, addresses, or keys are included.
- **License**: MIT OR Apache-2.0 (you may choose either).

## Other settings

Panel sizes (sidebar, results area, AI panel) are changed by dragging the borders, not in the Settings screen. See [Screen layout](02-layout.md).
