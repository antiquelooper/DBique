import type { Host } from "../../lib/host";
import { t } from "../../lib/i18n";
import { toAppError } from "../../lib/util";

/** Runs a menu action. A failure becomes an error notice, so no menu item leaves a rejected promise behind. */
export function attempt(
  host: Host,
  failed: string,
  work: () => Promise<unknown>,
) {
  work().catch((e) =>
    host.notify(`${failed}: ${toAppError(e).message}`, "error"),
  );
}

/** A small read-only dialog; its button copies the text. */
export async function showInfo(host: Host, title: string, text: string) {
  const copy = await host.confirm({
    title,
    message: text,
    confirmLabel: t("common.copy"),
    danger: false,
  });
  if (copy) host.copy(text, title);
}
