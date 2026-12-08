import type { Kind } from "../lib/types";
import { KIND_LABEL } from "../lib/util";

// 16x16 stroke icons; a handful of paths is cheaper than an icon dependency.
const PATHS = {
  chevron: "M6 4l4 4-4 4",
  back: "M10 4l-4 4 4 4",
  copy: "M5.5 5.5h7v7h-7zM10.5 5.5v-2h-7v7h2",
  folder:
    "M2 4.5A1.5 1.5 0 0 1 3.5 3h2.8l1.5 1.5h4.7A1.5 1.5 0 0 1 14 6v5.5a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 2 11.5z",
  folderPlus:
    "M2 4.5A1.5 1.5 0 0 1 3.5 3h2.8l1.5 1.5h4.7A1.5 1.5 0 0 1 14 6v5.5a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 2 11.5zM8 6.5v4M6 8.5h4",
  plus: "M8 3v10M3 8h10",
  // A page and a pen: start over with an empty chat.
  newChat:
    "M13.5 9v3.5a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1v-9a1 1 0 0 1 1-1H7M12 2l2 2-5.5 5.5H6.5v-2z",
  // An arrow into a circle: a newer release is downloaded.
  update:
    "M8 14.5a6.5 6.5 0 1 1 0-13 6.5 6.5 0 0 1 0 13zM8 4.5v6M5.5 8.5 8 11l2.5-2.5",
  info: "M8 14.5a6.5 6.5 0 1 1 0-13 6.5 6.5 0 0 1 0 13zM8 7.2v4.3M8 4.8v.1",
  edit: "M10.5 2.5l3 3L6 13H3v-3zM9 4l3 3",
  trash: "M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.6 8.5h5.8l.6-8.5",
  refresh: "M13 8a5 5 0 1 1-1.6-3.7M13.2 2.5v3h-3",
  // Toothed outline, not rays: a ring of spokes read as the sun of a light/dark toggle.
  gear: "M12.73 6.73L14.42 6.98L14.42 9.02L12.73 9.27A4.9 4.9 0 0 1 12.24 10.45L13.26 11.82L11.82 13.26L10.45 12.24A4.9 4.9 0 0 1 9.27 12.73L9.02 14.42L6.98 14.42L6.73 12.73A4.9 4.9 0 0 1 5.55 12.24L4.18 13.26L2.74 11.82L3.76 10.45A4.9 4.9 0 0 1 3.27 9.27L1.58 9.02L1.58 6.98L3.27 6.73A4.9 4.9 0 0 1 3.76 5.55L2.74 4.18L4.18 2.74L5.55 3.76A4.9 4.9 0 0 1 6.73 3.27L6.98 1.58L9.02 1.58L9.27 3.27A4.9 4.9 0 0 1 10.45 3.76L11.82 2.74L13.26 4.18L12.24 5.55A4.9 4.9 0 0 1 12.73 6.73zM10 8a2 2 0 1 1-4 0 2 2 0 0 1 4 0z",
  play: "M5 3.5v9l7-4.5z",
  playAll: "M2.5 3.5v9l5-4.5zM8.5 3.5v9l5-4.5z",
  // A plan tree: EXPLAIN shows how the statement would run.
  explain: "M2.5 3h5v3h-5zM8.5 10h5v3h-5zM5 6v5.5h3.5",
  // ✕ then →: a failed statement, and the run goes on past it.
  skipErrors: "M1.5 4l5.5 8M7 4l-5.5 8M8.5 8h6M11.5 4.5L15 8l-3.5 3.5",
  sparkle: "M8 2l1.4 4.6L14 8l-4.6 1.4L8 14l-1.4-4.6L2 8l4.6-1.4z",
  database:
    "M3 4c0-1.1 2.2-2 5-2s5 .9 5 2-2.2 2-5 2-5-.9-5-2zM3 4v8c0 1.1 2.2 2 5 2s5-.9 5-2V4M3 8c0 1.1 2.2 2 5 2s5-.9 5-2",
  table: "M2.5 3.5h11v9h-11zM2.5 6.5h11M6.5 6.5v6",
  collection:
    "M5 2.5H4a1 1 0 0 0-1 1v3L2 8l1 1.5v3a1 1 0 0 0 1 1h1M11 2.5h1a1 1 0 0 1 1 1v3L14 8l-1 1.5v3a1 1 0 0 1-1 1h-1",
  key: "M5 10.5a2.5 2.5 0 1 1 0-5 2.5 2.5 0 0 1 0 5zM7.5 8h6.5M12 8v2M14 8v1.5",
  insert: "M3 3.5h10M3 6.5h6M3 9.5h6M11 8v5M8.5 10.5h5",
  close: "M4 4l8 8M12 4l-8 8",
  check: "M4 8.5l2.5 2.5L12 5.5",
  send: "M8 13V3.5M4 7.5l4-4 4 4",
  search: "M7 11.5a4.5 4.5 0 1 1 0-9 4.5 4.5 0 0 1 0 9zM10.3 10.3l3.2 3.2",
  eye: "M1.5 8S4 3.5 8 3.5 14.5 8 14.5 8 12 12.5 8 12.5 1.5 8 1.5 8zM8 10a2 2 0 1 0 0-4 2 2 0 0 0 0 4z",
  code: "M5.5 4.5L2 8l3.5 3.5M10.5 4.5L14 8l-3.5 3.5",
  undo: "M5.5 3.5L3 6l2.5 2.5M3 6h6.5a3.5 3.5 0 0 1 0 7H6",
  font: "M3 4.5V3h10v1.5M8 3v10M6 13h4",
  compare: "M3 5.5h10M10.5 3L13 5.5 10.5 8M13 10.5H3M5.5 8L3 10.5 5.5 13",
  history: "M2.5 8a5.5 5.5 0 1 0 1.7-4M2.5 2.5v3h3M8 5v3.2l2 1.3",
  help: "M8 14.5a6.5 6.5 0 1 1 0-13 6.5 6.5 0 0 1 0 13zM6.2 6.3a1.9 1.9 0 1 1 2.5 1.8c-.4.2-.7.6-.7 1v.5M8 11.4v.1",
  locate:
    "M8 13a5 5 0 1 0 0-10 5 5 0 0 0 0 10zM8 9.2a1.2 1.2 0 1 0 0-2.4 1.2 1.2 0 0 0 0 2.4zM8 1v2.5M8 12.5V15M1 8h2.5M12.5 8H15",
  pin: "M6 2.5h4l-.5 4 2 2.5H4.5l2-2.5zM8 9v4.5",
  up: "M4 10l4-4 4 4",
  down: "M4 6l4 4 4-4",
  collapse: "M4 8l4-4 4 4M4 12l4-4 4 4",
  stop: "M4.5 4.5h7v7h-7z",
  // Filled 2.6px dots: drawn as strokes they were 1.3px specks that vanished on the panel.
  more: "M2.2 8a1.3 1.3 0 1 0 2.6 0 1.3 1.3 0 1 0-2.6 0zM6.7 8a1.3 1.3 0 1 0 2.6 0 1.3 1.3 0 1 0-2.6 0zM11.2 8a1.3 1.3 0 1 0 2.6 0 1.3 1.3 0 1 0-2.6 0z",
  keyboard: "M2 4.5h12v7H2zM4.5 7h.01M7 7h.01M9.5 7h.01M11.5 7h.01M5 9.5h6",
  arrowRight: "M3 8h10M9.5 4.5L13 8l-3.5 3.5",
  // Double chevron: merge tools' "copy to the right" (schema sync). Not ▶, which means Run here.
  push: "M3.5 3.5 8 8l-4.5 4.5M8.5 3.5 13 8l-4.5 4.5",
  done: "M8 14.5a6.5 6.5 0 1 1 0-13 6.5 6.5 0 0 1 0 13zM5.4 8.2l1.8 1.8 3.4-3.8",
  failed:
    "M8 14.5a6.5 6.5 0 1 1 0-13 6.5 6.5 0 0 1 0 13zM5.9 5.9l4.2 4.2M10.1 5.9l-4.2 4.2",
} as const;

export type IconName = keyof typeof PATHS;

export function Icon({ name }: { name: IconName }) {
  const filled =
    name === "play" ||
    name === "playAll" ||
    name === "sparkle" ||
    name === "stop" ||
    name === "more";
  return (
    <svg
      className={`icon icon-${name}`}
      width="16"
      height="16"
      viewBox="0 0 16 16"
      fill={filled ? "currentColor" : "none"}
      stroke={filled ? "none" : "currentColor"}
      strokeWidth="1.3"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d={PATHS[name]} />
    </svg>
  );
}

export function IconButton({
  icon,
  label,
  onClick,
  disabled,
  pressed,
  danger,
}: {
  icon: IconName;
  label: string;
  onClick: () => void;
  disabled?: boolean;
  /** Set for an on/off toggle. */
  pressed?: boolean;
  /** Turns red on hover: the action deletes. */
  danger?: boolean;
}) {
  return (
    <button
      type="button"
      className={danger ? "icon-btn danger" : "icon-btn"}
      aria-label={label}
      aria-pressed={pressed}
      title={label}
      onClick={onClick}
      disabled={disabled}
    >
      <Icon name={icon} />
    </button>
  );
}

// simple-icons (CC0), 24x24 filled. Colors come from --mysql/--mongodb/--redis in App.css.
// MySQL keeps only the dolphin (shown through its own viewBox): the wordmark is specks at icon size.
const ENGINE_PATHS: Record<Kind, string> = {
  mysql:
    "M16.405 5.501c-.115 0-.193.014-.274.033v.013h.014c.054.104.146.18.214.273.054.107.1.214.154.32l.014-.015c.094-.066.14-.172.14-.333-.04-.047-.046-.094-.08-.14-.04-.067-.126-.1-.18-.153zM23.224 11.311c-.535-.014-.95.04-1.297.188-.1.04-.26.04-.274.167.055.053.063.14.11.214.08.134.218.313.346.407.14.11.28.216.427.31.26.16.555.255.81.416.145.094.293.213.44.313.073.05.12.14.214.172v-.02c-.046-.06-.06-.147-.105-.214-.067-.067-.134-.127-.2-.193a3.223 3.223 0 00-.695-.675c-.214-.146-.682-.35-.77-.595l-.013-.014c.146-.013.32-.066.46-.106.227-.06.435-.047.67-.106.106-.027.213-.06.32-.094v-.06c-.12-.12-.21-.283-.334-.395a8.867 8.867 0 00-1.104-.823c-.21-.134-.476-.22-.697-.334-.08-.04-.214-.06-.26-.127-.12-.146-.19-.34-.275-.514a17.69 17.69 0 01-.547-1.163c-.12-.262-.193-.523-.34-.763-.69-1.137-1.437-1.826-2.586-2.5-.247-.14-.543-.2-.856-.274-.167-.008-.334-.02-.5-.027-.11-.047-.216-.174-.31-.235-.38-.24-1.364-.76-1.644-.072-.18.434.267.862.422 1.082.115.153.26.328.34.5.047.116.06.235.107.356.106.294.207.622.347.897.073.14.153.287.247.413.054.073.146.107.167.227-.094.136-.1.334-.154.5-.24.757-.146 1.693.194 2.25.107.166.362.534.703.393.3-.12.234-.5.32-.835.02-.08.007-.133.048-.187v.015c.094.188.188.367.274.555.206.328.566.668.867.895.16.12.287.328.487.402v-.02h-.015c-.043-.058-.1-.086-.154-.133a3.445 3.445 0 01-.35-.4 8.76 8.76 0 01-.747-1.218c-.11-.21-.202-.436-.29-.643-.04-.08-.04-.2-.107-.24-.1.146-.247.273-.32.453-.127.288-.14.642-.188 1.01-.027.007-.014 0-.027.014-.214-.052-.287-.274-.367-.46-.2-.475-.233-1.238-.06-1.785.047-.14.247-.582.167-.716-.042-.127-.174-.2-.247-.303a2.478 2.478 0 01-.24-.427c-.16-.374-.24-.788-.414-1.162-.08-.173-.22-.354-.334-.513-.127-.18-.267-.307-.368-.52-.033-.073-.08-.194-.027-.274.014-.054.042-.075.094-.09.088-.072.335.022.422.062.247.1.455.194.662.334.094.066.195.193.315.226h.14c.214.047.455.014.655.073.355.114.675.28.962.46a5.953 5.953 0 012.085 2.286c.08.154.115.295.188.455.14.33.313.663.455.982.14.315.275.636.476.897.1.14.502.213.682.286.133.06.34.115.46.188.23.14.454.3.67.454.11.076.443.243.463.378z",
  mongodb:
    "M17.193 9.555c-1.264-5.58-4.252-7.414-4.573-8.115-.28-.394-.53-.954-.735-1.44-.036.495-.055.685-.523 1.184-.723.566-4.438 3.682-4.74 10.02-.282 5.912 4.27 9.435 4.888 9.884l.07.05A73.49 73.49 0 0111.91 24h.481c.114-1.032.284-2.056.51-3.07.417-.296.604-.463.85-.693a11.342 11.342 0 003.639-8.464c.01-.814-.103-1.662-.197-2.218zm-5.336 8.195s0-8.291.275-8.29c.213 0 .49 10.695.49 10.695-.381-.045-.765-1.76-.765-2.405z",
  redis:
    "M22.71 13.145c-1.66 2.092-3.452 4.483-7.038 4.483-3.203 0-4.397-2.825-4.48-5.12.701 1.484 2.073 2.685 4.214 2.63 4.117-.133 6.94-3.852 6.94-7.239 0-4.05-3.022-6.972-8.268-6.972-3.752 0-8.4 1.428-11.455 3.685C2.59 6.937 3.885 9.958 4.35 9.626c2.648-1.904 4.748-3.13 6.784-3.744C8.12 9.244.886 17.05 0 18.425c.1 1.261 1.66 4.648 2.424 4.648.232 0 .431-.133.664-.365a100.49 100.49 0 0 0 5.54-6.765c.222 3.104 1.748 6.898 6.014 6.898 3.819 0 7.604-2.756 9.33-8.965.2-.764-.73-1.361-1.261-.73zm-4.349-5.013c0 1.959-1.926 2.922-3.685 2.922-.941 0-1.664-.247-2.235-.568 1.051-1.592 2.092-3.225 3.21-4.973 1.972.334 2.71 1.43 2.71 2.619z",
};

/** The engine's logo in its brand color; sized by the surrounding font, named on hover. */
export function EngineIcon({ kind }: { kind: Kind }) {
  return (
    <span
      className={`engine-icon engine-${kind}`}
      role="img"
      aria-label={KIND_LABEL[kind]}
      title={KIND_LABEL[kind]}
    >
      <svg
        viewBox={kind === "mysql" ? "14 3.6 10.2 10.2" : "0 0 24 24"}
        fill="currentColor"
        aria-hidden="true"
      >
        <path d={ENGINE_PATHS[kind]} />
      </svg>
    </span>
  );
}

const KEY_TYPES: Record<string, [short: string, long: string]> = {
  string: ["STR", "String"],
  hash: ["HASH", "Hash"],
  list: ["LIST", "List"],
  set: ["SET", "Set"],
  zset: ["ZSET", "ZSet"],
  stream: ["STRM", "Stream"],
  "ReJSON-RL": ["JSON", "JSON"],
};

/** A Redis key's TYPE as a colored badge; `long` spells it out. */
export function KeyType({
  type,
  long,
}: {
  type: string | null;
  long?: boolean;
}) {
  const known: [string, string] | undefined = KEY_TYPES[type ?? ""];
  const raw = type ?? "?";
  const label = known?.[long ? 1 : 0] ?? (long ? raw : raw.slice(0, 4));
  let className = "key-type";
  if (known) className += ` key-${known[0].toLowerCase()}`;
  if (long) className += " long";
  return (
    <span className={className} title={type ?? undefined}>
      {long ? label : label.toUpperCase()}
    </span>
  );
}
