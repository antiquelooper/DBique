// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { NEW_SSH, withSshRoute } from "./sshRoute.ts";
import type { Connection, SshTunnel } from "./types.ts";

const conn = (over: Partial<Connection> = {}): Connection => ({
  id: "",
  name: "c",
  folderId: null,
  kind: "redis",
  host: "10.70.211.24",
  port: 6379,
  username: null,
  database: null,
  tls: true,
  srv: false,
  production: false,
  readOnly: false,
  ssh: null,
  authDatabase: null,
  ...over,
});

test("turning the tunnel on moves the server address to the SSH host", () => {
  const c = withSshRoute(conn(), true);
  assert.equal(c.ssh?.host, "10.70.211.24");
  assert.equal(c.host, "127.0.0.1");
  assert.equal(c.tls, true, "TLS goes through the tunnel");
});

test("a loopback host stays: there is no server address to move", () => {
  const c = withSshRoute(conn({ host: "localhost" }), true);
  assert.equal(c.ssh?.host, "");
  assert.equal(c.host, "localhost");
});

test("turning it off restores the server address, and on/off round-trips", () => {
  const before = conn();
  const back = withSshRoute(withSshRoute(before, true), false);
  assert.equal(back.ssh, null);
  assert.equal(back.host, before.host);
});

test("a database host behind the SSH server is kept when the tunnel is turned off", () => {
  const on = withSshRoute(conn(), true);
  const c = withSshRoute({ ...on, host: "db.internal" }, false);
  assert.equal(c.host, "db.internal");
});

test("an existing tunnel is left alone when turned on again", () => {
  const on = withSshRoute(conn(), true);
  assert.equal(withSshRoute(on, true), on);
});

test("turning it on again brings back the tunnel switched off before", () => {
  const last: SshTunnel = {
    ...NEW_SSH,
    host: "10.70.211.24",
    username: "ubuntu",
    hostKey: "SHA256:k",
  };
  const c = withSshRoute(conn(), true, last);
  assert.deepEqual(c.ssh, last);
  assert.equal(c.host, "127.0.0.1");
});

test("a different server address forgets the earlier host key", () => {
  const last: SshTunnel = {
    ...NEW_SSH,
    host: "10.70.211.24",
    hostKey: "SHA256:k",
  };
  const c = withSshRoute(conn({ host: "10.0.0.9" }), true, last);
  assert.equal(c.ssh?.host, "10.0.0.9");
  assert.equal(c.ssh?.hostKey, null);
});
