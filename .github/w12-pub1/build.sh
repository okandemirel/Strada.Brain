#!/usr/bin/env bash
# Temporary (W12-PUB1): the build and archive steps of the publish job, once per version.
set -euo pipefail
platform=$1
out=$2
for version in "$W12_OLD" "$W12_NEW" "$W12_BROKEN"; do
  (
    cd rust
    export STRADA_BUILD_VERSION=$version
    if [ "${RUNNER_OS:-}" = Windows ]; then export OPENSSL_SRC_PERL=C:/Strawberry/perl/bin/perl.exe; fi
    cargo build --release -p sb-app --bin strada
  )
  program=rust/target/release/strada
  [ -f "$program" ] || program="$program.exe"
  test "$("$program" --strada-native-version)" = "$version"
  [ "$version" = "$W12_OLD" ] || npm version "$version" --no-git-tag-version >/dev/null
  mkdir -p "$out/releases/v$version"
  node rust/ci/package-native.mjs archive "$program" "$platform" "$out/releases/v$version"
  node rust/ci/package-native.mjs sums "$out/releases/v$version"
  git checkout -q -- package.json package-lock.json
done
