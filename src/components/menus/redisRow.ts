import type { Host } from "../../lib/host";
import { type TextKey, t } from "../../lib/i18n";
import type { Connection, KeyItem } from "../../lib/types";
import type { MenuEntry } from "../ContextMenu";
import { rowCommands, rowJson } from "./redisText";

/** What the right-click menu of a key detail row needs. */
export interface RowMenuContext {
  conn: Connection;
  db: string;
  keyName: string;
  /** The key's TYPE: hash, list, set, zset or stream. */
  type: string;
  row: KeyItem;
  host: Host;
  /** Opens the existing edit dialog / delete confirmation of the row. */
  onEdit: () => void;
  onDelete: () => void;
}

/** What the first column of each type holds, for the "Copy …" label. */
const ID_LABEL: Record<string, TextKey> = {
  hash: "rdmenu.nounField",
  list: "rdmenu.nounIndex",
  stream: "rdmenu.nounId",
};

export function rowMenu(c: RowMenuContext): MenuEntry[] {
  const { host, row, type } = c;
  // The same rule as the row's buttons: binary data and streams cannot be changed here.
  const locked = row.binary;
  const copies: MenuEntry[] = [
    {
      label:
        type === "set" || type === "zset"
          ? t("rdmenu.copyMember")
          : t("mgmenu.copyValue"),
      onSelect: () => host.copy(row.value, t("menus.whatValue")),
    },
  ];
  const idKey = ID_LABEL[type];
  if (idKey && row.key !== null) {
    const id = row.key;
    const noun = t(idKey);
    copies.push({
      label: t("rdmenu.copyNoun", { noun }),
      onSelect: () => host.copy(id, noun),
    });
  }
  if (row.score !== null) {
    const score = row.score;
    copies.push({
      label: t("rdmenu.copyScore"),
      onSelect: () => host.copy(score, t("rdmenu.theScore")),
    });
  }
  copies.push({
    label: t("rdmenu.copyRowJson"),
    onSelect: () => host.copy(rowJson(type, row), t("rdmenu.theRowJson")),
  });

  const commands = rowCommands(type, c.keyName, row);
  return [
    ...copies,
    "separator",
    {
      label: t("menus.edit"),
      disabled: locked || type === "stream",
      onSelect: c.onEdit,
    },
    {
      label: t("menus.delete"),
      danger: true,
      disabled: locked,
      onSelect: c.onDelete,
    },
    "separator",
    {
      label: t("rdmenu.copyCommand"),
      items: commands.map(({ label, text }) => ({
        label,
        onSelect: () => host.copy(text, label),
      })),
    },
  ];
}
