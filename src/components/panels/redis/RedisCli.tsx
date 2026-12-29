import {
  type KeyboardEvent,
  memo,
  type ReactNode,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { api } from "../../../lib/api";
import { commandDocsOf } from "../../../lib/complete/cache";
import type { PanelFont } from "../../../lib/fonts";
import { onHistoryCleared, recordHistory } from "../../../lib/history";
import type { Host } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { actionOf, keysOf, pressed, tip, useKeymap } from "../../../lib/keymap";
import { openKeyNamed } from "../../../lib/openKey";
import { confirmWrite } from "../../../lib/protect";
import {
  CHOICES,
  commonPrefix,
  inCase,
  prefixPattern,
  suggestAt,
  type Target,
  targetAt,
} from "../../../lib/redisCli/complete";
import {
  type Browse,
  newer,
  older,
  remember,
  search,
} from "../../../lib/redisCli/history";
import { commandsOf } from "../../../lib/redisCli/lines";
import {
  countItems,
  formatReply,
  isKeyName,
  type Line,
  replyToResult,
  tableReply,
} from "../../../lib/redisCli/reply";
import {
  type Request,
  setCliInput,
  takeRequests,
  useCliTab,
} from "../../../lib/redisCli/store";
import {
  addPage,
  blank,
  COLLAPSE,
  type Entry,
  executedNote,
  isClear,
  noteEntry,
  patchEntry,
  pushEntry,
} from "../../../lib/redisCli/transcript";
import type { CommandDoc, CommandInfo, Connection } from "../../../lib/types";
import { redisArg, toAppError } from "../../../lib/util";
import { EditorHeader, HistoryToggle } from "../../EditorHeader";
import { IconButton } from "../../Icon";
import { ResultGrid } from "../../results/ResultGrid";

/** Stands in a hint for an action that has no shortcut. */
const DASH = "–";

/** The Redis query tab: a transcript of commands and replies, and the line to type the next. */
export const RedisCli = memo(function RedisCli({
  tabId,
  conn,
  db,
  hidden,
  font,
  onDb,
  onRan,
  host,
  historyOpen,
  onToggleHistory,
  history,
}: {
  tabId: string;
  conn: Connection;
  /** The tab's database: the prompt. */
  db: string;
  hidden: boolean;
  /** The results font, for "Show as table". */
  font: PanelFont;
  /** The header's database chip picked `db` for the tab. */
  onDb: (tabId: string, db: string) => void;
  /** A command ran in `at`: what it did to keys and to the tab's database (`SELECT`). */
  onRan: (tabId: string, at: string, info: CommandInfo) => void;
  host: Host;
  /** Whether the history panel is open: the header's History toggle is pressed. */
  historyOpen: boolean;
  onToggleHistory: () => void;
  /** The query history panel beside the CLI, when it is open. */
  history?: ReactNode;
}) {
  const tr = useT();
  useKeymap();
  const tab = useCliTab(tabId);
  const [entries, setEntries] = useState<Entry[]>([]);
  const [busy, setBusy] = useState(false);
  // Mutable state that must not re-render: the history and where ↑/↓ stands in it.
  const [hist] = useState(() => ({
    list: [] as string[],
    browse: null as Browse | null,
  }));
  // ↑/↓ start from the connection's recorded history (newest last); commands typed before it
  // arrives stay after it.
  // biome-ignore lint/correctness/useExhaustiveDependencies: loaded once per tab; hist is a stable box.
  useEffect(() => {
    // Earlier versions kept the CLI's commands, passwords included, in localStorage.
    localStorage.removeItem(`dbique.redis.history.${conn.id}`);
    api.historyList(conn.id).then(
      (es) => {
        hist.list = [...es.map((e) => e.statement).reverse(), ...hist.list];
      },
      () => {},
    );
  }, [conn.id]);
  // Clearing the history in the panel forgets what ↑ recalls too.
  useEffect(
    () =>
      onHistoryCleared((id) => {
        if (id !== conn.id) return;
        hist.list = [];
        hist.browse = null;
      }),
    [conn.id, hist],
  );
  const [reverse, setReverse] = useState<{ query: string; at: number } | null>(
    null,
  );
  const [menu, setMenu] = useState<Menu | null>(null);
  // The server's commands; empty until they arrive, and when the server does not tell.
  const [docs, setDocs] = useState<CommandDoc[]>([]);
  const docsAsked = useRef(false);
  // The input as the user's last keystroke left it: what is listed while typing belongs to it.
  const [typing, setTyping] = useState<{ text: string; caret: number } | null>(
    null,
  );
  const listId = useId();
  const input = useRef<HTMLTextAreaElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  // The database the next command runs in. It follows a SELECT at once, before the tab's db prop does.
  const dbNow = useRef(db);
  useEffect(() => {
    dbNow.current = db;
  }, [db]);
  const running = useRef(false);
  const nextId = useRef(0);
  const caret = useRef<number | null>(null);
  const text = tab.input;
  const setText = (value: string, at = value.length) => {
    setTyping(null);
    caret.current = at;
    setCliInput(tabId, value);
  };

  useLayoutEffect(() => {
    if (caret.current !== null && input.current) {
      input.current.setSelectionRange(caret.current, caret.current);
      caret.current = null;
    }
  });
  const last = entries[entries.length - 1];
  // biome-ignore lint/correctness/useExhaustiveDependencies: scrolls when an entry is added or finishes, not on every change of the transcript (Load more keeps the place).
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [entries.length, last?.state]);
  // Shown again, or text put in by the app: the keyboard goes to the input.
  // biome-ignore lint/correctness/useExhaustiveDependencies: tab.focus is the signal.
  useEffect(() => {
    if (!hidden) input.current?.focus();
  }, [hidden, tab.focus]);

  /** Runs one command; false when it failed. */
  const runLine = async (line: string): Promise<boolean> => {
    const id = nextId.current++;
    const at = dbNow.current;
    const started = Date.now();
    setEntries((es) => pushEntry(es, blank(id, line, at)));
    // The backend leaves out commands that carry a password and honours "record history".
    const record = (error: string | null) =>
      recordHistory(conn.id, [
        {
          at: started,
          db: at,
          statement: line,
          durationMs: Date.now() - started,
          ok: error === null,
          error,
          rows: null,
          affected: null,
        },
      ]);
    try {
      const out = await api.redisCli(conn.id, line, at);
      record(null);
      // The connection works: ask again for what an earlier failure or an edit of it took away.
      void loadDocs();
      setEntries((es) => patchEntry(es, id, (e) => addPage(e, out)));
      // What it did to the tab's database and the sidebar's keys; a failed lookup only skips that.
      const info = await api.redisCommandInfo(line).catch(() => null);
      if (info) {
        if (info.select !== null) dbNow.current = info.select;
        onRan(tabId, at, info);
      }
      return true;
    } catch (e) {
      const message = toAppError(e).message;
      record(message.split(/\r?\n/, 1)[0]);
      setEntries((es) =>
        patchEntry(es, id, (x) => ({ ...x, state: "error", error: message })),
      );
      return false;
    }
  };

  /** Runs the commands of `source` one by one, stopping at the first error. */
  const submit = async (source: string) => {
    const lines = commandsOf(source);
    if (lines.length === 0 || running.current) return;
    if (conn.production) {
      // The server's write test reads one command; ask about every line so none slips by.
      const writes: string[] = [];
      for (const l of lines) {
        if (isClear(l)) continue;
        if (await api.classifyWrite(conn.kind, l).catch(() => true)) {
          writes.push(l);
        }
      }
      if (writes.length > 0 && !(await confirmWrite(host, conn, writes))) {
        return;
      }
    }
    running.current = true;
    setBusy(true);
    hist.browse = null;
    for (const l of lines) hist.list = remember(hist.list, l);
    setCliInput(tabId, "");
    setMenu(null);
    for (let i = 0; i < lines.length; i++) {
      if (isClear(lines[i])) {
        setEntries([]);
      } else if (!(await runLine(lines[i]))) {
        const left = lines.slice(i + 1).filter((l) => !isClear(l)).length;
        if (left > 0) {
          const id = nextId.current++;
          setEntries((es) =>
            pushEntry(es, noteEntry(id, tr("rediscli.skipped", { n: left }))),
          );
        }
        break;
      }
    }
    running.current = false;
    setBusy(false);
    input.current?.focus();
    // Runs the app asked for while this one was going.
    const next = queued.current.shift();
    if (next !== undefined) void submit(next);
  };

  // What the app asked of the CLI: run a command (a menu's read), show an outside result (an AI Run card).
  const queued = useRef<string[]>([]);
  const requests = tab.requests;
  // biome-ignore lint/correctness/useExhaustiveDependencies: only new requests matter.
  useEffect(() => {
    if (requests.length === 0) return;
    for (const r of takeRequests(tabId)) void serve(r);
  }, [requests]);
  const serve = async (r: Request) => {
    if (r.kind === "run") {
      if (running.current) queued.current.push(r.text);
      else await submit(r.text);
      return;
    }
    const id = nextId.current++;
    setEntries((es) =>
      pushEntry(es, {
        ...blank(id, r.text, r.db),
        state: r.error ? "error" : "done",
        error: r.error?.message,
        result: r.result,
        table: true,
      }),
    );
    if (r.error) return;
    // The sidebar learns what it did to keys, as for a typed command. The run's SELECT did not
    // move this tab, so it is dropped.
    const info = await api.redisCommandInfo(r.text).catch(() => null);
    if (info) onRan(tabId, r.db, { ...info, select: null });
  };

  const loadMore = useCallback(
    async (e: Entry) => {
      if (e.more === null || e.loading) return;
      const patch = (change: (x: Entry) => Entry) =>
        setEntries((es) => patchEntry(es, e.id, change));
      patch((x) => ({ ...x, loading: true }));
      try {
        const out = await api.redisCli(conn.id, e.line, e.db, e.more);
        patch((x) => ({ ...addPage(x, out), expanded: true }));
      } catch (err) {
        host.notify(toAppError(err).message, "error");
        patch((x) => ({ ...x, loading: false }));
      }
    },
    [conn.id, host],
  );
  const change = useCallback(
    (id: number, patch: Partial<Entry>) =>
      setEntries((es) => patchEntry(es, id, (x) => ({ ...x, ...patch }))),
    [],
  );
  const openKey = useCallback(
    (db: string, name: string) => openKeyNamed(conn, db, name, host),
    [conn, host],
  );

  // --- Completion ---

  /** The server's commands, asked once per connection; none when it cannot be reached. */
  const loadDocs = () => {
    docsAsked.current = true;
    return commandDocsOf(conn.id).then(
      (found) => {
        setDocs(found);
        return found;
      },
      () => [],
    );
  };

  const keysStarting = async (prefix: string): Promise<string[]> => {
    try {
      const out = await api.redisCli(
        conn.id,
        `KEYS ${redisArg(prefixPattern(prefix))}`,
        dbNow.current,
      );
      const keys =
        out.reply.t === "array"
          ? out.reply.v.flatMap((r) => (r.t === "bulk" && !r.bin ? [r.v] : []))
          : [];
      return keys.sort().slice(0, CHOICES);
    } catch {
      return [];
    }
  };

  /** Puts `word` in place of the target, the caret after it. */
  const fill = (value: string, target: Target, word: string) =>
    setText(
      value.slice(0, target.start) + word + value.slice(target.end),
      target.start + word.length,
    );

  const complete = async (el: HTMLTextAreaElement) => {
    // A menu is open: Tab walks through its items.
    if (menu) {
      const index = (menu.index + 1) % menu.items.length;
      const word = wordFor(menu.target.kind, menu.items[index], menu.typed);
      setMenu({
        ...menu,
        index,
        target: { ...menu.target, end: menu.target.start + word.length },
      });
      fill(el.value, menu.target, word);
      return;
    }
    const value = el.value;
    const at = el.selectionStart;
    let target = targetAt(value, at, docs);
    // A command name needs no server; what comes after it is the server's to say.
    if (docs.length === 0 && target?.kind !== "command") {
      target = targetAt(value, at, await loadDocs());
    }
    if (!target) return;
    const items =
      target.kind === "key" ? await keysStarting(target.prefix) : target.items;
    // Typed on while the server was asked: the target is no longer there.
    if (items.length === 0 || el.value !== value) return;
    const typed = value.slice(target.start, target.end);
    // One candidate completes the word; several complete what they share, if anything, and list
    // the rest.
    const shared = commonPrefix(items);
    let word = typed;
    if (items.length === 1) word = `${wordFor(target.kind, shared, typed)} `;
    else if (shared !== "") word = wordFor(target.kind, shared, typed);
    fill(value, target, word);
    if (items.length > 1) {
      setMenu({
        target: { ...target, end: target.start + word.length },
        items,
        index: -1,
        typed,
      });
    }
  };

  // What is listed above the input: Tab's candidates, or else what fits the word being typed.
  let list = menu;
  if (!list && !reverse && typing && typing.text === text) {
    const target = suggestAt(text, typing.caret, docs);
    if (target) {
      const typed = text.slice(target.start, target.end);
      list = { target, items: target.items, index: -1, typed };
    }
  }
  const closeList = () => {
    setMenu(null);
    setTyping(null);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    // Enter that ends a Korean/Japanese composition belongs to the IME.
    if (e.nativeEvent.isComposing) return;
    const el = e.currentTarget;
    // The keymap says what the key does; an unclaimed key types as usual.
    const action = actionOf(e, "redis");
    if (action === "redis.complete") {
      e.preventDefault();
      void complete(el);
      return;
    }
    if (e.key === "Escape" && list) {
      e.preventDefault();
      closeList();
      return;
    }
    if (menu && e.key !== "Shift") setMenu(null);
    // Only a bare arrow also moves the caret; with a modifier the key is the user's own.
    const bare = !(e.ctrlKey || e.altKey || e.metaKey || e.shiftKey);
    if (action === "redis.run") {
      e.preventDefault();
      closeList();
      void submit(el.value);
    } else if (action === "redis.newline") {
      e.preventDefault();
      const at = el.selectionStart;
      setText(
        `${el.value.slice(0, at)}\n${el.value.slice(el.selectionEnd)}`,
        at + 1,
      );
    } else if (action === "redis.clear") {
      e.preventDefault();
      setEntries([]);
    } else if (action === "redis.searchHistory") {
      e.preventDefault();
      closeList();
      setReverse({ query: "", at: -1 });
    } else if (
      action === "redis.historyPrev" &&
      (!bare ||
        (el.selectionStart === el.selectionEnd &&
          !el.value.slice(0, el.selectionStart).includes("\n")))
    ) {
      const r = older(hist.list, hist.browse, el.value);
      if (r) {
        e.preventDefault();
        hist.browse = r.browse;
        setText(r.text);
      }
    } else if (
      action === "redis.historyNext" &&
      (!bare ||
        (el.selectionStart === el.selectionEnd &&
          !el.value.slice(el.selectionEnd).includes("\n")))
    ) {
      const r = newer(hist.list, hist.browse);
      if (r) {
        e.preventDefault();
        hist.browse = r.browse;
        setText(r.text);
      }
    }
  };

  const closeReverse = () => {
    setReverse(null);
    input.current?.focus();
  };
  const found = reverse && reverse.at >= 0 ? hist.list[reverse.at] : null;

  const rows = Math.min(8, text.split("\n").length);
  return (
    <div className="query-pane" hidden={hidden}>
      <div className="query-main">
        <div className="editor-card">
          <EditorHeader
            conn={conn}
            db={`db${db}`}
            picker={{ host, busy, onPick: (name) => onDb(tabId, name) }}
          >
            {busy && (
              <span className="result-status" role="status">
                {tr("rediscli.running")}
              </span>
            )}
            <IconButton
              icon="clear"
              label={tip(tr("rediscli.clearTip"), "redis.clear")}
              onClick={() => setEntries([])}
            />
            <HistoryToggle open={historyOpen} onToggle={onToggleHistory} />
          </EditorHeader>
          <div className="redis-cli">
            {/* biome-ignore lint/a11y/noStaticElementInteractions: a click hands the keyboard to the input, which keyboard users already have. */}
            <div
              className="cli-transcript"
              ref={scroller}
              onMouseUp={() => {
                if (window.getSelection()?.isCollapsed) input.current?.focus();
              }}
            >
              {entries.length === 0 && (
                <p className="cli-hint">
                  {tr("rediscli.keys", {
                    prev: keysOf("redis.historyPrev") || DASH,
                    next: keysOf("redis.historyNext") || DASH,
                    search: keysOf("redis.searchHistory") || DASH,
                    complete: keysOf("redis.complete") || DASH,
                    clear: keysOf("redis.clear") || DASH,
                  })}
                </p>
              )}
              {entries.map((e) => (
                <CliEntry
                  key={e.id}
                  entry={e}
                  font={font}
                  onMore={loadMore}
                  onChange={change}
                  onKey={openKey}
                />
              ))}
            </div>
            {reverse && (
              <div className="cli-search">
                <span className="cli-dim">({tr("rediscli.search")})</span>
                <input
                  className="cli-search-input"
                  // biome-ignore lint/a11y/noAutofocus: the search opens on Ctrl+R and takes the keyboard.
                  autoFocus
                  value={reverse.query}
                  placeholder={tr("rediscli.searchPlaceholder")}
                  onChange={(e) =>
                    setReverse({
                      query: e.target.value,
                      at: search(hist.list, e.target.value, hist.list.length),
                    })
                  }
                  onKeyDown={(e) => {
                    if (e.nativeEvent.isComposing) return;
                    if (e.key === "Escape") {
                      e.preventDefault();
                      closeReverse();
                    } else if (e.key === "Enter") {
                      e.preventDefault();
                      if (found !== null) setText(found);
                      closeReverse();
                    } else if (pressed(e, "redis.searchHistory", "redis")) {
                      e.preventDefault();
                      const at = search(hist.list, reverse.query, reverse.at);
                      if (at >= 0) setReverse({ ...reverse, at });
                    }
                  }}
                />
                <code className="cli-found">
                  {found ?? (reverse.query ? tr("rediscli.noMatch") : "")}
                </code>
              </div>
            )}
            <div className="cli-input">
              {list && (
                <div
                  id={listId}
                  role="listbox"
                  className="cli-menu"
                  aria-label={tr("rediscli.completions")}
                >
                  {list.items.map((item, i) => (
                    <button
                      key={item}
                      id={`${listId}-${i}`}
                      type="button"
                      role="option"
                      className="cli-choice"
                      aria-selected={i === list.index}
                      // The keyboard stays in the input, where Tab walks the list.
                      tabIndex={-1}
                      onMouseDown={(e) => e.preventDefault()}
                      onClick={() => {
                        const { target, typed } = list;
                        fill(
                          text,
                          target,
                          `${wordFor(target.kind, item, typed)} `,
                        );
                        setMenu(null);
                      }}
                    >
                      {item}
                    </button>
                  ))}
                </div>
              )}
              <span className="cli-prompt">db{db}&gt;</span>
              <textarea
                className="cli-textarea"
                ref={input}
                value={text}
                rows={rows}
                spellCheck={false}
                autoCapitalize="off"
                autoCorrect="off"
                placeholder={tr("rediscli.placeholder", {
                  run: keysOf("redis.run") || DASH,
                  newline: keysOf("redis.newline") || DASH,
                })}
                aria-label={tr("rediscli.title")}
                aria-autocomplete="list"
                aria-controls={list ? listId : undefined}
                aria-activedescendant={
                  list && list.index >= 0
                    ? `${listId}-${list.index}`
                    : undefined
                }
                onChange={(e) => {
                  const el = e.target;
                  // Not a paste, an undo or an IME composition.
                  const typed = /^(insertText|deleteContent|deleteWord)/.test(
                    (e.nativeEvent as InputEvent).inputType,
                  );
                  setMenu(null);
                  setTyping(
                    typed ? { text: el.value, caret: el.selectionStart } : null,
                  );
                  setCliInput(tabId, el.value);
                  if (typed && !docsAsked.current) void loadDocs();
                }}
                onSelect={(e) => {
                  // The caret left the word the list is for.
                  if (typing && e.currentTarget.selectionStart !== typing.caret)
                    setTyping(null);
                }}
                onKeyDown={onKeyDown}
                onPaste={(e) => {
                  // Several commands pasted at once run one by one, as in a terminal.
                  const pasted = e.clipboardData.getData("text");
                  if (commandsOf(pasted).length < 2) return;
                  e.preventDefault();
                  const el = e.currentTarget;
                  void submit(
                    el.value.slice(0, el.selectionStart) +
                      pasted +
                      el.value.slice(el.selectionEnd),
                  );
                }}
              />
            </div>
          </div>
        </div>
      </div>
      {history}
    </div>
  );
});

/** The candidates listed above the input. */
interface Menu {
  target: Target;
  items: string[];
  /** The one Tab put in the input; -1: none yet. */
  index: number;
  /** What was typed before the first Tab: a lowercase command keeps its case. */
  typed: string;
}

/** A completion as it goes into the input: a key is quoted when it needs it, a command keeps the case being typed. */
function wordFor(kind: Target["kind"], name: string, typed = ""): string {
  return kind === "key" ? redisArg(name) : inCase(typed, name);
}

const CliEntry = memo(function CliEntry({
  entry,
  font,
  onMore,
  onChange,
  onKey,
}: {
  entry: Entry;
  font: PanelFont;
  onMore: (entry: Entry) => void;
  onChange: (id: number, patch: Partial<Entry>) => void;
  onKey: (db: string, name: string) => void;
}) {
  const tr = useT();
  const last = entry.parts[entry.parts.length - 1];
  const limit = entry.expanded ? Number.POSITIVE_INFINITY : COLLAPSE;
  const shown = useMemo(
    () => entry.parts.map((p) => formatReply(p.reply, limit)),
    [entry.parts, limit],
  );
  const grid = useMemo(
    () =>
      entry.result ??
      (entry.table && last
        ? replyToResult(tableReply(last.reply, entry.line), entry.elapsedMs)
        : null),
    [entry.result, entry.table, last, entry.line, entry.elapsedMs],
  );
  if (entry.note !== undefined) return <p className="cli-dim">{entry.note}</p>;
  const hidden = shown.reduce((n, s) => n + s.hidden, 0);
  const tableable =
    !entry.result &&
    last !== undefined &&
    (last.reply.t === "array" ||
      last.reply.t === "set" ||
      last.reply.t === "map") &&
    countItems(last.reply) > 0;
  const open = (name: string) => onKey(entry.db, name);
  return (
    <div className={`cli-entry ${entry.state}`}>
      <div className="cli-cmd">
        <span className="cli-prompt">db{entry.db}&gt;</span> {entry.line}
      </div>
      {entry.state === "error" && (
        <div className="cli-err">(error) {entry.error}</div>
      )}
      {grid ? (
        <div
          className="cli-grid"
          // Room for the rows, up to what the entry may take; the handle resizes it.
          style={{
            height: Math.min(
              300,
              100 + grid.rows.length * Math.round(font.size * 2),
            ),
          }}
        >
          <ResultGrid
            result={grid}
            font={font}
            opens={{
              test: isKeyName,
              open: (v) => isKeyName(v) && open(v),
            }}
          />
        </div>
      ) : (
        entry.parts.map((p, i) => (
          // The pages of a part do not reorder, and a SCAN typed as is adds a part per page.
          // biome-ignore lint/suspicious/noArrayIndexKey: see above.
          <div key={i}>
            {executedNote(p.executed) && (
              <div className="cli-exec">{executedNote(p.executed)}</div>
            )}
            <Lines lines={shown[i].lines} onKey={open} />
          </div>
        ))
      )}
      {entry.state === "running" && <div className="cli-dim">…</div>}
      {entry.state !== "running" && (
        <div className="cli-foot">
          {hidden > 0 && (
            <>
              <span className="cli-dim">
                {tr("rediscli.hidden", { n: hidden })}
              </span>
              <button
                type="button"
                className="btn compact"
                onClick={() => onChange(entry.id, { expanded: true })}
              >
                {tr("rediscli.showAll")}
              </button>
            </>
          )}
          {last?.truncated && (
            <span className="cli-warn">
              {tr("rediscli.truncated", { n: countItems(last.reply) })}
            </span>
          )}
          {entry.more !== null && (
            <button
              type="button"
              className="btn compact"
              disabled={entry.loading}
              title={tr("rediscli.loadMoreTip")}
              onClick={() => onMore(entry)}
            >
              {tr("rediscli.loadMore")}
            </button>
          )}
          {tableable && (
            <button
              type="button"
              className="btn compact"
              aria-pressed={entry.table}
              onClick={() => onChange(entry.id, { table: !entry.table })}
            >
              {entry.table ? tr("rediscli.showText") : tr("rediscli.showTable")}
            </button>
          )}
          {entry.state === "done" && !entry.result && (
            <span className="cli-dim">
              {tr("rediscli.ms", { n: entry.elapsedMs })}
            </span>
          )}
        </div>
      )}
    </div>
  );
});

function Lines({
  lines,
  onKey,
}: {
  lines: Line[];
  onKey: (name: string) => void;
}) {
  return (
    <div className="cli-out">
      {lines.map((line, i) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: lines are rebuilt as a whole, never reordered.
        <div key={i}>
          {line.map((seg, j) =>
            seg.key !== undefined ? (
              // biome-ignore lint/a11y/noStaticElementInteractions: a double-click shortcut on selectable text; keys also open from the sidebar.
              <span
                // biome-ignore lint/suspicious/noArrayIndexKey: segments of a line never reorder.
                key={j}
                className="cli-str"
                onDoubleClick={() => onKey(seg.key ?? "")}
              >
                {seg.text}
              </span>
            ) : (
              <span
                // biome-ignore lint/suspicious/noArrayIndexKey: segments of a line never reorder.
                key={j}
                className={seg.tone ? `cli-${seg.tone}` : undefined}
              >
                {seg.text}
              </span>
            ),
          )}
        </div>
      ))}
    </div>
  );
}
