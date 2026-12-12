// Number text shared by the MySQL panels.
import { locale } from "../../../lib/i18n";

export function fmtNumber(n: number | null | undefined): string {
  return n === null || n === undefined ? "–" : n.toLocaleString(locale());
}
