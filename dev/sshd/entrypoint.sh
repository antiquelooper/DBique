#!/bin/sh
# Makes the test keys once into /keys (bind-mounted to dev/sshd-keys, git-ignored, so no private
# key is ever committed) and lets the user `dbique` log in with either.
set -e
if [ ! -f /keys/id_ed25519 ]; then
  ssh-keygen -q -t ed25519 -N "" -f /keys/id_ed25519 -C dbique-dev
  ssh-keygen -q -t ed25519 -N "dbique" -f /keys/id_ed25519_protected -C dbique-dev-protected
fi
mkdir -p /home/dbique/.ssh
cat /keys/id_ed25519.pub /keys/id_ed25519_protected.pub > /home/dbique/.ssh/authorized_keys
chown -R dbique /home/dbique/.ssh
chmod 700 /home/dbique/.ssh
chmod 600 /home/dbique/.ssh/authorized_keys
# The test user on the host has to read them.
chmod 644 /keys/*
exec /usr/sbin/sshd -D -e
