#!/usr/bin/env bash
# Acquire every source of the patched Linux engine for NEXT_FLUTTER_VERSION in one VM run.
#
# discover-flutter-linux-engine-bootstrap.sh has five stages, and each one authenticates the output
# of the stages before it by pins. This run writes those pins itself, from outputs that the same run
# has just verified, into one private directory. A single rename publishes all of it, so an
# interrupted run leaves nothing that a later one could mistake for a result. The pins file stays
# beside the sources; the builder accepts them only once pins.env names the same values.
set -euo pipefail
umask 077
export PATH=/usr/bin:/bin
readonly SCRIPT_DIR="$(cd "$(/usr/bin/dirname -- "${BASH_SOURCE[0]}")" && /usr/bin/pwd -P)"
readonly REPO="$(cd "$SCRIPT_DIR/.." && /usr/bin/pwd -P)"
"$SCRIPT_DIR/verify-online-fetch-vm-entry.sh"
source "$SCRIPT_DIR/pins.env"
readonly RESULT="$REPO/online/candidates/flutter-engine-$NEXT_FLUTTER_VERSION"
readonly STAGING="$RESULT.part"
readonly STAGE_PINS="$STAGING/pins.env"

fail() { printf 'engine sources: %s\n' "$*" >&2; exit 1; }

stage() { # DRIVER_ARGUMENTS...
    RUSTDESK_ENGINE_STAGE_PINS="$STAGE_PINS" \
        /bin/bash "$SCRIPT_DIR/discover-flutter-linux-engine-bootstrap.sh" "$@"
}

record() { # PIN_NAME FILE
    printf 'SIZE_FLUTTER_ENGINE_%s="%s"\nSHA256_FLUTTER_ENGINE_%s="%s"\n' \
        "$1" "$(/usr/bin/stat -c '%s' -- "$2")" \
        "$1" "$(/usr/bin/sha256sum "$2" | /usr/bin/awk '{print $1}')" >>"$STAGE_PINS"
}

[ "$#" -eq 0 ] || fail 'no arguments are accepted'
[ ! -e "$RESULT" ] && [ ! -L "$RESULT" ] || fail "$RESULT already exists"
if [ -e "$STAGING" ] || [ -L "$STAGING" ]; then
    /usr/bin/python3 -I -S "$SCRIPT_DIR/verify-private-tree-closure.py" --remove-private-root "$STAGING" \
        --expected-identity "$(/usr/bin/stat -c '%d:%i' -- "$STAGING")" \
        || fail 'cannot retire the sources of an interrupted run'
fi
/usr/bin/mkdir -m 0700 -- "$STAGING"
{
    printf 'ENGINE_SOURCES="%s"\nSDK_DIRECTORY="%s"\n' "$STAGING" "$REPO/online/candidates/flutter-sdk"
    printf 'FLUTTER_PRESENTATION_CANDIDATE_VERSION="%s"\n' "$NEXT_FLUTTER_VERSION"
    printf 'SIZE_FLUTTER_PRESENTATION_CANDIDATE="%s"\n' "$SIZE_NEXT_FLUTTER_LINUX"
    printf 'SHA256_FLUTTER_PRESENTATION_CANDIDATE="%s"\n' "$SHA256_NEXT_FLUTTER_LINUX"
    printf 'FLUTTER_PRESENTATION_CANDIDATE_FRAMEWORK_REVISION="%s"\n' "$NEXT_FLUTTER_FRAMEWORK_REVISION"
    printf 'FLUTTER_PRESENTATION_CANDIDATE_ENGINE_REVISION="%s"\n' "$NEXT_FLUTTER_ENGINE_REVISION"
    printf 'FLUTTER_ENGINE_SOURCE_CONTENT_HASH="%s"\n' "$NEXT_FLUTTER_ENGINE_CONTENT_HASH"
    printf 'SHA256_FLUTTER_ENGINE_DEPS="%s"\n' "$SHA256_NEXT_FLUTTER_DEPS"
    for name in BOOTSTRAP_TOOLS GRAPH GIT_METADATA; do
        printf 'FLUTTER_ENGINE_%s_SOURCE_COMMIT="%s"\n' "$name" "$RUSTDESK_ONLINE_FETCH_VM_SOURCE_COMMIT"
    done
    printf 'FLUTTER_ENGINE_SYSROOTS_SOURCE_COMMIT="%s"\n' "$RUSTDESK_ONLINE_FETCH_VM_SOURCE_COMMIT"
} >"$STAGE_PINS"
stage
record BOOTSTRAP_DISCOVERY "$STAGING/flutter-linux-engine-bootstrap/discovery.json"
stage --stage-tools
record BOOTSTRAP_TOOLS_MANIFEST "$STAGING/flutter-linux-engine-bootstrap-tools/manifest.json"
stage --stage-graph
# CIPD names a version by a tag that its owner can move. Where both engines name the same version,
# the package must still be the one that the present engine was built from.
/usr/bin/python3 -I -S - "$REPO/online/candidates/flutter-linux-engine-graph/manifest.json" \
    "$SHA256_FLUTTER_ENGINE_GRAPH_MANIFEST" "$STAGING/flutter-linux-engine-graph/manifest.json" <<'PY' \
    || fail 'a CIPD package changed although its version did not'
import hashlib, json, pathlib, sys
present = pathlib.Path(sys.argv[1]).read_bytes()
if hashlib.sha256(present).hexdigest() != sys.argv[2]:
    raise SystemExit('the manifest of the present engine differs from its pin')
def packages(data):
    return {(entry['destination'], entry['package'], entry['version']): (entry['instance_id'], entry['sha256'])
            for entry in json.loads(data)['cipd']}
old, new = packages(present), packages(pathlib.Path(sys.argv[3]).read_bytes())
same = old.keys() & new.keys()
moved = sorted(key for key in same if old[key] != new[key])
print('CIPD_PACKAGES same_version=%d moved=%d' % (len(same), len(moved)))
for key in sorted(new.keys() - old.keys()):
    print('CIPD_PACKAGE_NEW_VERSION', *key, *new[key])
if moved:
    raise SystemExit('moved: ' + repr(moved))
PY
record GRAPH_MANIFEST "$STAGING/flutter-linux-engine-graph/manifest.json"
stage --stage-git-metadata
record GIT_METADATA_MANIFEST "$STAGING/flutter-linux-engine-git-metadata/manifest.json"
stage --stage-sysroots
record SYSROOTS_MANIFEST "$STAGING/flutter-linux-engine-sysroots/manifest.json"
/usr/bin/chmod 0400 "$STAGE_PINS"
/usr/bin/sync -f "$STAGING"
/usr/bin/mv -T --no-clobber -- "$STAGING" "$RESULT"
[ ! -e "$STAGING" ] && [ -d "$RESULT" ] || fail 'cannot publish the engine sources'
/usr/bin/grep -E '^(SIZE|SHA256|FLUTTER)_' "$RESULT/pins.env"
printf 'ENGINE_SOURCES=pass flutter=%s path=online/candidates/%s\n' "$NEXT_FLUTTER_VERSION" "${RESULT##*/}"
