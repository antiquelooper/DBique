#!/bin/sh
# Seeds Redis once; the seed:done marker keeps re-runs of `compose up` from duplicating list/stream entries.
set -e
cli() { redis-cli -h redis -a dbique --no-auth-warning "$@"; }

if [ "$(cli EXISTS seed:done)" = "1" ]; then
  echo "redis already seeded"
  exit 0
fi

cli < /seed/seed.redis > /dev/null
# 300 plain keys so the key browser has something to page through.
i=1
while [ "$i" -le 300 ]; do
  echo "SET cache:item:$i value-$i"
  i=$((i + 1))
done | cli > /dev/null
cli SET seed:done 1 > /dev/null
echo "redis seeded"
