import type { Host } from "../../lib/host";
import { toAppError } from "../../lib/util";

/**
 * A menu handler that runs `work`. A failure becomes an error notice (led by `failed` when given),
 * so no menu item leaves a rejected promise behind.
 */
export const attempt =
  (host: Host, work: () => Promise<unknown>, failed?: string) => () => {
    work().catch((e) => {
      const message = toAppError(e).message;
      host.notify(failed ? `${failed}: ${message}` : message, "error");
    });
  };
