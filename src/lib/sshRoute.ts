import type { Connection, SshTunnel } from "./types";

export const NEW_SSH: SshTunnel = {
  host: "",
  port: 22,
  username: "",
  auth: "password",
  keyPath: null,
  verifyHostKey: true,
  hostKey: null,
};

const LOOPBACK = /^(localhost|127(\.\d{1,3}){3}|::1)$/i;

/**
 * Switches a connection between direct and SSH tunnel. The database usually runs on the SSH
 * server, so the address typed so far becomes the SSH host and the database is reached on the
 * server's loopback; switching back restores it. `last` is the tunnel switched off before, so
 * its user, key and trusted host key come back. TLS and SRV cannot go through the tunnel.
 */
export function withSshRoute(
  c: Connection,
  on: boolean,
  last: SshTunnel | null = null,
): Connection {
  const host = c.host.trim();
  const local = LOOPBACK.test(host);
  if (!on) {
    if (!c.ssh) return c;
    const sshHost = c.ssh.host.trim();
    return { ...c, ssh: null, host: local && sshHost ? sshHost : c.host };
  }
  if (c.ssh) return c;
  const base = last ?? NEW_SSH;
  const sshHost = local || !host ? base.host : host;
  return {
    ...c,
    // Another SSH server is another host key.
    ssh: {
      ...base,
      host: sshHost,
      hostKey: sshHost === base.host ? base.hostKey : null,
    },
    host: local || !host ? c.host : "127.0.0.1",
    tls: false,
    srv: false,
  };
}
