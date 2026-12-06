import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../lib/api";
import type { Host } from "../lib/host";
import { locale, t, useT } from "../lib/i18n";
import { confirmWrite } from "../lib/protect";
import type {
  AcpModelChoice,
  AiSettings,
  AppError,
  Connection,
  QueryResult,
} from "../lib/types";
import { KIND_LABEL, toAppError } from "../lib/util";
import { AgentLogo, providerLabel } from "./AgentLogo";
import { ContextMenu, type MenuEntry } from "./ContextMenu";
import { Icon, IconButton } from "./Icon";
import { ErrorBox } from "./Modal";
import { setNoticeDock } from "./Notices";

type Message = { id: number } & (
  | { role: "user"; text: string }
  | { role: "reply"; text: string }
  | { role: "error"; error: AppError }
);

/** A Run card's state, by `<message id>:<part index>`. Cards run at most once. */
type RunState =
  | { state: "running" }
  | { state: "done" | "failed"; summary: string };

interface Chat {
  messages: Message[];
  busy: boolean;
  runs: Record<string, RunState>;
}

const EMPTY: Chat = { messages: [], busy: false, runs: {} };

let nextId = 0;

interface Part {
  code: boolean;
  text: string;
  /** The AI asks DBique to run this block (```sql run db=name). */
  run?: boolean;
  /** Target database of a run; absent = the current one. */
  db?: string;
}

/**
 * Splits an answer into prose and fenced code blocks (```info on its own line); an unclosed
 * fence runs to the end. Everything renders as text, never as HTML.
 */
function splitReply(text: string): Part[] {
  const parts: Part[] = [];
  let last = 0;
  for (const m of text.matchAll(/```([^\n`]*)\n([\s\S]*?)(?:```|$)/g)) {
    const prose = text.slice(last, m.index).trim();
    if (prose) parts.push({ code: false, text: prose });
    const code = m[2].replace(/\s+$/, "");
    const info = m[1].trim().split(/\s+/);
    const db = info.find((t) => t.startsWith("db="))?.slice(3);
    if (code) {
      parts.push({ code: true, text: code, run: info.includes("run"), db });
    }
    last = m.index + m[0].length;
  }
  const rest = text.slice(last).trim();
  if (rest) parts.push({ code: false, text: rest });
  return parts;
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
  onClose,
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
  onClose: () => void;
}) {
  const t = useT();
  const [chats, setChats] = useState<Record<string, Chat>>({});
  const [draft, setDraft] = useState("");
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

  // biome-ignore lint/correctness/useExhaustiveDependencies: scroll whenever the visible list grows or changes.
  useEffect(() => {
    const list = listRef.current;
    if (list) list.scrollTop = list.scrollHeight;
  }, [messages.length, busy, conn?.id, hidden]);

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
    try {
      const text = await api.aiChat(id, message, db);
      append(id, { id: nextId++, role: "reply", text }, false);
    } catch (e) {
      append(id, { id: nextId++, role: "error", error: toAppError(e) }, false);
    }
  };

  const send = async () => {
    const prompt = draft.trim();
    if (!conn || !prompt || busy) return;
    const id = conn.id;
    append(id, { id: nextId++, role: "user", text: prompt }, true);
    setDraft("");
    await ask(id, prompt);
  };

  const run = async (key: string, query: string, database: string | null) => {
    if (!conn || busy || chat.runs[key]) return;
    if (!(await confirmWrite(host, conn, query))) return;
    const id = conn.id;
    update(id, (c) => ({
      busy: true,
      runs: { ...c.runs, [key]: { state: "running" } },
    }));
    let status: RunState;
    try {
      const result = await api.aiRun(id, query, database);
      status = { state: "done", summary: runSummary(result) };
      onRan(id, { query, database, result });
    } catch (e) {
      const error = toAppError(e);
      status = { state: "failed", summary: error.message };
      onRan(id, { query, database, error });
    }
    update(id, (c) => ({ runs: { ...c.runs, [key]: status } }));
    await ask(id, "");
  };

  const newChat = () => {
    if (!conn) return;
    const id = conn.id;
    setChats(({ [id]: _, ...rest }) => rest);
    api.aiReset(id);
  };

  // The model picker: the agent's list is loaded the first time it is opened.
  const acp = settings?.provider === "acp";
  const [model, setModel] = useState(settings?.acpModel ?? "");
  useEffect(() => setModel(settings?.acpModel ?? ""), [settings?.acpModel]);
  const [models, setModels] = useState<AcpModelChoice | null>(null);
  // A list belongs to one agent; another command may offer other models.
  // biome-ignore lint/correctness/useExhaustiveDependencies: reset when the agent changes.
  useEffect(() => setModels(null), [settings?.acpCommand, acp]);
  const [loadingModels, setLoadingModels] = useState(false);
  const [modelMenu, setModelMenu] = useState<{ x: number; y: number } | null>(
    null,
  );
  const closeModelMenu = useCallback(() => setModelMenu(null), []);
  const nameOf = (value: string) =>
    models?.options.find((o) => o.value === value)?.name ?? value;

  const openModels = async (box: DOMRect) => {
    let choice = models;
    if (!choice) {
      setLoadingModels(true);
      try {
        choice = await api.aiModels();
        setModels(choice);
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
  const picked = models?.options.find((o) => o.value === current);
  // Agents may list one name for several values (OMP: an alias and its dated version); show
  // each name once, the first one, which also keeps menu keys (labels) unique.
  const names = new Set(picked ? [picked.name] : []);
  const rest =
    models?.options.filter((o) => !names.has(o.name) && names.add(o.name)) ??
    [];
  const modelItems: MenuEntry[] = [
    ...(picked ? [modelEntry(picked), "separator" as const] : []),
    ...rest.map(modelEntry),
  ];

  return (
    <aside
      className="ai-panel"
      style={{ width }}
      hidden={hidden}
      aria-label={t("ai.panel")}
    >
      <header className="ai-header">
        <span className="ai-title">AI</span>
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
        <IconButton
          icon="plus"
          label={t("ai.newChat")}
          onClick={newChat}
          disabled={!conn || busy || messages.length === 0}
        />
        <IconButton
          icon="gear"
          label={t("ai.settings")}
          onClick={onOpenSettings}
        />
        <IconButton icon="close" label={t("ai.closePanel")} onClick={onClose} />
      </header>

      <ol className="ai-messages" ref={listRef} aria-live="polite">
        {messages.length === 0 && !busy && (
          <li className="ai-empty">
            <Icon name="sparkle" />
            {conn
              ? t("ai.empty", { engine: KIND_LABEL[conn.kind] })
              : t("ai.emptyNoConn")}
          </li>
        )}
        {messages.map((m) => (
          <li key={m.id} className={`ai-msg ai-${m.role}`}>
            {m.role === "user" && m.text}
            {m.role === "reply" &&
              splitReply(m.text).map((part, i) => {
                const key = `${m.id}:${i}`;
                const status = chat.runs[key];
                const target = part.db ?? db;
                return part.code ? (
                  <div
                    key={key}
                    className={part.run ? "ai-block run" : "ai-block"}
                  >
                    {part.run && (
                      <div className="ai-run-head">
                        {t("ai.runOnPre")}
                        <strong>{target ?? t("ai.defaultDb")}</strong>
                        {t("ai.runOnPost")}
                        <span className="muted"> · {t("ai.resultSent")}</span>
                      </div>
                    )}
                    <pre className="ai-code">
                      <code>{part.text}</code>
                    </pre>
                    <div className="ai-actions">
                      {part.run && (
                        <button
                          type="button"
                          className={
                            status ? "btn compact" : "btn compact primary"
                          }
                          title={
                            status?.state === "failed"
                              ? status.summary
                              : t("ai.runTip")
                          }
                          disabled={busy || !!status}
                          onClick={() => run(key, part.text, target)}
                        >
                          <Icon
                            name={status?.state === "done" ? "check" : "play"}
                          />
                          {!status
                            ? t("run.run")
                            : status.state === "running"
                              ? t("run.running")
                              : status.state === "done"
                                ? status.summary
                                : t("run.failed")}
                        </button>
                      )}
                      <button
                        type="button"
                        className="btn compact"
                        title={t("ai.insertTip")}
                        onClick={() => onInsert(part.text)}
                      >
                        <Icon name="insert" />
                        {t("ai.insert")}
                      </button>
                      <CopyButton text={part.text} />
                    </div>
                  </div>
                ) : (
                  <p key={key} className="ai-text">
                    {part.text}
                  </p>
                );
              })}
            {m.role === "error" && <ErrorBox error={m.error} />}
          </li>
        ))}
        {busy && <li className="ai-msg ai-pending">{t("ai.generating")}</li>}
      </ol>
      <div className="ai-notices" ref={dockRef} />

      <form
        className="ai-compose"
        onSubmit={(e) => {
          e.preventDefault();
          send();
        }}
      >
        <textarea
          rows={3}
          aria-label={t("ai.compose")}
          placeholder={conn ? t("ai.composeHint") : t("ai.composeNoConn")}
          disabled={!conn}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            // isComposing: Enter that confirms an IME candidate (Korean, Japanese, …) must not send.
            if (
              e.key === "Enter" &&
              !e.shiftKey &&
              !e.nativeEvent.isComposing
            ) {
              e.preventDefault();
              send();
            }
          }}
        />
        <button
          type="submit"
          className="btn primary ai-send"
          aria-label={t("ai.send")}
          title={t("ai.sendTip")}
          disabled={!conn || busy || !draft.trim()}
        >
          <Icon name="send" />
        </button>
      </form>
    </aside>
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
      className="btn compact"
      onClick={() =>
        navigator.clipboard.writeText(text).then(() => setCopied(true))
      }
    >
      <Icon name={copied ? "check" : "copy"} />
      {copied ? t("ai.copied") : t("common.copy")}
    </button>
  );
}
