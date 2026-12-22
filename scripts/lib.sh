#!/usr/bin/env bash
# scripts/lib.sh — shared, fail-loud helpers for the build harness (R-B9/B10).
#
# Sourced by every build script. Embodies the "one mode, the good one" discipline:
# validate the environment to EXACT pinned versions, fail loud with a precise
# message, no fallbacks, no "install latest if missing", pin every version from the
# single manifest (pins.env), and verify every fetched artifact against its pinned
# SHA-256 (fail-closed). This file RUNS NOTHING on its own — it only defines
# functions; the build scripts call them.
#
# Usage:
#   set -euo pipefail
#   SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
#   source "$SCRIPT_DIR/lib.sh"
#   load_pins
#   require_cmd cargo rustc

# Strict mode for any script that sources us (callers should also set it).
set -euo pipefail

# Resolve the repo root from this file's location (scripts/ is at repo top).
LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$LIB_DIR/.." && pwd)"
# online/, .harness-state/ and dist/ belong to the project and not to a checkout. On the host they
# are on the SSD: the storage helper names the place, and refuses if the SSD is not mounted. A
# disposable guest has them in its own copy of the repository. Large temporary files go to
# PROJECT_SCRATCH, which is never on the host's system disk either.
case " $(</proc/cmdline) " in
    *' rustdesk.verifier_vm=1 '*|*' rustdesk.online_fetch_vm=1 '*)
        PROJECT_STORAGE=$REPO_ROOT
        PROJECT_SCRATCH=/tmp
        ;;
    *)
        PROJECT_STORAGE="$(/usr/bin/python3 -I -S "$LIB_DIR/vm-transient-storage.py" inputs)" || exit 1
        PROJECT_SCRATCH=$PROJECT_STORAGE/scratch
        ;;
esac
ONLINE_STATE_ROOT="$PROJECT_STORAGE/online"
ONLINE_DIR="${ONLINE_DIR:-$ONLINE_STATE_ROOT/inputs}"
PINS_FILE="$LIB_DIR/pins.env"

# ── Logging / failure ─────────────────────────────────────────────────────────
log()  { printf '\033[0;36m[harness]\033[0m %s\n' "$*" >&2; }
warn() { printf '\033[0;33m[harness:warn]\033[0m %s\n' "$*" >&2; }
# die: print a precise message and abort the whole pipeline (no fallback path).
die()  { printf '\033[0;31m[harness:FATAL]\033[0m %s\n' "$*" >&2; exit 1; }

# ── Pin manifest ──────────────────────────────────────────────────────────────
# Load the single source of truth. Every version downstream comes from here; no
# script may resolve "latest" or a moving channel (R-B5a, R-R1).
load_pins() {
    [ -f "$PINS_FILE" ] || die "pins manifest not found: $PINS_FILE"
    # shellcheck disable=SC1090
    source "$PINS_FILE"
    [ -n "${RUST_VERSION:-}" ] || die "pins.env is missing RUST_VERSION — refusing to guess"
}

# Several worktrees of one repository share the downloads and the caches. Only then it matters which of them has which commit.
has_worktrees() {
    local common
    common="$(/usr/bin/git -C "$REPO_ROOT" rev-parse --path-format=absolute --git-common-dir)" || return 0
    [ -n "$(/usr/bin/find "$common/worktrees" -mindepth 1 -maxdepth 1 -print -quit 2>/dev/null)" ]
}

# require_cmd: each named tool MUST be on PATH, else abort.
require_cmd() {
    local missing=()
    local c
    for c in "$@"; do command -v "$c" >/dev/null 2>&1 || missing+=("$c"); done
    [ ${#missing[@]} -eq 0 ] || die "required tool(s) not found: ${missing[*]}"
}

# ── SHA-256 verification of ./online artifacts (R-B10/R-B12), fail-closed ──────
# verify_sha256 FILE EXPECTED_SHA: abort unless FILE hashes to EXPECTED_SHA. The
# R-B12 sentinel (__PENDING_R_B12__) is a HARD error — never fetch-and-trust, never
# skip the check (R-B10). Never falls back to "download it anyway".
verify_sha256() {
    local file="$1" expected="${2:-}"
    [ -n "$expected" ] || die "verify_sha256: no expected hash given for $file"
    [ "$expected" != "${SHA_PENDING:-__PENDING_R_B12__}" ] || \
        die "verify_sha256: $file is pinned to the R-B12 sentinel — record its audited provenance and class in pins.env before any fetch"
    [ -f "$file" ] || die "verify_sha256: file not found: $file"
    local got
    got="$(sha256sum "$file" | awk '{print $1}')"
    [ "$got" = "$expected" ] || die "SHA-256 mismatch for $file: expected $expected, got $got"
    log "sha256 OK: $(basename "$file")"
}

verify_sha512() {
    local file="$1" expected="${2:-}"
    [ -n "$expected" ] || die "verify_sha512: no expected hash given for $file"
    [ "$expected" != "${SHA_PENDING:-__PENDING_R_B12__}" ] || \
        die "verify_sha512: $file is pinned to the R-B12 sentinel"
    [ -f "$file" ] || die "verify_sha512: file not found: $file"
    local got
    got="$(sha512sum "$file" | awk '{print $1}')"
    [ "$got" = "$expected" ] || die "SHA-512 mismatch for $file: expected $expected, got $got"
    log "sha512 OK: $(basename "$file")"
}

# Dart 3.13 records in the root of the Pub cache which projects use it, also with --offline. Give the container a
# private root, and the packages of the pinned cache read-only inside it. Prints NUL-separated Docker arguments.
pub_cache_mount_args() { # CACHE TARGET UID GID
    local part
    printf '%s\0' --tmpfs "$2:rw,noexec,nosuid,nodev,size=16m,mode=0700,uid=$3,gid=$4"
    for part in hosted hosted-hashes git; do
        printf '%s\0' --mount "type=bind,source=$1/$part,target=$2/$part,readonly,bind-recursive=disabled"
    done
}

assert_single_online_match() {
    [ "$#" -eq 2 ] || die "assert_single_online_match requires PATTERN EXPECTED_BASENAME"
    local pattern="$1" expected="$2" matches=()
    mapfile -d '' matches < <(find "$ONLINE_DIR" -mindepth 1 -maxdepth 1 -type f -name "$pattern" -print0)
    [ "${#matches[@]}" -eq 1 ] || die "./online/$pattern must resolve to exactly one top-level regular file"
    [ "${matches[0]}" = "$ONLINE_DIR/$expected" ] || die "./online/$pattern resolved to ${matches[0]}, expected $ONLINE_DIR/$expected"
}

verify_online_glob_cardinality() {
    assert_single_online_match 'rust-1.*.tar.xz' "rust-${RUST_VERSION}.tar.xz"
    assert_single_online_match 'flutter-*.tar.xz' "flutter-${FLUTTER_VERSION}.tar.xz"
    assert_single_online_match 'llvm-*.tar.xz' "llvm-${LLVM_VERSION}.tar.xz"
    assert_single_online_match 'flutter-windows-*.zip' "flutter-windows-${FLUTTER_VERSION}.zip"
}

