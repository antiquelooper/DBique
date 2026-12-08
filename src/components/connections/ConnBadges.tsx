import { useT } from "../../lib/i18n";
import type { Connection } from "../../lib/types";

/** Small tags after a connection's name: Production, read-only, and the SSH tunnel. `prodOnly`: just the Production warning. */
export function ConnBadges({
  conn,
  prodOnly = false,
}: {
  conn: Connection;
  prodOnly?: boolean;
}) {
  const t = useT();
  const ro = conn.readOnly && !prodOnly;
  const ssh = prodOnly ? null : conn.ssh;
  if (!conn.production && !ro && !ssh) return null;
  return (
    <span className="conn-badges">
      {conn.production && (
        <span className="conn-badge prod" title={t("conn.badge.prodTitle")}>
          {t("conn.badge.prod")}
        </span>
      )}
      {ro && (
        <span className="conn-badge" title={t("conn.badge.roTitle")}>
          {t("conn.badge.ro")}
        </span>
      )}
      {ssh && (
        <span
          className="conn-badge"
          title={t("conn.badge.sshTitle", { host: ssh.host })}
        >
          {t("conn.badge.ssh")}
        </span>
      )}
    </span>
  );
}
