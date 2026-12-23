#!/usr/bin/env bash
# The whole suite as CI runs it. GitHub's Macs are small virtual machines without a video decoder, and the suite plays,
# decodes and records on every core at once: what is measured in milliseconds fails there now and then, another test each
# time. A test that failed is run again by itself (twice at most), and named in the summary; the run fails when one still
# fails alone, and at once when the test program died.
#
#   scripts/ci-tests.sh
set -uo pipefail
cd "$(dirname "$0")/.."
export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.89}
log=$(mktemp)
cargo test --locked -- --skip bench 2>&1 | tee "$log"
code=${PIPESTATUS[0]}
[ "$code" = 0 ] && exit 0
grep -q '^test result: ' "$log" || { echo "The test program died (exit $code)."; exit "$code"; }
failed=$(tr -d '\r' < "$log" | sed -n 's/^test \(.*\) \.\.\. FAILED$/\1/p' | sort -u)
[ -n "$failed" ] || exit "$code"
# (cargo must not read the list of names this loop is reading; and a name that matches no test passes with none run)
again() {
  cargo test --locked -- --exact "$1" < /dev/null 2>&1 | tee "$log"
  [ "${PIPESTATUS[0]}" = 0 ] && grep -q '^test result: ok. 1 passed' "$log"
}
bad=0
while read -r t; do
  echo "::group::again, by itself: $t"
  if again "$t" || again "$t"; then ok=1; else ok=0; fi
  echo "::endgroup::"
  if [ $ok = 1 ]; then
    echo "::warning::$t failed in the full run and passed by itself"
  else
    echo "::error::$t"
    bad=1
  fi
done <<< "$failed"
exit $bad
