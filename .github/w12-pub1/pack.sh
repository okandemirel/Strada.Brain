#!/usr/bin/env bash
# Temporary (W12-PUB1): the package as the publish job makes it, in three versions.
set -euo pipefail
out=$1
mkdir -p "$out"
boot=$(cat scripts/ci/boot-smoke.mjs)
for version in "$W12_OLD" "$W12_NEW" "$W12_BROKEN"; do
  git checkout -q -- package.json package-lock.json
  rm -f npm-shrinkwrap.json
  [ "$version" = "$W12_OLD" ] || npm version "$version" --no-git-tag-version >/dev/null
  npm shrinkwrap
  # The third version fails the health check of an update.
  [ "$version" != "$W12_BROKEN" ] || printf '#!/usr/bin/env node\nconsole.error("boot-smoke FAILED: invented for the rollback");\nprocess.exit(1);\n' > scripts/ci/boot-smoke.mjs
  node scripts/ci/check-publish-lock.mjs
  npm pack --pack-destination "$out" > pack.log 2>&1 || { tail -60 pack.log; exit 1; }
  printf '%s\n' "$boot" > scripts/ci/boot-smoke.mjs
done
git checkout -q -- package.json package-lock.json scripts/ci/boot-smoke.mjs
rm -f npm-shrinkwrap.json pack.log
ls -l "$out"
