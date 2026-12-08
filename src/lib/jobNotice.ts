import type { Notice } from "../components/Notices";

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
