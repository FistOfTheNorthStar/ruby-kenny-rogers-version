#!/bin/sh
# Write each project's expected.out from CRuby: the output and exit status of its `cruby`
# command (what `kenny test` stands in for) with the arguments in `args`, run times masked.
#
#   tests/test_cmd/expected.sh             (with the Ruby on PATH; `bundle install` first)
cd "$(dirname "$0")"
. ./mask.sh
for d in */; do
  [ -f "${d}args" ] || continue
  (cd "$d" && { eval "$(cat cruby) $(cat args)" 2>&1; echo "exit $?"; } | sed "$mask" | sed "$(mask_dir)" > expected.out)
  echo "${d}expected.out: $(tail -1 "${d}expected.out")"
done
