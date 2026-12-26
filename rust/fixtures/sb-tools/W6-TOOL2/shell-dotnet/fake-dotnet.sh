#!/bin/sh
# A stand-in for `dotnet` (and, copied to another name, for any other tool): it logs how it was
# started and plays back what the case's plan says. It builds nothing.
d=$(dirname "$0")
{
  printf '%s' "$(basename "$0")"
  for a in "$@"; do printf ' [%s]' "$a"; done
  printf ' cwd=%s lang=%s nologo=%s telemetry=%s secret=%s\n' "$(pwd -P)" "$DOTNET_CLI_UI_LANGUAGE" \
    "$DOTNET_NOLOGO" "$DOTNET_CLI_TELEMETRY_OPTOUT" "${STRADA_TEST_PROVIDER_API_KEY:-none}"
} >> "$d/calls.log"
key=$1
for a in "$@"; do
  if [ "$a" = --no-build ]; then key=nobuild; fi
done
previous=
for a in "$@"; do
  if [ "$previous" = --results-directory ] && [ -d "$d/plan/$key.trx" ]; then cp -R "$d/plan/$key.trx/." "$a"; fi
  previous=$a
done
if [ -f "$d/plan/$key.sleep" ]; then exec sleep 20; fi
if [ -f "$d/plan/$key.out" ]; then cat "$d/plan/$key.out"; fi
if [ -f "$d/plan/$key.err" ]; then cat "$d/plan/$key.err" >&2; fi
if [ -f "$d/plan/$key.code" ]; then exit "$(cat "$d/plan/$key.code")"; fi
exit 0
