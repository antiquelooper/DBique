# Performance measurement

`measure.mjs` measures the release build of DBique the same way every time, so a change can be
compared with the numbers before it. It prints a table and, with `--out`, writes the same numbers
(plus each run) as JSON.

Numbers are only comparable on the same machine, with the same build settings and a similar load.
Close heavy programs, keep the machine on AC power, and compare runs taken one after the other.

## Prerequisites

- Windows (the script reads process memory through PowerShell and drives WebView2).
- Node 22.18 or newer, and `pnpm install` done in the repository.
- The test databases from `dev/docker-compose.yml` up:
  `docker compose -f dev/docker-compose.yml up -d` (prefix `wsl` when Docker runs in WSL).
  The script seeds what it needs on each run, idempotently:
  - Redis DB 12: 5000 string keys `perf:0001`…`perf:5000` (only `perf:*` keys are ever deleted).
  - MongoDB: database `dbique_perf`, collection `docs`, 1000 documents of about 1 KB.
  - SQLite: two files in `%TEMP%\dbique-perf`, one with 300 tables and one with 1 table.
- A release build with its own identifier, so your own DBique data (connections, settings,
  saved tabs) is never touched:

  ```sh
  CARGO_TARGET_DIR=D:/DBique-perf-target pnpm tauri build --no-bundle --config '{"identifier":"io.github.antiquelooper.dbique.perf"}'
  ```

  The exe is then `D:/DBique-perf-target/release/dbique.exe`. The build takes a while (LTO).
  Debug builds give meaningless numbers.

## Running

```sh
node dev/perf/measure.mjs --exe D:/DBique-perf-target/release/dbique.exe --out perf.json
```

| Option          | Meaning                                                                                            |
| --------------- | -------------------------------------------------------------------------------------------------- |
| `--exe <path>`  | The release `dbique.exe`. Needed for everything except `bundle`.                                   |
| `--runs <n>`    | Runs per cold-start metric and per MongoDB round trip (default 5).                                 |
| `--only <list>` | Comma-separated sections: `bundle,startup,restore,renders,mongo,sqlite` (default all).             |
| `--out <file>`  | Also write the results as JSON.                                                                    |
| `--clean`       | Delete the `perf-*` connections (and their keyring entries) through the app, and the SQLite files. |

Environment:

| Variable          | Default              | Meaning                                                          |
| ----------------- | -------------------- | ---------------------------------------------------------------- |
| `DOCKER`          | `docker`             | The Docker command, split on spaces, e.g. `DOCKER="wsl docker"`. |
| `REDIS_CONTAINER` | `dbique-dev-redis-1` | Container the Redis keys are seeded through.                     |
| `MONGO_CONTAINER` | `dbique-dev-mongo-1` | Container the MongoDB documents are seeded through.              |

The app window appears on screen many times during a full run (about two minutes); leave it
alone. All input goes through the Chrome DevTools Protocol (CDP) to the app's WebView, never
through the operating system, so the rest of the desktop stays usable. The script starts the app
with `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333` and ends it, with its
WebView processes, by killing the process tree: closing the window would save the open tabs over
the seeded ones. It only ends processes it started. If a run is interrupted, end the leftover
`dbique.exe` before the next one (the script refuses to start while port 9333 is in use).

The first run saves the connections `perf-sqlite`, `perf-sqlite-small`, `perf-redis` (DB 12),
`perf-mongo`, `perf-pg` and `perf-mysql` in the perf app through its own save command (passwords go
to the OS keyring like any connection); later runs reuse them by name.

## What it measures

All times are milliseconds, sizes KB or MB.

### `bundle`

Runs `vite build` into a temp directory.

- `entryRawKB`, `entryGzipKB`: the entry script `index.html` loads.
- `startupChunks`, `startupRawKB`, `startupGzipKB`: everything that loads before the app runs: the
  entry, its `modulepreload` links and their static imports. `import()` chunks are not counted.
- `allChunks`, `allRawKB`: every JS file of the build, for scale.

### `startup` and `restore` (median of `--runs` cold starts)

`startup` starts the app with no saved tabs. `restore` first saves 15 tabs in the app's storage
(10 query tabs over the perf connections and 5 Redis key tabs, a query tab shown, restore set to
"always"), then starts the app and waits until all 15 tabs are in the tab strip.

- `spawnToOriginMs`: process start until the page's `performance.timeOrigin` (Rust start, WebView2
  start, navigation).
- `fcpMs`, `lcpMs`: first contentful and largest contentful paint, after the time origin.
- `spawnToFcpMs`, `spawnToLcpMs`: the same from process start: what the user waits.
- `jsHeapMB`: JS heap used, 5 s after the largest contentful paint.
- `workingSetMB`, `processes`: working set of `dbique.exe` and all its `msedgewebview2.exe`
  descendants at the same moment.
- `tabs`, `monacoEditors`: tabs in the strip and `.monaco-editor` elements.

`restore` also counts the IPC calls of a start with the 15 tabs (`ipcCalls`, `byCommand`). That
needs a counter in the page before the app's code runs, so it is a reload of a running app, not a
cold start: the backend's sessions are already open, so it shows how many calls are made, not how
long they take.

### `renders`

Installs a React DevTools-style hook before the app loads and reloads the page. React calls it on
every commit; it counts the function, class, `memo` and `forwardRef` components that rendered. Then
it opens `perf-redis` and its `perf` folder, so the tree lists all 5000 keys (only the rows near the
viewport are in the DOM; the script scrolls to the one it clicks), and measures:

- `drag`: 30 mouse moves dragging the sidebar splitter (out and back).
- `keyClick`: one click on the key `perf:2500`, which previews it in a tab.
- `filter`: typing `per` into the tree's filter box.

For each:

- `commits`: React commits.
- `componentsRendered`: component renders over all commits; `topComponents` names the most frequent
  (minified names in a release build: they only mean something within one build).
- `scriptMs`, `taskMs`: Chromium's `ScriptDuration` and `TaskDuration` during the interaction,
  including the half-second quiet period that ends it.
- `wallMs`: first input event until the frame after the last commit. Input events are about a frame
  (16 ms) apart, so the drag and typing include that pacing. A click's last commit shows the key's
  value, so it includes reading that from Redis. The three filter letters take about 65 ms even
  with no list open; `inputMs` shows how fast each one is.
- `inputMs`: the slowest single key press or click until the next paint (Event Timing, in steps of
  8 ms; empty when all took less than 16 ms), without the pacing and the later commits.

`mountComponents` is the number of component renders of the first screen. The hook's own walk over
each commit adds a little to the times.

### `mongo`

Runs `db.docs.find({})` on `perf-mongo` through the same command the query tab uses
(`execute_script`), asking for a page of 1000. The backend caps a page below its 1000-row result
limit, so `documents` shows how many came back.

- `resultKB`: the result as JSON.
- `documentsShare`, `rowsShare`: the part of it taken by `documents` and by `rows`.
- `roundTripMs`: median round trip of `--runs` calls, measured in the page (the session is opened
  first, so it is not part of it).

### `sqlite`

Ten `SELECT 1` runs, one after another, through the query tab's command (`sqlite_run_script`) on
`perf-sqlite` (300 tables), then on `perf-sqlite-small` (1 table). Each time (`runsMs`) and the
median. The first run includes opening the file.
