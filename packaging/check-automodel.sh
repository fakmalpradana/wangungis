#!/usr/bin/env bash
# Usage: check-automodel.sh <packaged wangungis-automodel>
# WANGUNGIS_ACCOUNT_URL and WANGUNGIS_LICENCE_PUBKEY must be as they were at build
# time: with both set the tool must ask to sign in, otherwise it must not.
# The full example runs in `cargo test -p wangungis-automodel`.
set -euo pipefail

bin=${1:?usage: check-automodel.sh <binary>}
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
# The tool reads HOME, then USERPROFILE.
export HOME="$home" USERPROFILE="$home"
fail() { echo "check-automodel: $1" >&2; exit 1; }

version=$("$bin" --version) || fail "--version failed"
echo "$version"
[[ $version == "wangungis-automodel "* ]] || fail "unexpected --version output"

code=0
out=$("$bin" show "$home/no-work" all 2>&1) || code=$?
echo "$out"
[ "$code" = 1 ] || fail "expected exit code 1, got $code"
if [ -n "${WANGUNGIS_ACCOUNT_URL:-}" ] && [ -n "${WANGUNGIS_LICENCE_PUBKEY:-}" ]; then
  [[ $out == *"open WangunGIS and sign in"* ]] || fail "did not ask to sign in"
else
  [[ $out != *"sign in"* ]] || fail "asked to sign in without account settings"
fi
[ ! -e "$home/.wangungis" ] || fail "made the user folder"
echo "check-automodel: ok"
