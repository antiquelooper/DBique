import { createElement, Fragment } from "react";
import { api } from "./api";
import type { Host } from "./host";
import { t } from "./i18n";
import type { Connection } from "./types";
import { toAppError } from "./util";

// First connection through an SSH tunnel: the host key is shown and the user
// decides whether to trust it. The dialog asks the same question when it saves or tests.

/** The tunnel checks host keys, and no key is trusted yet (a new connection, or an imported one). */
export const needsHostKey = (conn: Connection) =>
  !!conn.ssh?.verifyHostKey && !conn.ssh.hostKey;

/** Shows the SSH server's host key; when trusted, stores it in the connection. True = trusted and saved. */
export async function trustHostKey(
  host: Host,
  conn: Connection,
): Promise<boolean> {
  const ssh = conn.ssh;
  if (!ssh) return true;
  try {
    const fingerprint = await api.sshHostKey(ssh);
    const yes = await host.confirm({
      title: t("conn.ssh.trustTitle", { host: ssh.host }),
      message: createElement(
        Fragment,
        null,
        t("conn.ssh.trustText", { host: ssh.host }),
        createElement("br"),
        createElement("code", null, fingerprint),
      ),
      confirmLabel: t("conn.ssh.trust"),
      danger: false,
    });
    if (!yes) return false;
    await api.saveConnection(
      { ...conn, ssh: { ...ssh, hostKey: fingerprint } },
      null,
    );
    return true;
  } catch (e) {
    host.notify(
      `${t("conn.ssh.trustFailed")}: ${toAppError(e).message}`,
      "error",
    );
    return false;
  }
}
