import { useMemo } from "react";
import type { PanelProps } from "../../../lib/host";
import { useT } from "../../../lib/i18n";
import { useDark } from "../../../lib/theme";
import { editorFamily } from "../../../monaco";
import { SchemaDiff } from "../mysql/SchemaDiff";

/** What opens this panel: `schema` of the tab's database, against `other`. */
export interface CompareProps {
  schema: string;
  other: { connId: string; db: string; schema: string };
}

/** Two PostgreSQL schemas side by side, with Sync to make the right one like the left. */
export function SchemaComparePanel({
  conn,
  db,
  props,
  host,
  font,
}: PanelProps) {
  const t = useT();
  const dark = useDark();
  const { schema, other } = props as unknown as CompareProps;
  const right = host.connections.find((c) => c.id === other.connId);
  const options = useMemo(
    () => ({
      minimap: { enabled: false },
      scrollBeyondLastLine: false,
      automaticLayout: true,
      lineNumbersMinChars: 3,
      padding: { top: 8 },
      tabSize: 2,
      fixedOverflowWidgets: true,
      fontSize: font.size,
      fontFamily: editorFamily(font.family),
    }),
    [font],
  );
  if (!right || db === undefined)
    return <p className="placeholder">{t("common.err.notFound")}</p>;
  return (
    <SchemaDiff
      left={{ conn, db, schema }}
      right={{ conn: right, db: other.db, schema: other.schema }}
      hidden={false}
      dark={dark}
      options={options}
      host={host}
    />
  );
}
