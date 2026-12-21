import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { splitReply } from "../../lib/aiReply";
import { api } from "../../lib/api";
import type { Host } from "../../lib/host";
import { locale, t, useT } from "../../lib/i18n";
import { agentKey, hiddenModels, menuModels } from "../../lib/modelFilter";
import { confirmWrite } from "../../lib/protect";
import { RUNNERS } from "../../lib/run";
import type {
  AcpModelChoice,
  AiChunk,
  AiSettings,
  AppError,
  Connection,
  QueryResult,
} from "../../lib/types";
import { KIND_LABEL, toAppError } from "../../lib/util";
import { ContextMenu, type MenuEntry } from "../ContextMenu";
import { ConnBadges } from "../connections/ConnBadges";
import { Icon, IconButton } from "../Icon";
import { ErrorBox } from "../Modal";
import { setNoticeDock } from "../Notices";
import { WindowControls } from "../WindowControls";
import { AgentLogo, providerLabel } from "./AgentLogo";

/** How an answer ended: `failed` keeps what came, with the error after it. */
type ReplyEnd = "streaming" | "done" | "stopped" | "failed";

type Message = { id: number } & (
  | { role: "user"; text: string }
  | { role: "reply"; text: string; end: ReplyEnd }
  | { role: "error"; error: AppError }
);

/** A Run card's state, by `<message id>:<part index>`. Cards run at most once. */
type RunState =
  | { state: "running" | "cancelled" }
  | { state: "done" | "failed"; summary: string };

interface Chat {
  messages: Message[];
  busy: boolean;
  runs: Record<string, RunState>;
  /** The answer being generated, or the approved query running (`run`), for Stop. */
  request: { id: string; stopping: boolean; run?: boolean } | null;
}

const EMPTY: Chat = { messages: [], busy: false, runs: {}, request: null };

/** How close to the bottom (px) still counts as reading the newest text. */
const PINNED_SLACK = 32;

let nextId = 0;

/** The mounted panel's way to drop a chat the backend forgot. */
let dropChat: ((connId: string) => void) | null = null;

/** A connection was edited or deleted: the backend forgot its chat, so the panel does too. */
export function forgetChat(connId: string) {
  dropChat?.(connId);
}

function runSummary(result: QueryResult): string {
  const n = result.rows.length;
  const num = (x: number) => x.toLocaleString(locale());
  const what =
    result.columns.length > 0
      ? `${t(n === 1 ? "run.row1" : "run.rows", { n: num(n) })}${result.truncated ? "+" : ""}`
      : result.affected != null
        ? t("run.affected", { n: num(result.affected) })
        : t("common.done");
  return `${what} · ${t("run.ms", { n: num(result.elapsedMs) })}`;
}

/**
 * Right-hand AI chat, one conversation per connection; the backend keeps the context.
 * Queries run only when the user presses Run on a card the AI proposed (one card, one run);
 * the result then goes back to the AI, which continues. Nothing runs by itself.
 */
export function AiPanel({
  conn,
  db,
  host,
  settings,
  width,
  hidden,
  onInsert,
  onRan,
  onOpenSettings,
}: {
  conn: Connection | null;
  db: string | null;
  /** Asks before a production connection runs a write. */
  host: Host;
  settings: AiSettings | null;
  width: number;
  hidden: boolean;
  onInsert: (query: string) => void;
  /** An approved run of `query` finished; the workspace shows its result. */
  onRan: (
    connId: string,
    run: {
      query: string;
      database: string | null;
      result?: QueryResult;
      error?: AppError;
    },
  ) => void;
  onOpenSettings: () => void;
}) {
  const t = useT();
  const [chats, setChats] = useState<Record<string, Chat>>({});
  useEffect(() => {
    dropChat = (id) => setChats(({ [id]: _forgotten, ...rest }) => rest);
    return () => {
      dropChat = null;
    };
  }, []);
  const listRef = useRef<HTMLOListElement>(null);
  // Notices dock between the messages and the input while this panel is shown.
  const dockRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (hidden) return;
    setNoticeDock(dockRef.current);
    return () => setNoticeDock(null);
  }, [hidden]);
  const chat = (conn && chats[conn.id]) || EMPTY;
  const { messages, busy } = chat;

  // Follows the newest text while the list is at the bottom; someone reading further up stays put.
  const pinned = useRef(true);
  // biome-ignore lint/correctness/useExhaustiveDependencies: another chat, or the panel shown again, starts at the bottom.
  useEffect(() => {
    pinned.current = true;
  }, [conn?.id, hidden]);
  // biome-ignore lint/correctness/useExhaustiveDependencies: scroll whenever the visible list grows or changes.
  useEffect(() => {
    const list = listRef.current;
    if (list && pinned.current) list.scrollTop = list.scrollHeight;
  }, [messages, busy, conn?.id, hidden]);

  const update = (id: string, change: (chat: Chat) => Partial<Chat>) =>
    setChats((c) => {
      const current = c[id] ?? EMPTY;
      return { ...c, [id]: { ...current, ...change(current) } };
    });
  const append = (id: string, message: Message, stillBusy: boolean) =>
    update(id, (c) => ({
      busy: stillBusy,
      messages: [...c.messages, message],
    }));

  /** One turn; `message` is blank right after a run, whose result the backend sends. */
  const ask = async (id: string, message: string) => {
    const msgId = nextId++;
    const request = { id: crypto.randomUUID(), stopping: false };
    update(id, (c) => ({
      request,
      messages: [
        ...c.messages,
        { id: msgId, role: "reply", text: "", end: "streaming" },
      ],
    }));
    // Chunks are drawn at most once a frame. The channel is this turn's own, and whatever
    // still arrives after the turn ended is dropped.
    let text = "";
    let frame = 0;
    let ended = false;
    const onChunk = (chunk: AiChunk) => {
      if (ended) return;
      text = chunk.kind === "text" ? text + chunk.text : "";
      if (frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        update(id, (c) => ({
          messages: c.messages.map(
            (m): Message =>
              m.id === msgId
                ? { id: msgId, role: "reply", text, end: "streaming" }
                : m,
          ),
        }));
      });
    };
    let reply: Message[];
    try {
      const answer = await api.aiChat(id, request.id, message, db, onChunk);
      const end = answer.stopped ? "stopped" : "done";
      reply = [{ id: msgId, role: "reply", text: answer.text, end }];
    } catch (e) {
      const error: Message = {
        id: nextId++,
        role: "error",
        error: toAppError(e),
      };
      // What came before the error stays, with the error under it.
      reply = text.trim()
        ? [{ id: msgId, role: "reply", text, end: "failed" }, error]
        : [error];
    }
    ended = true;
    cancelAnimationFrame(frame);
    update(id, (c) => ({
      busy: false,
      request: null,
      messages: c.messages.flatMap((m) => (m.id === msgId ? reply : m)),
    }));
  };

  const stop = () => {
    const request = chat.request;
    if (!conn || !request || request.stopping) return;
    update(conn.id, (c) => ({
      request: c.request && { ...c.request, stopping: true },
    }));
    (request.run
      ? api.cancelQuery(conn.id, request.id)
      : api.aiCancel(request.id)
    ).catch((e) => host.notify(toAppError(e).message, "error"));
  };

  const send = async (prompt: string) => {
    if (!conn || busy) return;
    const id = conn.id;
    pinned.current = true;
    append(id, { id: nextId++, role: "user", text: prompt }, true);
    await ask(id, prompt);
  };

  const run = async (key: string, query: string, database: string | null) => {
    if (!conn || busy || chat.runs[key]) return;
    const statements = RUNNERS[conn.kind]
      .split(query)
      .map((r) => query.slice(r.start, r.end));
    if (!(await confirmWrite(host, conn, statements))) return;
    const id = conn.id;
    const requestId = crypto.randomUUID();
    // Redis commands cannot be stopped.
    const request =
      conn.kind === "redis"
        ? null
        : { id: requestId, stopping: false, run: true };
    pinned.current = true;
    update(id, (c) => ({
      busy: true,
      request,
      runs: { ...c.runs, [key]: { state: "running" } },
    }));
    let status: RunState;
    try {
      const result = await api.aiRun(id, requestId, query, database);
      if (result) {
        status = { state: "done", summary: runSummary(result) };
        onRan(id, { query, database, result });
      } else {
        status = { state: "cancelled" };
      }
    } catch (e) {
      const error = toAppError(e);
      status = { state: "failed", summary: error.message };
      onRan(id, { query, database, error });
    }
    // Stop ends the exchange; the AI hears of it with the next message.
    const go = status.state !== "cancelled";
    update(id, (c) => ({
      busy: go,
      request: null,
      runs: { ...c.runs, [key]: status },
    }));
    if (go) await ask(id, "");
  };

  const newChat = () => {
    if (!conn) return;
    const id = conn.id;
    setChats(({ [id]: _, ...rest }) => rest);
    api.aiReset(id);
    // The agent restarts, maybe updated with new models: ask for its list again next time.
    modelsStale.current = true;
  };

  // Handlers that keep their identity across renders, so a streamed chunk or a keystroke does not
  // re-render the finished messages or the compose box; they call this render's closures.
  const latest = useRef({ send, run, stop, onInsert });
  useEffect(() => {
    latest.current = { send, run, stop, onInsert };
  });
  const actions = useMemo(
    () => ({
      send: (prompt: string) => latest.current.send(prompt),
      run: (...args: Parameters<typeof run>) => latest.current.run(...args),
      stop: () => latest.current.stop(),
      insert: (query: string) => latest.current.onInsert(query),
    }),
    [],
  );

  // The model picker: the agent's list is loaded the first time it is opened.
  const acp = settings?.provider === "acp";
  const [model, setModel] = useState(settings?.acpModel ?? "");
  useEffect(() => setModel(settings?.acpModel ?? ""), [settings?.acpModel]);
  const [models, setModels] = useState<AcpModelChoice | null>(null);
  const modelsStale = useRef(false);
  const [hiddenSet, setHiddenSet] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  // A list and a picked model belong to one agent; another command offers other models, and
  // the backend clears the stored pick when the command changes.
  // biome-ignore lint/correctness/useExhaustiveDependencies: reset when the agent changes.
  useEffect(() => {
    setModels(null);
    setModel(settings?.acpModel ?? "");
  }, [settings?.acpCommand, acp]);
  const [loadingModels, setLoadingModels] = useState(false);
  const [modelMenu, setModelMenu] = useState<{ x: number; y: number } | null>(
    null,
  );
  const closeModelMenu = useCallback(() => setModelMenu(null), []);
  const nameOf = (value: string) =>
    models?.options.find((o) => o.value === value)?.name ?? value;

  const openModels = async (box: DOMRect) => {
    let choice = models;
    if (!choice || modelsStale.current) {
      setLoadingModels(true);
      try {
        choice = await api.aiModels();
        setModels(choice);
        modelsStale.current = false;
      } catch (e) {
        host.notify(toAppError(e).message, "error");
        return;
      } finally {
        setLoadingModels(false);
      }
    }
    if (!choice) {
      host.notify(t("ai.noModels"));
      return;
    }
    // Settings > AI may have changed which models to hide since the last time.
    if (settings) setHiddenSet(hiddenModels(agentKey(settings)));
    setModelMenu({ x: box.left, y: box.bottom + 2 });
  };

  const pickModel = async (value: string) => {
    try {
      await api.aiSetModel(value);
      setModel(value);
    } catch (e) {
      host.notify(toAppError(e).message, "error");
    }
  };

  // The current model first; "" follows the agent's default, and picking that stores "".
  const current = models && (model || models.default);
  const modelEntry = (o: AcpModelChoice["options"][number]): MenuEntry => ({
    label: o.name,
    checked: o.value === current,
    onSelect: () => pickModel(o.value === models?.default ? "" : o.value),
  });
  const { picked, rest } = models
    ? menuModels(models, current || "", hiddenSet)
    : { picked: undefined, rest: [] };
  const modelItems: MenuEntry[] = [
    ...(picked ? [modelEntry(picked), "separator" as const] : []),
    ...rest.map(modelEntry),
  ];

  const last = messages[messages.length - 1];
  // Once the answer starts coming in, it shows instead of the "Generating…" line.
  const streaming =
    last?.role === "reply" && last.end === "streaming" && last.text !== "";

  return (
    <aside
      className="ai-panel"
      style={{ width }}
      hidden={hidden}
      aria-label={t("ai.panel")}
    >
      <header className="ai-header" data-tauri-drag-region="deep">
        {settings && (
          <span className="chip ai-provider" title={t("ai.activeProvider")}>
            <AgentLogo
              agent={
                settings.provider === "openai" ? "openai" : settings.acpAgent
              }
            />
            <span className="ai-provider-name">{providerLabel(settings)}</span>
          </span>
        )}
        {acp && (
          <button
            type="button"
            className="btn compact ai-model"
            title={t("ai.agentModel")}
            aria-haspopup="menu"
            aria-expanded={modelMenu !== null}
            // The agent takes one request at a time; a list asked for mid-answer would wait.
            disabled={busy || loadingModels}
            onClick={(e) => openModels(e.currentTarget.getBoundingClientRect())}
          >
            <span className="ai-model-name">
              {loadingModels
                ? t("ai.modelLoading")
                : model !== ""
                  ? nameOf(model)
                  : models
                    ? nameOf(models.default)
                    : t("ai.modelDefault")}
            </span>
            <Icon name="down" />
          </button>
        )}
        {modelMenu && (
          <ContextMenu
            {...modelMenu}
            className="ai-model-menu"
            items={modelItems}
            onClose={closeModelMenu}
          />
        )}
        <span className="spacer" />
        {messages.length > 0 && (
          <IconButton
            icon="newChat"
            label={t("ai.newChat")}
            onClick={newChat}
            disabled={!conn || busy}
          />
        )}
        <IconButton
          icon="gear"
          label={t("ai.settings")}
          onClick={onOpenSettings}
        />
        <WindowControls />
      </header>

      <ol
        className="ai-messages"
        ref={listRef}
        aria-live="polite"
        onScroll={(e) => {
          const list = e.currentTarget;
          pinned.current =
            list.scrollHeight - list.scrollTop - list.clientHeight <=
            PINNED_SLACK;
        }}
      >
        {messages.length === 0 && !busy && (
          <li className="ai-empty">
            <span className="ai-empty-tile">
              <Icon name="sparkle" />
            </span>
            {conn
              ? t("ai.empty", { engine: KIND_LABEL[conn.kind] })
              : t("ai.emptyNoConn")}
          </li>
        )}
        {messages.map((m) =>
          // An answer shows once its first words are in; till then the pending line does.
          m.role === "reply" && m.end === "streaming" && !m.text ? null : (
            <MessageItem
              key={m.id}
              message={m}
              runs={chat.runs}
              busy={busy}
              request={chat.request}
              conn={conn}
              db={db}
              sendResults={settings?.sendResults ?? true}
              onInsert={actions.insert}
              onRun={actions.run}
              onStop={actions.stop}
            />
          ),
        )}
        {busy && !streaming && (
          <li className="ai-msg ai-pending">{t("ai.generating")}</li>
        )}
      </ol>
      <div className="ai-notices" ref={dockRef} />

      <Compose
        conn={conn}
        busy={busy}
        request={chat.request}
        onSend={actions.send}
        onStop={actions.stop}
      />
    </aside>
  );
}

/** One message. Memoized: a streamed chunk re-renders only the answer it belongs to, and a
 * finished answer is split into text and code blocks once. */
const MessageItem = memo(function MessageItem({
  message: m,
  runs,
  busy,
  request,
  conn,
  db,
  sendResults,
  onInsert,
  onRun,
  onStop,
}: {
  message: Message;
  runs: Chat["runs"];
  busy: boolean;
  request: Chat["request"];
  conn: Connection | null;
  db: string | null;
  sendResults: boolean;
  onInsert: (query: string) => void;
  onRun: (key: string, query: string, database: string | null) => void;
  onStop: () => void;
}) {
  const t = useT();
  const parts = useMemo(
    () => (m.role === "reply" ? splitReply(m.text) : []),
    [m],
  );
  return (
    <li className={`ai-msg ai-${m.role}`}>
      {m.role === "user" && m.text}
      {m.role === "reply" && (
        <>
          <span className="ai-avatar" aria-hidden="true">
            <Icon name="sparkle" />
          </span>
          <div className="ai-reply-body">
            {parts.map((part, i) => {
              const key = `${m.id}:${i}`;
              const status = runs[key];
              const target = part.db ?? db;
              // A card in an answer that did not finish may hold a cut query: it never runs.
              const rejected =
                !status && (m.end === "stopped" || m.end === "failed");
              return part.code ? (
                <div key={key} className="ai-block">
                  {part.run && (
                    <RunHead
                      conn={conn}
                      target={target}
                      status={status}
                      rejected={rejected}
                      sendResults={sendResults}
                    />
                  )}
                  <pre className="ai-code">
                    <code>{part.text}</code>
                  </pre>
                  {status?.state === "failed" && (
                    <div className="ai-run-error">{status.summary}</div>
                  )}
                  <div className="ai-actions">
                    <button
                      type="button"
                      className="btn compact ghost"
                      title={t("ai.insertTip")}
                      onClick={() => onInsert(part.text)}
                    >
                      <Icon name="insert" />
                      {t("ai.insert")}
                    </button>
                    <CopyButton text={part.text} />
                    <span className="spacer" />
                    {part.run && !status && !rejected && (
                      <button
                        type="button"
                        className="btn compact primary"
                        title={t("ai.runTip")}
                        disabled={busy}
                        onClick={() => onRun(key, part.text, target)}
                      >
                        <Icon name="play" />
                        {t("run.run")}
                      </button>
                    )}
                    {status?.state === "running" && request?.run && (
                      <button
                        type="button"
                        className="btn compact danger"
                        title={t("run.stopTip")}
                        disabled={request.stopping}
                        onClick={onStop}
                      >
                        <Icon name="stop" />
                        {t("ai.stop")}
                      </button>
                    )}
                  </div>
                </div>
              ) : (
                <p key={key} className="ai-text">
                  {part.text}
                </p>
              );
            })}
            {m.end === "stopped" && (
              <p className="ai-text muted">{t("ai.stopped")}</p>
            )}
          </div>
        </>
      )}
      {m.role === "error" && <ErrorBox error={m.error} />}
    </li>
  );
});

/** The message box. Its draft lives here so typing re-renders only this form. */
const Compose = memo(function Compose({
  conn,
  busy,
  request,
  onSend,
  onStop,
}: {
  conn: Connection | null;
  busy: boolean;
  request: Chat["request"];
  onSend: (prompt: string) => void;
  onStop: () => void;
}) {
  const t = useT();
  const [draft, setDraft] = useState("");
  const send = () => {
    const prompt = draft.trim();
    if (!conn || !prompt || busy) return;
    onSend(prompt);
    setDraft("");
  };
  return (
    <form
      className="ai-compose"
      onSubmit={(e) => {
        e.preventDefault();
        send();
      }}
    >
      <textarea
        rows={2}
        aria-label={t("ai.compose")}
        placeholder={conn ? t("ai.composeHint") : t("ai.composeNoConn")}
        disabled={!conn}
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={(e) => {
          // isComposing: Enter that confirms an IME candidate (Korean, Japanese, …) must not send.
          if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
            e.preventDefault();
            send();
          }
        }}
      />
      <div className="ai-compose-foot">
        <span className="ai-compose-hint">{t("ai.composeKeys")}</span>
        {request ? (
          <button
            type="button"
            className="btn primary ai-send"
            aria-label={t("ai.stop")}
            title={request.run ? t("run.stopTip") : t("ai.stopTip")}
            disabled={request.stopping}
            onClick={onStop}
          >
            <Icon name="stop" />
          </button>
        ) : (
          <button
            type="submit"
            className="btn primary ai-send"
            aria-label={t("ai.send")}
            title={t("ai.sendTip")}
            disabled={!conn || busy || !draft.trim()}
          >
            <Icon name="send" />
          </button>
        )}
      </div>
    </form>
  );
});

/** A Run card's header: the question before the run (with PROD on a Production connection, and
 * whether the result goes to the AI), then how the run went. */
function RunHead({
  conn,
  target,
  status,
  rejected,
  sendResults,
}: {
  conn: Connection | null;
  target: string | null;
  status: RunState | undefined;
  rejected: boolean;
  /** The setting; the backend decides the same way when it runs. */
  sendResults: boolean;
}) {
  const t = useT();
  if (rejected)
    return (
      <div className="ai-run-head" title={t("ai.rejectedTip")}>
        <span className="ai-run-icon">
          <Icon name="close" />
        </span>
        <span className="ai-run-title">{t("ai.rejected")}</span>
      </div>
    );
  if (!status) {
    const kept = conn?.production || !sendResults;
    return (
      <>
        <div className="ai-run-head">
          <span className="ai-run-icon warn">
            <Icon name="alert" />
          </span>
          <span className="ai-run-title">
            {t("ai.runOnPre")}
            <strong>{target ?? t("ai.defaultDb")}</strong>
            {t("ai.runOnPost")}
            {conn?.production && (
              <span className="ai-run-badge">
                <ConnBadges conn={conn} prodOnly />
              </span>
            )}
          </span>
        </div>
        <div className={kept ? "ai-run-data" : "ai-run-data warn"}>
          <Icon name={kept ? "info" : "alertCircle"} />
          <span>{t(kept ? "ai.resultKept" : "ai.resultSent")}</span>
        </div>
      </>
    );
  }
  if (status.state === "running")
    return (
      <div className="ai-run-head">
        <span className="notice-spin" aria-hidden="true" />
        <span className="ai-run-title">{t("run.running")}</span>
      </div>
    );
  if (status.state === "done")
    return (
      <div className="ai-run-head">
        <span className="ai-run-icon ok">
          <Icon name="done" />
        </span>
        <span className="ai-run-title">{status.summary}</span>
      </div>
    );
  if (status.state === "cancelled")
    return (
      <div className="ai-run-head" title={t("ai.runCancelledTip")}>
        <span className="ai-run-icon">
          <Icon name="stop" />
        </span>
        <span className="ai-run-title">{t("run.cancelled")}</span>
      </div>
    );
  return (
    <div className="ai-run-head">
      <span className="ai-run-icon err">
        <Icon name="failed" />
      </span>
      <span className="ai-run-title">{t("run.failed")}</span>
    </div>
  );
}

function CopyButton({ text }: { text: string }) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(timer);
  }, [copied]);
  return (
    <button
      type="button"
      className="btn compact ghost"
      onClick={() =>
        navigator.clipboard.writeText(text).then(() => setCopied(true))
      }
    >
      <Icon name={copied ? "check" : "copy"} />
      {copied ? t("ai.copied") : t("common.copy")}
    </button>
  );
}
