import type { Host } from "../../lib/host";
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
