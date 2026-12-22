#!/usr/bin/env bash
# The C compiler of macos-check.sh. Build scripts want object files of Apple's C and Objective-C; `cargo check` never
# links them, so an empty one does. Everything else, such as questions about the version, goes to the real compiler.
set -euo pipefail

out= previous= compile=0
for word in "$@"; do
    [ "$previous" != -o ] || out=$word
    [ "$word" != -c ] || compile=1
    previous=$word
done
if [ "$compile" = 1 ] && [ -n "$out" ]; then
    exec cc -c -x c /dev/null -o "$out"
fi
exec cc "$@"
