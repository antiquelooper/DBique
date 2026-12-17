#!/bin/sh
# Test-only TLS files for the *-tls services in dev/docker-compose.yml: a throwaway CA and a
# server certificate for localhost / 127.0.0.1 and the services' own names (what the SSH tunnel
# tests reach them by from the sshd container), valid for 100 years. The CA key is not kept.
# Never trust test-ca.pem anywhere else. Regenerate with: sh dev/tls/gen.sh
set -eu
cd "$(dirname "$0")"
openssl req -x509 -newkey rsa:2048 -nodes -days 36500 -subj "/CN=DBique test CA" \
  -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" \
  -keyout ca-key.tmp -out test-ca.pem
openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" -keyout test-server-key.pem -out server.csr.tmp
printf '%s\n' "subjectAltName=DNS:localhost,IP:127.0.0.1,DNS:mysql-tls,DNS:postgres-tls,DNS:mongo-tls,DNS:redis-tls" "basicConstraints=CA:FALSE" \
  "keyUsage=critical,digitalSignature,keyEncipherment" "extendedKeyUsage=serverAuth" > server.ext.tmp
openssl x509 -req -in server.csr.tmp -CA test-ca.pem -CAkey ca-key.tmp -set_serial 1 -days 36500 \
  -extfile server.ext.tmp -out test-server.pem
# MongoDB wants the certificate and its key in one file.
cat test-server.pem test-server-key.pem > test-server-combined.pem
# The containers run as their own users and must read the key.
chmod 644 test-server-key.pem test-server-combined.pem
rm ca-key.tmp server.csr.tmp server.ext.tmp
