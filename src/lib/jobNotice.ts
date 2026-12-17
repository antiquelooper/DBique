import type { Notice } from "../components/Notices";
import type { TextKey } from "./i18n";

/** The job's notice with a new tone and text. An outcome drops the Cancel button; progress keeps it. */
export const settleNotice = (
  notices: Notice[],
  id: number,
  tone: Notice["tone"],
  text: string,
): Notice[] =>
  notices.map((x) =>
    x.id === id
      ? { ...x, tone, text, action: tone === "busy" ? x.action : undefined }
      : x,
  );

/** A cancel request failed: back to the working text, so the user can try again. A job that
 * already ended keeps its outcome, even when the cancel's failure arrives after it. */
export const cancelFailed = (
  notices: Notice[],
  id: number,
  busy: string,
): Notice[] =>
  notices.map((x) =>
    x.id === id && x.tone === "busy" ? { ...x, text: busy } : x,
  );

/** How a job that threw ends: a cancel the user asked for is a plain notice saying how far it
 * got, anything else an error. */
export const failedOutcome = (
  cancelling: boolean,
  message: string,
  failed: string,
): [Notice["tone"], string] =>
  cancelling && message.startsWith("Cancelled")
    ? ["ok", message]
    : ["error", `${failed}: ${message}`];

/** What the backend says when it ends a job the user cancelled, by its own words, and the
 * localized text for each. Anything else is shown as it came. */
const CANCELLED: Record<string, TextKey> = {
  Cancelled: "shell.cancelled",
  "Cancelled. The file was not written.": "shell.cancelledNotWritten",
  "Cancelled. Nothing was imported.": "shell.cancelledNothingImported",
  "Cancelled. Nothing was changed.": "shell.cancelledNothingChanged",
};

const CANCELLED_AT =
  /^Cancelled at statement (\d+) of the file\. What ran before it stays in the database; it and the statements after it did not run\.$/;

/** The localized text of a backend "Cancelled…" message, or null when it is not one we know. */
export function cancelledText(
  message: string,
): { key: TextKey; params?: { n: string } } | null {
  const key = CANCELLED[message];
  if (key) return { key };
  const at = CANCELLED_AT.exec(message);
  return at ? { key: "shell.cancelledAt", params: { n: at[1] } } : null;
}
