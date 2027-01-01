#!/bin/sh
# First on PATH in the boot recordings and in the tests that boot: the framework sync's clone
# gives an invented package, and what else would ask a remote or change the checkout (the
# updater's fetch, stash and pull) is answered with nothing. The rest goes to the real git.
for word; do
  case "$word" in fetch | pull | push | ls-remote | stash | reset | merge) exit 0 ;; esac
done
if [ "$1" = clone ]; then
  for into; do :; done
  mkdir -p "$into/Runtime"
  printf '{"name":"com.invented.bell","version":"1.2.3"}' > "$into/package.json"
  # Enough of an API that the prompt section is trimmed.
  bell=0
  while [ "$bell" -lt 60 ]; do
    bell=$((bell + 1))
    printf 'namespace Invented.Bell.Tower%s\n{\n    public abstract class InventedBellModule%s { public abstract void Ring(int times); }\n    public interface IInventedBellPost%s { void Hang(InventedBellModule%s bell); }\n}\n' "$bell" "$bell" "$bell" "$bell" > "$into/Runtime/Bell$bell.cs"
  done
  exit 0
fi
PATH="${PATH#*:}" exec git "$@"
