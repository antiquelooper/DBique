// Measures DBique's bundle size, startup, re-renders and IPC costs against a release build.
// Usage and how to read the output: dev/perf/README.md.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import { dirname, join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import { gzipSync } from "node:zlib";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const SECTIONS = ["bundle", "startup", "restore", "renders", "mongo", "sqlite"];
const APP_SECTIONS = SECTIONS.filter((s) => s !== "bundle");
// Not 9222, so a browser or another app debugging on the default port is left alone.
const PORT = 9333;
const DOCKER = (process.env.DOCKER ?? "docker").split(/\s+/).filter(Boolean);
const REDIS_CONTAINER = process.env.REDIS_CONTAINER ?? "dbique-dev-redis-1";
const MONGO_CONTAINER = process.env.MONGO_CONTAINER ?? "dbique-dev-mongo-1";
const SQLITE_DIR = join(os.tmpdir(), "dbique-perf");
// Chromium writes localStorage to disk a few seconds after a change; a hard kill before that loses it.
const FLUSH_MS = 8000;
// Spacing between synthetic input events, about one frame, so Chromium does not coalesce them.
const INPUT_GAP_MS = 16;
const TAB_SEL = '.tabs[role="tablist"] [role="tab"]';
const CONN_SEL = 'li[data-move="conn"]';
const REDIS_KEYS = 5000;
const MONGO_DOCS = 1000;

const { values: opt } = parseArgs({
  options: {
    exe: { type: "string" },
    runs: { type: "string", default: "5" },
    out: { type: "string" },
    only: { type: "string", default: SECTIONS.join(",") },
    clean: { type: "boolean", default: false },
  },
});
const only = opt.only.split(",").map((s) => s.trim());
const unknown = only.filter((s) => !SECTIONS.includes(s));
const RUNS = Number(opt.runs);
if (unknown.length > 0 || !Number.isInteger(RUNS) || RUNS < 1) {
  fail(
    `usage: node dev/perf/measure.mjs --exe <path> [--runs 5] [--out file.json] [--only ${SECTIONS.join(",")}] [--clean]`,
  );
}
if ((opt.clean || only.some((s) => APP_SECTIONS.includes(s))) && !opt.exe) {
  fail("--exe <path to the release dbique.exe> is required");
}

function fail(message) {
  console.error(message);
  process.exit(2);
}

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
/** Wall-clock ms with sub-ms precision, comparable with a page's `performance.timeOrigin`. */
const now = () => performance.timeOrigin + performance.now();

function median(values) {
  const s = values.filter((v) => typeof v === "number").sort((a, b) => a - b);
  if (s.length === 0) return null;
  const m = s.length >> 1;
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
}

/** Each numeric field's median over the runs. */
function medians(runs) {
  const keys = Object.keys(runs[0]).filter(
    (k) => typeof runs[0][k] === "number",
  );
  return Object.fromEntries(
    keys.map((k) => [k, median(runs.map((r) => r[k]))]),
  );
}

/** Polls `check` until it returns something truthy; errors count as "not yet". */
async function until(what, check, ms = 30_000) {
  const end = Date.now() + ms;
  for (;;) {
    const value = await Promise.resolve()
      .then(check)
      .catch(() => null);
    if (value) return value;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(50);
  }
}

// --- Chrome DevTools Protocol -----------------------------------------------------------------

class Cdp {
  #ws;
  #id = 0;
  #pending = new Map();

  static async open(url) {
    const cdp = new Cdp();
    const ws = new WebSocket(url);
    cdp.#ws = ws;
    await new Promise((ok, no) => {
      ws.addEventListener("open", ok, { once: true });
      ws.addEventListener(
        "error",
        () => no(new Error(`CDP connection to ${url} failed`)),
        { once: true },
      );
    });
    ws.addEventListener("message", (e) => {
      const msg = JSON.parse(e.data);
      const call = cdp.#pending.get(msg.id);
      if (!call) return;
      cdp.#pending.delete(msg.id);
      if (msg.error) call.no(new Error(`${call.method}: ${msg.error.message}`));
      else call.ok(msg.result);
    });
    ws.addEventListener("close", () => {
      for (const call of cdp.#pending.values()) {
        call.no(new Error(`${call.method}: CDP connection closed`));
      }
      cdp.#pending.clear();
    });
    return cdp;
  }

  send(method, params = {}) {
    const id = ++this.#id;
    return new Promise((ok, no) => {
      this.#pending.set(id, { ok, no, method });
      this.#ws.send(JSON.stringify({ id, method, params }));
    });
  }

  /** Evaluates `expression` in the page, awaiting a promise; the value comes back as JSON. */
  async ev(expression) {
    const r = await this.send("Runtime.evaluate", {
      expression,
      awaitPromise: true,
      returnByValue: true,
    });
    if (r.exceptionDetails) {
      const d = r.exceptionDetails;
      throw new Error(`page: ${d.exception?.description ?? d.text}`);
    }
    return r.result.value;
  }

  /** A Tauri command, called the way the app's `invoke()` calls it. */
  invoke(cmd, args = {}) {
    return this.ev(
      `window.__TAURI_INTERNALS__.invoke(${JSON.stringify(cmd)}, ${JSON.stringify(args)})`,
    );
  }

  /** Like `invoke`, timed in the page; the value comes back with its round trip in ms. */
  timedInvoke(cmd, args) {
    return this.ev(`(async () => {
      const t = performance.now();
      const value = await window.__TAURI_INTERNALS__.invoke(${JSON.stringify(cmd)}, ${JSON.stringify(args)});
      return { ms: performance.now() - t, value };
    })()`);
  }

  close() {
    this.#ws.close();
  }
}

const debuggerUp = () =>
  fetch(`http://127.0.0.1:${PORT}/json/version`).then(
    () => true,
    () => false,
  );

// --- The app process ------------------------------------------------------------------------

/** Starts the exe with the WebView's debugger on PORT and attaches to its page. */
async function launch() {
  if (await debuggerUp()) {
    throw new Error(
      `something already listens on port ${PORT} (an app left by an earlier run?)`,
    );
  }
  const start = now();
  const child = spawn(opt.exe, [], {
    env: {
      ...process.env,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${PORT}`,
    },
    stdio: "ignore",
  });
  const app = { child, cdp: null, start };
  try {
    const target = await until("the app's CDP page target", async () => {
      // The single-instance plugin ends a second start of the same app at once.
      if (child.exitCode !== null) return { exited: true };
      const list = await (
        await fetch(`http://127.0.0.1:${PORT}/json/list`)
      ).json();
      return list.find((t) => t.type === "page" && t.url.startsWith("http"));
    });
    if (target.exited) {
      throw new Error(
        "the app exited at once; is the perf build already running?",
      );
    }
    app.cdp = await Cdp.open(target.webSocketDebuggerUrl);
    return app;
  } catch (e) {
    await kill(app);
    throw e;
  }
}

/** Ends the app and its WebView processes hard: closing the window would save the open tabs over the seeded ones. */
async function kill(app) {
  app.cdp?.close();
  if (app.child.exitCode === null && app.child.signalCode === null) {
    const gone = new Promise((done) => app.child.once("exit", done));
    spawnSync("taskkill", ["/PID", String(app.child.pid), "/T", "/F"], {
      stdio: "ignore",
    });
    await gone;
  }
  await until("the WebView to exit", async () => !(await debuggerUp()), 15_000);
}

/** Runs `fn` on a started app whose page has loaded, then ends the app. */
async function withApp(fn) {
  const app = await launch();
  try {
    await until("the app's page", () =>
      app.cdp.ev(
        `document.readyState === "complete" && "__TAURI_INTERNALS__" in window && !!document.querySelector('${CONN_SEL}, .tree-empty')`,
      ),
    );
    return await fn(app);
  } finally {
    await kill(app);
  }
}

/** Working set of the app process and its WebView2 descendants, from the Win32 process parent links. */
function workingSet(pid) {
  const out = execFileSync(
    "powershell",
    [
      "-NoProfile",
      "-Command",
      "Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,Name,WorkingSetSize | ConvertTo-Json -Compress",
    ],
    { encoding: "utf8", maxBuffer: 64 << 20 },
  );
  const all = JSON.parse(out);
  const children = new Map();
  for (const p of all) {
    const list = children.get(p.ParentProcessId) ?? [];
    list.push(p);
    children.set(p.ParentProcessId, list);
  }
  let bytes = 0;
  let count = 0;
  const stack = all.filter((p) => p.ProcessId === pid);
  while (stack.length > 0) {
    const p = stack.pop();
    if (p.ProcessId === pid || /^msedgewebview2\.exe$/i.test(p.Name)) {
      bytes += Number(p.WorkingSetSize);
      count++;
    }
    stack.push(...(children.get(p.ProcessId) ?? []));
  }
  return { bytes, count };
}

// --- Test data and connections --------------------------------------------------------------

function docker(args, input) {
  const [cmd, ...pre] = DOCKER;
  const r = spawnSync(cmd, [...pre, ...args], {
    input,
    encoding: "utf8",
    maxBuffer: 16 << 20,
  });
  if (r.status !== 0) {
    throw new Error(
      `${[cmd, ...pre, ...args].join(" ")} failed: ${r.error?.message ?? r.stderr}`,
    );
  }
  return r.stdout.trim();
}

/** 5000 string keys `perf:0001`… in Redis DB 12; only `perf:*` keys are ever deleted. */
function seedRedis() {
  const out = docker(
    ["exec", "-i", REDIS_CONTAINER, "sh"],
    `set -e
cli() { redis-cli -a dbique --no-auth-warning -n 12 "$@"; }
if [ "$(cli --scan --pattern 'perf:*' | wc -l)" -ne ${REDIS_KEYS} ]; then
  cli --scan --pattern 'perf:*' | xargs -r -n 500 redis-cli -a dbique --no-auth-warning -n 12 DEL > /dev/null
  i=1
  while [ "$i" -le ${REDIS_KEYS} ]; do
    printf 'SET perf:%04d value-%d\\n' "$i" "$i"
    i=$((i + 1))
  done | cli > /dev/null
fi
cli DBSIZE
`,
  );
  if (Number(out) !== REDIS_KEYS) {
    console.warn(
      `Redis DB 12 holds ${out} keys, not just the ${REDIS_KEYS} perf ones; the tree may cut the list short.`,
    );
  }
}

/** 1000 documents of about 1 KB in `dbique_perf.docs`. */
function seedMongo() {
  docker(
    ["exec", "-i", MONGO_CONTAINER, "sh"],
    `set -e
cat > /tmp/dbique-perf-seed.js <<'EOF'
const docs = db.getSiblingDB("dbique_perf").docs;
if (docs.countDocuments() !== ${MONGO_DOCS}) {
  docs.drop();
  const note = "lorem ipsum dolor sit amet ".repeat(18);
  docs.insertMany(
    Array.from({ length: ${MONGO_DOCS} }, (_, i) => ({
      n: i,
      name: "user " + i,
      email: "user" + i + "@example.com",
      active: i % 3 !== 0,
      tags: ["alpha", "beta", "gamma", "delta"].slice(0, 1 + (i % 4)),
      address: {
        street: i + " Main Street",
        city: "Seoul",
        zip: String(10000 + i),
        geo: { lat: 37.5 + i / 1e4, lng: 127 + i / 1e4 },
      },
      orders: [1, 2, 3].map((k) => ({
        sku: "SKU-" + i + "-" + k,
        qty: k,
        price: k * 9.99,
        at: new Date(1700000000000 + i * 86400000 + k),
      })),
      note,
    })),
  );
}
EOF
mongosh --quiet -u root -p dbique --authenticationDatabase admin /tmp/dbique-perf-seed.js
`,
  );
}

/** A SQLite file with `tables` tables in a temp dir, made once. */
function sqliteFile(name, tables) {
  const file = join(SQLITE_DIR, name);
  if (existsSync(file)) {
    const db = new DatabaseSync(file);
    const { n } = db
      .prepare("SELECT count(*) AS n FROM sqlite_master WHERE type = 'table'")
      .get();
    db.close();
    if (n === tables) return file;
    rmSync(file);
  }
  mkdirSync(SQLITE_DIR, { recursive: true });
  const db = new DatabaseSync(file);
  db.exec("BEGIN");
  for (let i = 1; i <= tables; i++) {
    db.exec(
      `CREATE TABLE t${String(i).padStart(3, "0")} (id INTEGER PRIMARY KEY, name TEXT NOT NULL, amount REAL, created TEXT DEFAULT CURRENT_TIMESTAMP)`,
    );
  }
  db.exec("COMMIT");
  db.close();
  return file;
}

const BASE = {
  folderId: null,
  host: "127.0.0.1",
  username: null,
  database: null,
  tls: false,
  srv: false,
  production: false,
  readOnly: false,
  ssh: null,
};
/** [connection, password]; the dev credentials of dev/docker-compose.yml. */
const CONNECTIONS = [
  [
    {
      ...BASE,
      name: "perf-sqlite",
      kind: "sqlite",
      host: "",
      port: 0,
      file: join(SQLITE_DIR, "perf-300.sqlite"),
    },
    null,
  ],
  [
    {
      ...BASE,
      name: "perf-sqlite-small",
      kind: "sqlite",
      host: "",
      port: 0,
      file: join(SQLITE_DIR, "perf-1.sqlite"),
    },
    null,
  ],
  [
    { ...BASE, name: "perf-redis", kind: "redis", port: 36379, database: "12" },
    "dbique",
  ],
  [
    {
      ...BASE,
      name: "perf-mongo",
      kind: "mongodb",
      port: 37017,
      username: "root",
      database: "dbique_perf",
      authDatabase: "admin",
    },
    "dbique",
  ],
  [
    {
      ...BASE,
      name: "perf-pg",
      kind: "postgres",
      port: 35432,
      username: "postgres",
      database: "shop",
    },
    "dbique",
  ],
  [
    {
      ...BASE,
      name: "perf-mysql",
      kind: "mysql",
      port: 33306,
      username: "root",
      database: "dbique",
    },
    "dbique",
  ],
];

/** Saves the perf connections through the app (the password goes to its keyring); ids by name. */
async function saveConnections(cdp) {
  sqliteFile("perf-300.sqlite", 300);
  sqliteFile("perf-1.sqlite", 1);
  const tree = await cdp.invoke("list_tree");
  const ids = {};
  for (const [conn, password] of CONNECTIONS) {
    const old = tree.connections.find((c) => c.name === conn.name);
    const saved = await cdp.invoke("save_connection", {
      conn: { ...conn, id: old?.id ?? "" },
      password,
      sshSecret: null,
    });
    ids[conn.name] = saved.id;
  }
  return ids;
}

/** Deletes the perf connections (and so their keyring entries) through the app, and the SQLite files. */
async function clean() {
  await withApp(async ({ cdp }) => {
    const names = new Set(CONNECTIONS.map(([c]) => c.name));
    const tree = await cdp.invoke("list_tree");
    for (const c of tree.connections.filter((c) => names.has(c.name))) {
      await cdp.invoke("delete_connection", { id: c.id });
      console.log(`deleted ${c.name}`);
    }
  });
  rmSync(SQLITE_DIR, { recursive: true, force: true });
}

/** 10 query tabs over the perf connections and 5 Redis key tabs; a query tab is shown. */
async function savedTabs(ids) {
  const queries = [
    ["perf-pg", "shop", "SELECT 1;"],
    ["perf-pg", "shop", "SELECT now();"],
    ["perf-mysql", "dbique", "SELECT 1;"],
    ["perf-mysql", "dbique", "SELECT version();"],
    ["perf-sqlite", undefined, "SELECT * FROM t001;"],
    ["perf-sqlite", undefined, "SELECT * FROM t150;"],
    ["perf-sqlite-small", undefined, "SELECT 1;"],
    ["perf-mongo", "dbique_perf", "db.docs.find({})"],
    ["perf-mongo", "dbique_perf", "db.docs.countDocuments({})"],
    ["perf-redis", undefined, "GET perf:0001"],
  ];
  const tabs = [
    ...queries.map(([name, db, text], i) => ({
      kind: "query",
      pinned: false,
      connId: ids[name],
      db,
      title: null,
      object: null,
      seq: i + 1,
      text,
    })),
    ...[1, 2, 3, 4, 5].map((k) => ({
      kind: "key",
      pinned: false,
      connId: ids["perf-redis"],
      db: "12",
      key: `perf:${String(k).padStart(4, "0")}`,
      type: "string",
      preview: false,
    })),
  ];
  const raw = { tabs, active: 0 };
  // The app's own parser, so a format change shows up here instead of as a silently smaller restore.
  await import(pathToFileURL(join(ROOT, "src/test-setup.ts")).href);
  const { parseSaved } = await import(
    pathToFileURL(join(ROOT, "src/lib/tabsStore.ts")).href
  );
  const saved = parseSaved(raw);
  if (saved?.tabs.length !== tabs.length || saved.active !== raw.active) {
    throw new Error("the seeded tabs do not parse as saved tabs any more");
  }
  return saved;
}

let connIds = null;

/** Writes the perf connections and the saved tabs (null: none) into the perf app's storage. */
async function prepare(tabs) {
  await withApp(async ({ cdp }) => {
    connIds ??= await saveConnections(cdp);
    const saved = tabs && (await savedTabs(connIds));
    await cdp.ev(`
      localStorage.setItem("dbique.restoreTabs", "always");
      ${saved ? `localStorage.setItem("dbique.tabs", ${JSON.stringify(JSON.stringify(saved))})` : `localStorage.removeItem("dbique.tabs")`};
    `);
    await sleep(FLUSH_MS);
  });
}

// --- Bundle ---------------------------------------------------------------------------------

function bundle() {
  const out = mkdtempSync(join(os.tmpdir(), "dbique-perf-vite-"));
  try {
    execFileSync(
      process.execPath,
      [
        join(ROOT, "node_modules/vite/bin/vite.js"),
        "build",
        "--outDir",
        out,
        "--emptyOutDir",
        "--logLevel",
        "warn",
      ],
      { cwd: ROOT, stdio: ["ignore", "ignore", "inherit"] },
    );
    const html = readFileSync(join(out, "index.html"), "utf8");
    const entry = html.match(
      /<script type="module"[^>]*src="\/(assets\/[^"]+\.js)"/,
    )?.[1];
    if (!entry) throw new Error("no entry script in the built index.html");
    const preloads = [
      ...html.matchAll(/<link rel="modulepreload"[^>]*href="\/([^"]+\.js)"/g),
    ].map((m) => m[1]);
    // Static imports load with the entry; `import()` and Vite's dependency maps do not.
    const startup = new Set();
    const queue = [entry, ...preloads];
    while (queue.length > 0) {
      const file = queue.pop();
      if (startup.has(file)) continue;
      startup.add(file);
      const code = readFileSync(join(out, file), "utf8");
      for (const m of code.matchAll(
        /\bimport\s*(?:[\w$*{},\s]*?from\s*)?["']\.\/([\w.-]+\.js)["']/g,
      )) {
        queue.push(join(dirname(file), m[1]).replaceAll("\\", "/"));
      }
    }
    const size = (files) => {
      let raw = 0;
      let gzip = 0;
      for (const f of files) {
        const buf = readFileSync(join(out, f));
        raw += buf.length;
        gzip += gzipSync(buf).length;
      }
      return { raw, gzip };
    };
    const all = readdirSync(join(out, "assets"))
      .filter((f) => f.endsWith(".js"))
      .map((f) => `assets/${f}`);
    const e = size([entry]);
    const s = size(startup);
    return {
      entryFile: entry,
      entryRawKB: e.raw / 1024,
      entryGzipKB: e.gzip / 1024,
      startupChunks: startup.size,
      startupRawKB: s.raw / 1024,
      startupGzipKB: s.gzip / 1024,
      allChunks: all.length,
      allRawKB: size(all).raw / 1024,
    };
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
}

// --- Cold start -----------------------------------------------------------------------------

/** First contentful and largest contentful paint, in ms after the page's time origin. */
const PAINTS = `new Promise((done) => {
  let lcp = null;
  const o = new PerformanceObserver((list) => {
    for (const e of list.getEntries()) lcp = e.startTime;
  });
  o.observe({ type: "largest-contentful-paint", buffered: true });
  setTimeout(() => {
    o.disconnect();
    done({
      origin: performance.timeOrigin,
      fcp: performance.getEntriesByName("first-contentful-paint")[0]?.startTime ?? null,
      lcp,
    });
  }, 200);
})`;

/** One start of the app; with `tabs`, waits until that many tabs are restored. */
async function coldStart(tabs) {
  const app = await launch();
  try {
    const count = () =>
      app.cdp.ev(`document.querySelectorAll('${TAB_SEL}').length`);
    await until(
      "the app's first screen",
      () => app.cdp.ev(`!!document.querySelector('${CONN_SEL}')`),
      60_000,
    );
    if (tabs) {
      await until(`${tabs} restored tabs`, async () => (await count()) >= tabs)
        // A smaller count would compare unlike starts.
        .catch(async (e) => {
          throw new Error(`${e.message} (${await count()} restored)`);
        });
    }
    // Restored editors and key values may still paint something larger.
    await sleep(2000);
    const p = await app.cdp.ev(PAINTS);
    if (p.fcp === null || p.lcp === null) {
      throw new Error("the page reported no paint entries");
    }
    await sleep(Math.max(0, p.origin + p.lcp + 5000 - now()));
    const heap = await app.cdp.send("Runtime.getHeapUsage");
    const ws = workingSet(app.child.pid);
    const dom = await app.cdp.ev(`({
      tabs: document.querySelectorAll('${TAB_SEL}').length,
      editors: document.querySelectorAll(".monaco-editor").length,
    })`);
    return {
      spawnToOriginMs: p.origin - app.start,
      fcpMs: p.fcp,
      lcpMs: p.lcp,
      spawnToFcpMs: p.origin + p.fcp - app.start,
      spawnToLcpMs: p.origin + p.lcp - app.start,
      jsHeapMB: heap.usedSize / 2 ** 20,
      workingSetMB: ws.bytes / 2 ** 20,
      processes: ws.count,
      tabs: dom.tabs,
      monacoEditors: dom.editors,
    };
  } finally {
    await kill(app);
  }
}

async function coldStarts(tabs) {
  const runs = [];
  for (let i = 0; i < RUNS; i++) {
    runs.push(await coldStart(tabs));
    console.log(`  run ${i + 1}/${RUNS} done`);
  }
  return { median: medians(runs), runs };
}

/** Counts the IPC calls by command: Tauri sends each one as a fetch to the ipc.localhost protocol. */
const IPC_COUNTER = `(() => {
  const calls = (window.__perfIpc = {});
  const original = window.fetch;
  window.fetch = function (input, init) {
    const url = String(input instanceof Request ? input.url : input);
    const m = /^https?:\\/\\/ipc\\.localhost\\/([^?]*)/.exec(url);
    if (m) {
      const cmd = decodeURIComponent(m[1]);
      calls[cmd] = (calls[cmd] ?? 0) + 1;
    }
    return original.call(this, input, init);
  };
})();`;

/** IPC calls during a start with the restored tabs, counted on a reload of a running app. */
async function restoreIpc() {
  return withApp(async ({ cdp }) => {
    await cdp.send("Page.enable");
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
      source: IPC_COUNTER,
    });
    await cdp.send("Page.reload");
    await until("the reloaded tabs", () =>
      cdp.ev(
        `!!window.__perfIpc && document.querySelectorAll('${TAB_SEL}').length >= 15`,
      ),
    );
    await sleep(3000);
    const calls = await cdp.ev("window.__perfIpc");
    const total = Object.values(calls).reduce((a, b) => a + b, 0);
    return {
      ipcCalls: total || null,
      byCommand: Object.fromEntries(
        Object.entries(calls).sort((a, b) => b[1] - a[1]),
      ),
    };
  });
}

// --- Re-renders -----------------------------------------------------------------------------

/**
 * A React DevTools stand-in: React calls it on every commit. A fiber rendered in a commit when it
 * is new or has PerformedWork (flags & 1); a subtree whose child pointer did not change was not
 * visited, so its old flags are skipped.
 */
const RENDER_HOOK = `(() => {
  const perf = (window.__perf = { commits: 0, rendered: 0, names: {}, first: null, last: null, frame: null, input: null, armed: false });
  const COMPONENTS = new Set([0, 1, 11, 14, 15]); // function, class, forwardRef, memo, simple memo
  const nameOf = (f) => {
    let t = f.type;
    if (t && t.type) t = t.type;
    if (t && t.render) t = t.render;
    return (t && (t.displayName || t.name)) || "anonymous";
  };
  const count = (top) => {
    let n = 0;
    const stack = [top];
    while (stack.length > 0) {
      const f = stack.pop();
      const old = f.alternate;
      if (COMPONENTS.has(f.tag) && (old === null || (f.flags & 1) === 1)) {
        n++;
        const name = nameOf(f);
        perf.names[name] = (perf.names[name] ?? 0) + 1;
      }
      if (f.child && (old === null || f.child !== old.child)) {
        for (let c = f.child; c; c = c.sibling) stack.push(c);
      }
    }
    return n;
  };
  window.__REACT_DEVTOOLS_GLOBAL_HOOK__ = {
    supportsFiber: true,
    renderers: new Map(),
    inject(renderer) {
      const id = this.renderers.size + 1;
      this.renderers.set(id, renderer);
      return id;
    },
    onCommitFiberRoot(_id, root) {
      perf.commits++;
      perf.rendered += count(root.current);
      perf.last = performance.now();
      requestAnimationFrame(() => {
        perf.frame = performance.now();
      });
    },
    onCommitFiberUnmount() {},
    onPostCommitFiberRoot() {},
    checkDCE() {},
  };
  for (const type of ["pointerdown", "pointermove", "mousedown", "keydown"]) {
    addEventListener(type, (e) => {
      if (perf.armed && perf.first === null) perf.first = e.timeStamp;
    }, true);
  }
  // Each key press and click, from the input to the paint that follows it (in steps of 8 ms).
  new PerformanceObserver((list) => {
    for (const e of list.getEntries()) {
      if (perf.first !== null && e.startTime >= perf.first) perf.input = Math.max(perf.input ?? 0, e.duration);
    }
  }).observe({ type: "event", durationThreshold: 16 });
  perf.reset = () =>
    Object.assign(perf, { commits: 0, rendered: 0, names: {}, first: null, last: null, frame: null, input: null, armed: true });
})();`;

async function metrics(cdp) {
  const { metrics: list } = await cdp.send("Performance.getMetrics");
  return Object.fromEntries(list.map((m) => [m.name, m.value]));
}

/** Runs one interaction and reports what React did for it. */
async function interaction(cdp, act) {
  await cdp.ev("window.__perf.reset()");
  const before = await metrics(cdp);
  await act();
  await cdp.ev(
    "window.__perf.armed = false; window.__perf.end = performance.now()",
  );
  // Done once nothing has committed for 500 ms (key values and listings arrive over IPC).
  await until(
    "the app to go quiet",
    () =>
      cdp.ev(
        "performance.now() - Math.max(window.__perf.end, window.__perf.last ?? 0) > 500",
      ),
    15_000,
  );
  const after = await metrics(cdp);
  const r = await cdp.ev(`({
    commits: window.__perf.commits,
    rendered: window.__perf.rendered,
    wallMs: window.__perf.first === null || window.__perf.frame === null ? null : window.__perf.frame - window.__perf.first,
    inputMs: window.__perf.input,
    top: Object.entries(window.__perf.names).sort((a, b) => b[1] - a[1]).slice(0, 8),
  })`);
  return {
    commits: r.commits,
    componentsRendered: r.rendered,
    scriptMs: (after.ScriptDuration - before.ScriptDuration) * 1000,
    taskMs: (after.TaskDuration - before.TaskDuration) * 1000,
    wallMs: r.wallMs,
    inputMs: r.inputMs,
    topComponents: Object.fromEntries(r.top),
  };
}

/** The center of the element `find` (a JS expression) returns, scrolled into view. */
async function center(cdp, find) {
  const p = await cdp.ev(`(() => {
    const el = ${find};
    if (!el) return null;
    el.scrollIntoView({ block: "nearest" });
    const r = el.getBoundingClientRect();
    return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
  })()`);
  if (!p) throw new Error(`no element for ${find}`);
  return p;
}

const mouse = (cdp, type, { x, y }, buttons) =>
  cdp.send("Input.dispatchMouseEvent", {
    type,
    x,
    y,
    button: "left",
    buttons,
    clickCount: type === "mouseMoved" ? 0 : 1,
  });

async function click(cdp, find) {
  const at = await center(cdp, find);
  await mouse(cdp, "mousePressed", at, 1);
  await mouse(cdp, "mouseReleased", at, 0);
}

async function key(cdp, k, code, vk, text) {
  const base = { key: k, code, windowsVirtualKeyCode: vk };
  await cdp.send("Input.dispatchKeyEvent", {
    type: "keyDown",
    ...base,
    ...(text && { text, unmodifiedText: text }),
  });
  await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", ...base });
}

const KEY_ROW = (name) =>
  `[...document.querySelectorAll("button.row-main")].find((b) => b.title.startsWith(${JSON.stringify(`${name}\n`)}))`;

/** Runs `body` in the page with the open `perf` folder's `list` of keys and its `rowHeight`: the tree only holds the rows near the viewport. */
const keyList = (body) => `(() => {
  const folder = document.querySelector('button.row-main[title="perf:*"]');
  const list = folder.closest("li").querySelector("ul");
  const rowHeight = folder.parentElement.getBoundingClientRect().height;
  ${body}
})()`;

async function renders() {
  return withApp(async ({ cdp }) => {
    await cdp.send("Page.enable");
    await cdp.send("Performance.enable");
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
      source: RENDER_HOOK,
    });
    await cdp.send("Page.reload");
    await until("the reloaded app", () =>
      cdp.ev(`!!window.__perf && !!document.querySelector('${CONN_SEL}')`),
    );
    await sleep(1000);
    const mount = await cdp.ev("window.__perf.rendered");
    if (!(mount > 0)) {
      throw new Error("React did not report commits to the hook");
    }

    // The perf Redis database open with all its keys listed.
    await click(
      cdp,
      `document.querySelector('li[data-id="${connIds["perf-redis"]}"] .row-main')`,
    );
    await until("the perf: key folder", () =>
      cdp.ev(`!!document.querySelector('button.row-main[title="perf:*"]')`),
    );
    await click(
      cdp,
      `document.querySelector('button.row-main[title="perf:*"]')`,
    );
    await until(`${REDIS_KEYS} key rows`, () =>
      cdp.ev(
        keyList(
          `return list.getBoundingClientRect().height > ${REDIS_KEYS - 1} * rowHeight;`,
        ),
      ),
    );
    await sleep(1000);

    const bar = await center(
      cdp,
      `document.querySelector("aside + .splitter")`,
    );
    // Out and back, so the sidebar ends as wide as it started.
    const drag = await interaction(cdp, async () => {
      await mouse(cdp, "mousePressed", bar, 1);
      for (let i = 1; i <= 30; i++) {
        await sleep(INPUT_GAP_MS);
        const dx = 4 * (i <= 15 ? i : 30 - i);
        await mouse(cdp, "mouseMoved", { x: bar.x + dx, y: bar.y }, 1);
      }
      await mouse(cdp, "mouseReleased", bar, 0);
    });

    // Its row exists once the list is scrolled to its place.
    await cdp.ev(
      keyList(
        `list.closest(".tree-scroll").scrollBy(0, list.getBoundingClientRect().top + 2499 * rowHeight - innerHeight / 2);`,
      ),
    );
    const target = KEY_ROW("perf:2500");
    await until("the row of perf:2500", () => cdp.ev(`!!${target}`));
    await center(cdp, target);
    await sleep(300);
    const keyClick = await interaction(cdp, () => click(cdp, target));

    await click(cdp, `document.querySelector(".tree-filter input")`);
    await sleep(300);
    const filter = await interaction(cdp, async () => {
      for (const ch of "per") {
        await key(
          cdp,
          ch,
          `Key${ch.toUpperCase()}`,
          ch.toUpperCase().charCodeAt(0),
          ch,
        );
        await sleep(INPUT_GAP_MS);
      }
    });
    await key(cdp, "Escape", "Escape", 27);

    return { mountComponents: mount, drag, keyClick, filter };
  });
}

// --- MongoDB and SQLite IPC -----------------------------------------------------------------

/** `execute_script` with a find, as `api.executeScript` sends it; the backend's page cap applies. */
async function mongo() {
  return withApp(async ({ cdp }) => {
    const id = connIds["perf-mongo"];
    await cdp.invoke("connect_session", { id });
    const runs = [];
    let last = null;
    for (let i = 0; i < RUNS; i++) {
      const { ms, value } = await cdp.timedInvoke("execute_script", {
        id,
        requestId: `perf-mongo-${i}`,
        statements: ["db.docs.find({})"],
        database: "dbique_perf",
        options: { continueOnError: false, pageSize: MONGO_DOCS, page: 0 },
      });
      const outcome = value.outcomes[0];
      if (outcome?.status !== "ok") {
        throw new Error(`Mongo find failed: ${JSON.stringify(outcome?.error)}`);
      }
      runs.push(ms);
      last = value;
    }
    const result = last.outcomes[0].result;
    const bytes = (v) => Buffer.byteLength(JSON.stringify(v));
    const total = bytes(last);
    return {
      documents: result.documents.length,
      resultKB: total / 1024,
      documentsShare: bytes(result.documents) / total,
      rowsShare: bytes(result.rows) / total,
      roundTripMs: median(runs),
      runsMs: runs,
    };
  });
}

/** 10 `SELECT 1` runs through `sqlite_run_script`, as `api.sqliteRunScript` sends them. */
async function sqlite() {
  return withApp(async ({ cdp }) => {
    const out = {};
    for (const name of ["perf-sqlite", "perf-sqlite-small"]) {
      const runs = [];
      for (let i = 0; i < 10; i++) {
        const { ms, value } = await cdp.timedInvoke("sqlite_run_script", {
          id: connIds[name],
          requestId: `perf-sqlite-${i}`,
          statements: ["SELECT 1"],
          options: { continueOnError: false, pageSize: 100, page: 0 },
          setup: { schema: null, keep: null, resumed: false },
        });
        if (value.outcomes[0]?.status !== "ok") {
          throw new Error(`${name}: SELECT 1 failed`);
        }
        runs.push(ms);
      }
      out[name] = { medianMs: median(runs), runsMs: runs };
    }
    return out;
  });
}

// --- Output ---------------------------------------------------------------------------------

function fmt(v) {
  if (typeof v === "number") {
    if (Number.isInteger(v)) return String(v);
    return v < 1 ? v.toFixed(3) : v.toFixed(1);
  }
  if (Array.isArray(v)) return v.map(fmt).join(" ");
  if (v && typeof v === "object") {
    return Object.entries(v)
      .map(([k, n]) => `${k}:${n}`)
      .join(" ");
  }
  return String(v);
}

function table(results) {
  const rows = [];
  const walk = (prefix, value) => {
    for (const [k, v] of Object.entries(value)) {
      if (k === "runs") continue;
      const name = prefix ? `${prefix}.${k}` : k;
      // Per-name counts print on one line.
      const counts = k === "topComponents" || k === "byCommand";
      if (v && typeof v === "object" && !Array.isArray(v) && !counts) {
        walk(name, v);
      } else rows.push([name, fmt(v)]);
    }
  };
  walk("", results);
  const width = Math.max(...rows.map(([n]) => n.length));
  return rows.map(([n, v]) => `${n.padEnd(width)}  ${v}`).join("\n");
}

async function main() {
  if (opt.clean) {
    await clean();
    return;
  }
  const want = (s) => only.includes(s);
  const results = {};
  if (want("bundle")) {
    console.log("bundle: vite build");
    results.bundle = bundle();
  }
  if (only.some((s) => ["restore", "renders"].includes(s))) seedRedis();
  if (want("mongo")) seedMongo();
  if (want("startup")) {
    console.log("startup: no saved tabs");
    await prepare(false);
    results.startup = await coldStarts(0);
  }
  if (want("restore")) {
    console.log("restore: 15 saved tabs");
    await prepare(true);
    results.restore = await coldStarts(15);
    Object.assign(results.restore, await restoreIpc());
  }
  // The rest starts with no saved tabs, so earlier sections do not change what they measure.
  if (want("renders") || want("mongo") || want("sqlite")) await prepare(false);
  if (want("renders")) {
    console.log("renders");
    results.renders = await renders();
  }
  if (want("mongo")) {
    console.log("mongo");
    results.mongo = await mongo();
  }
  if (want("sqlite")) {
    console.log("sqlite");
    results.sqlite = await sqlite();
  }

  console.log(`\n${table(results)}`);
  if (opt.out) {
    const report = {
      date: new Date().toISOString(),
      machine: {
        cpu: os.cpus()[0]?.model.trim(),
        threads: os.availableParallelism(),
        ramGB: Math.round(os.totalmem() / 2 ** 30),
        os: `${os.version()} ${os.release()}`,
      },
      exe: opt.exe,
      runs: RUNS,
      results,
    };
    writeFileSync(opt.out, `${JSON.stringify(report, null, 2)}\n`);
    console.log(`\nwrote ${opt.out}`);
  }
}

await main();
