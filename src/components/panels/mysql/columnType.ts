// The Type cell of the structure editor as a list plus an arguments
// box. A COLUMN_TYPE as information_schema spells it (`varchar(255)`, `int unsigned`,
// `enum('a','b')`) splits into a name (the type and the modifiers after its brackets) and the
// arguments inside the brackets.

import type { TextKey } from "../../../lib/i18n";

/** The types the list offers by category, each with the arguments a fresh pick starts with. */
export const TYPE_GROUPS: [TextKey, Record<string, string>][] = [
  [
    "panels.edit.typeInteger",
    {
      tinyint: "",
      smallint: "",
      mediumint: "",
      int: "",
      "int unsigned": "",
      bigint: "",
      "bigint unsigned": "",
    },
  ],
  // `boolean` is MySQL's name for tinyint(1), which is what the server reports back.
  ["panels.edit.typeBoolean", { boolean: "", bit: "1" }],
  ["panels.edit.typeDecimal", { decimal: "10,2", float: "", double: "" }],
  [
    "panels.edit.typeString",
    {
      char: "36",
      varchar: "255",
      tinytext: "",
      text: "",
      mediumtext: "",
      longtext: "",
    },
  ],
  [
    "panels.edit.typeBinary",
    {
      binary: "16",
      varbinary: "255",
      blob: "",
      mediumblob: "",
      longblob: "",
    },
  ],
  [
    "panels.edit.typeDateTime",
    { date: "", datetime: "", timestamp: "", time: "", year: "" },
  ],
  ["panels.edit.typeJson", { json: "" }],
  ["panels.edit.typeChoice", { enum: "'a','b'", set: "'a','b'" }],
];

/** Every listed type with its starting arguments. */
export const TYPE_ARGS: Record<string, string> = Object.assign(
  {},
  ...TYPE_GROUPS.map(([, types]) => types),
);

/** Types whose brackets are optional: fractional seconds. */
const OPTIONAL_ARGS: Record<string, true> = {
  datetime: true,
  timestamp: true,
  time: true,
};

export interface TypeParts {
  /** The type and its modifiers: `int unsigned`. */
  name: string;
  /** What goes inside the brackets, empty for none: `255`, `10,2`, `'a','b'`. */
  args: string;
}

export function splitType(columnType: string): TypeParts {
  // Greedy, so a `)` inside an enum value stays in the arguments.
  const m = /^(\w+)(?:\((.*)\))?(.*)$/s.exec(columnType.trim());
  if (!m) return { name: columnType.trim(), args: "" };
  const rest = m[3].trim().replace(/\s+/g, " ");
  return {
    name: (rest ? `${m[1]} ${rest}` : m[1]).toLowerCase(),
    args: m[2] ?? "",
  };
}

export function joinType({ name, args }: TypeParts): string {
  const space = name.indexOf(" ");
  const base = space < 0 ? name : name.slice(0, space);
  const rest = space < 0 ? "" : name.slice(space);
  return `${base}${args ? `(${args})` : ""}${rest}`;
}

/** The type picked from the list, with the arguments it starts with. */
export const pickType = (name: string): string =>
  joinType({ name, args: TYPE_ARGS[name] ?? "" });

/** Whether the arguments box shows: the type takes arguments, or the column has some. */
export const showsArgs = ({ name, args }: TypeParts): boolean =>
  args !== "" || (TYPE_ARGS[name] ?? "") !== "" || OPTIONAL_ARGS[name] === true;

const LISTED = new Set(Object.keys(TYPE_ARGS));

/** Whether the list has the type; one it lacks is shown on its own so the column keeps it. */
export const listsType = (name: string): boolean => LISTED.has(name);

/** Whether the arguments are a list of values (`enum`, `set`) rather than a length. */
export const takesValues = (name: string): boolean =>
  /^(enum|set)\b/.test(name);

/** `'a','it''s'` as the values `a`, `it's`. */
export function splitValues(args: string): string[] {
  const values: string[] = [];
  let i = 0;
  while (i < args.length) {
    if (args[i] !== "'") {
      i++;
      continue;
    }
    let value = "";
    i++;
    while (i < args.length) {
      if (args[i] === "'" && args[i + 1] === "'") {
        value += "'";
        i += 2;
      } else if (args[i] === "'") {
        i++;
        break;
      } else {
        value += args[i++];
      }
    }
    values.push(value);
  }
  return values;
}

/** The values back as enum arguments, quoted; blank lines are dropped. */
export const joinValues = (values: string[]): string =>
  values
    .filter((v) => v.trim() !== "")
    .map((v) => `'${v.replace(/'/g, "''")}'`)
    .join(",");
