import { useT } from "../../lib/i18n";
import type { Connection } from "../../lib/types";

/** Small tags after a connection's name: Production, read-only, and the SSH tunnel. */
export function ConnBadges({ conn }: { conn: Connection }) {
  const t = useT();
  if (!conn.production && !conn.readOnly && !conn.ssh) return null;
  return (
    <span className="conn-badges">
      {conn.production && (
        <span className="conn-badge prod" title={t("conn.badge.prodTitle")}>
          {t("conn.badge.prod")}
        </span>
      )}
      {conn.readOnly && (
        <span className="conn-badge" title={t("conn.badge.roTitle")}>
          {t("conn.badge.ro")}
        </span>
      )}
      {conn.ssh && (
        <span
          className="conn-badge"
          title={t("conn.badge.sshTitle", { host: conn.ssh.host })}
        >
          {t("conn.badge.ssh")}
        </span>
      )}
    </span>
  );
}
