#!/usr/bin/env bash
# Publish the Flutter-tools freshness state after an exact offline Dart Pub resolve.
set -euo pipefail
umask 077
export PATH=/usr/bin:/bin
export LC_ALL=C

fail() {
    printf 'finalize-flutter-tools-offline: %s\n' "$*" >&2
    exit 1
}

[ "$#" -eq 3 ] \
    || fail 'usage: finalize-flutter-tools-offline.sh FLUTTER_ROOT VERSION LOCK_SHA256'
readonly FLUTTER_ROOT=$1
readonly EXPECTED_VERSION=$2
readonly EXPECTED_LOCK_SHA256=$3

# Every builder comes through here. Flutter takes its engine from the server that this variable names.
case "${FLUTTER_STORAGE_BASE_URL-unset}" in
    unset|file:///flutter-storage) ;;
    *) fail 'FLUTTER_STORAGE_BASE_URL must not redirect the Flutter engine' ;;
esac
case "$FLUTTER_ROOT" in
    /*) ;;
    *) fail 'Flutter root must be absolute' ;;
esac
[[ "$EXPECTED_VERSION" =~ ^[0-9A-Za-z][0-9A-Za-z._+-]*$ ]] \
    || fail 'expected Flutter version is malformed'
[[ "$EXPECTED_LOCK_SHA256" =~ ^[0-9a-f]{64}$ ]] \
    || fail 'expected Flutter-tools lock digest is malformed'

[ -d "$FLUTTER_ROOT" ] && [ ! -L "$FLUTTER_ROOT" ] \
    || fail 'Flutter root is not one real directory'
canonical_flutter_root="$(
    cd -P -- "$FLUTTER_ROOT" 2>/dev/null && builtin pwd -P
)" || fail 'Flutter root cannot be resolved'
[ "$canonical_flutter_root" = "$FLUTTER_ROOT" ] \
    || fail 'Flutter root is not canonical'
readonly canonical_flutter_root

readonly VERSION_FILE=$FLUTTER_ROOT/version
readonly VERSION_MANIFEST=$FLUTTER_ROOT/bin/cache/flutter.version.json
readonly TOOLS_ROOT=$FLUTTER_ROOT/packages/flutter_tools
readonly DART_TOOL_ROOT=$TOOLS_ROOT/.dart_tool
readonly PUBSPEC=$TOOLS_ROOT/pubspec.yaml
readonly LOCK=$TOOLS_ROOT/pubspec.lock
readonly PACKAGE_CONFIG=$DART_TOOL_ROOT/package_config.json
readonly MARKER=$DART_TOOL_ROOT/version
readonly CURRENT_UID=$(/usr/bin/id -u)
readonly CURRENT_GID=$(/usr/bin/id -g)

for directory in "$FLUTTER_ROOT/packages" "$TOOLS_ROOT" "$DART_TOOL_ROOT"; do
    [ -d "$directory" ] && [ ! -L "$directory" ] \
        || fail "required Flutter-tools directory is absent or ambiguous: $directory"
done
for input in "$PUBSPEC" "$LOCK" "$PACKAGE_CONFIG"; do
    [ -f "$input" ] && [ ! -L "$input" ] \
        && [ "$(/usr/bin/stat -c '%h' -- "$input")" = 1 ] \
        || fail "required Flutter-tools input is absent or ambiguous: $input"
done
[ "$(/usr/bin/stat -c '%u:%g' -- "$DART_TOOL_ROOT" "$PACKAGE_CONFIG")" = \
  "$CURRENT_UID:$CURRENT_GID
$CURRENT_UID:$CURRENT_GID" ] \
    || fail 'offline Pub output is not owned by the invoking principal'
if [ -e "$VERSION_FILE" ] || [ -L "$VERSION_FILE" ]; then
    [ -f "$VERSION_FILE" ] && [ ! -L "$VERSION_FILE" ] \
        && [ "$(/usr/bin/stat -c '%h:%s' -- "$VERSION_FILE")" = \
             "1:${#EXPECTED_VERSION}" ] \
        && [ "$(<"$VERSION_FILE")" = "$EXPECTED_VERSION" ] \
        || fail 'Flutter version file differs from the expected version'
else
    [ -f "$VERSION_MANIFEST" ] && [ ! -L "$VERSION_MANIFEST" ] \
        && [ "$(/usr/bin/stat -c '%h' -- "$VERSION_MANIFEST")" = 1 ] \
        || fail 'Flutter version identity is absent or ambiguous'
    /usr/bin/python3 -I -S - "$VERSION_MANIFEST" "$EXPECTED_VERSION" <<'PY' \
        || fail 'Flutter version manifest differs from the expected version'
import json
import os
import sys

try:
    path = sys.argv[1]
    expected = sys.argv[2]
    if os.path.getsize(path) > 4096:
        raise ValueError
    with open(path, "rb") as stream:
        manifest = json.load(stream)
    if not isinstance(manifest, dict):
        raise ValueError
    for key in ("frameworkVersion", "flutterVersion"):
        if manifest.get(key) != expected:
            raise ValueError
except (OSError, UnicodeError, ValueError, json.JSONDecodeError):
    sys.exit(1)
PY
fi
[ "$(/usr/bin/sha256sum "$LOCK" | /usr/bin/awk '{ print $1 }')" = \
  "$EXPECTED_LOCK_SHA256" ] \
    || fail 'Flutter-tools lockfile differs from its expected digest'
[ "$PUBSPEC" -ot "$LOCK" ] \
    || fail 'Flutter-tools lockfile is not newer than its pubspec'
[ "$PUBSPEC" -ot "$PACKAGE_CONFIG" ] \
    || fail 'offline Pub package configuration is not newer than its pubspec'

if ! package_count="$(
    /usr/bin/python3 -I -S - "$PACKAGE_CONFIG" <<'PY'
import json
import os
import pathlib
import sys
import urllib.parse


def invalid():
    raise ValueError


try:
    config_path = os.path.abspath(sys.argv[1])
    if os.path.getsize(config_path) > 1024 * 1024:
        invalid()
    with open(config_path, "rb") as stream:
        config = json.load(stream)
    if not isinstance(config, dict) or config.get("configVersion") != 2:
        invalid()
    packages = config.get("packages")
    if not isinstance(packages, list) or not 0 < len(packages) <= 4096:
        invalid()
    base_uri = pathlib.Path(config_path).as_uri()
    names = set()
    for package in packages:
        if not isinstance(package, dict):
            invalid()
        name = package.get("name")
        root_uri = package.get("rootUri")
        if not isinstance(name, str) or not name or name in names:
            invalid()
        if not isinstance(root_uri, str) or not root_uri:
            invalid()
        names.add(name)
        resolved = urllib.parse.urlsplit(urllib.parse.urljoin(base_uri, root_uri))
        if (resolved.scheme != "file" or resolved.netloc
                or resolved.query or resolved.fragment):
            invalid()
        root_path = urllib.parse.unquote(resolved.path)
        if not os.path.isabs(root_path):
            invalid()
        if not os.path.isfile(os.path.join(root_path, "pubspec.yaml")):
            invalid()
    print(len(packages))
except (OSError, UnicodeError, ValueError, json.JSONDecodeError):
    sys.exit(1)
PY
)"; then
    fail "offline Pub package roots do not satisfy Flutter's freshness predicate"
fi
[[ "$package_count" =~ ^[1-9][0-9]*$ ]] \
    || fail 'offline Pub package count is malformed'

if [ -e "$MARKER" ] || [ -L "$MARKER" ]; then
    [ -f "$MARKER" ] && [ ! -L "$MARKER" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$MARKER")" = \
             "$CURRENT_UID:$CURRENT_GID:644:1:${#EXPECTED_VERSION}" ] \
        && [ "$(<"$MARKER")" = "$EXPECTED_VERSION" ] \
        || fail 'existing Flutter-tools freshness marker is not exact'
else
    marker_tmp="$(mktemp "$DART_TOOL_ROOT/.version.XXXXXXXXXX")" \
        || fail 'cannot allocate the Flutter-tools freshness marker'
    cleanup_marker_tmp() {
        if [ -n "${marker_tmp:-}" ]; then
            rm -f -- "$marker_tmp"
        fi
    }
    trap cleanup_marker_tmp EXIT
    printf '%s' "$EXPECTED_VERSION" > "$marker_tmp" \
        || fail 'cannot write the Flutter-tools freshness marker'
    chmod 0644 -- "$marker_tmp" \
        || fail 'cannot protect the Flutter-tools freshness marker'
    mv -T -- "$marker_tmp" "$MARKER" \
        || fail 'cannot publish the Flutter-tools freshness marker'
    marker_tmp=
    trap - EXIT
fi
[ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$MARKER")" = \
  "$CURRENT_UID:$CURRENT_GID:644:1:${#EXPECTED_VERSION}" ] \
    && [ "$(<"$MARKER")" = "$EXPECTED_VERSION" ] \
    || fail 'published Flutter-tools freshness marker is not exact'

printf 'FLUTTER_TOOLS_OFFLINE_FRESHNESS=pass version=%s lock=%s implicit_pub=prevented\n' \
    "$EXPECTED_VERSION" "$EXPECTED_LOCK_SHA256"
