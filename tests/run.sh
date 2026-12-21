#!/bin/sh
# Compile every tests/ruby/*.rb with Kenny and compare against the expected output; then the
# Bundler projects in tests/bundle and the test suites in tests/test_cmd (`kenny test`).
#
#   tests/run.sh          build against the Ruby .ruby-version names (3.4)
#   tests/run.sh 4.0      build against an installed Ruby 4.0 (or 4.0.7, 3.4.11 ...)
#   KENNY_RUBY=/path/to/ruby tests/run.sh
#
# The expected output is the test's .out file, or its .X.Y.out (e.g. .4.0.out) when that Ruby
# version prints something else, or its .linux.out / .X.Y.linux.out on Linux, where CRuby
# prints other errno numbers, Fcntl constants and libm digits. A test may name extra
# `kenny run` flags in a `# kenny-run-flags: ...` line (shell-expanded, e.g.
# `$(ruby -e '...')` for a test that needs an installed gem: that `ruby` is the one the tests
# build against).
cd "$(dirname "$0")/.."

# An installed Ruby `$1` (exact, or the newest $1.*), as kenny finds it.
find_ruby() {
  for root in "$HOME/.rvm/rubies/ruby-" "$HOME/.rbenv/versions/" "$HOME/.asdf/installs/ruby/" "$HOME/.rubies/ruby-" "$HOME/.local/share/mise/installs/ruby/" "$HOME/.local/share/rv/rubies/ruby-" "/opt/rubies/ruby-"; do
    found=$(for d in "$root$1" "$root$1".*; do [ -x "$d/bin/ruby" ] && echo "${d##*[-/]} $d"; done | sort -t. -k1,1n -k2,2n -k3,3n | tail -1 | cut -d' ' -f2-)
    if [ -n "$found" ]; then echo "$found/bin/ruby"; return 0; fi
  done
  return 1
}

if [ -n "$1" ]; then
  KENNY_RUBY=$(find_ruby "$1") || { echo "no Ruby $1 installed (rvm, rbenv, asdf, chruby, mise, rv)" >&2; exit 2; }
elif [ -z "$KENNY_RUBY" ]; then
  v=$(sed -n '1{s/^ruby-//;s/@.*//;p;}' .ruby-version 2>/dev/null)
  [ -n "$v" ] && KENNY_RUBY=$(find_ruby "$v")
fi
if [ -n "$KENNY_RUBY" ]; then
  export KENNY_RUBY
  PATH="$(dirname "$KENNY_RUBY"):$PATH"
  # (the shell's gem directories belong to its own Ruby; rvm keeps a Ruby's gems apart)
  unset GEM_HOME GEM_PATH
  name=$(basename "$(dirname "$(dirname "$KENNY_RUBY")")")
  if [ -d "$HOME/.rvm/gems/$name" ] && case "$KENNY_RUBY" in "$HOME/.rvm/"*) true;; *) false;; esac; then
    export GEM_HOME="$HOME/.rvm/gems/$name" GEM_PATH="$HOME/.rvm/gems/$name:$HOME/.rvm/gems/$name@global"
  fi
fi
ver=$(ruby -e 'print RUBY_VERSION[/\A\d+\.\d+/]')
echo "Ruby $(ruby -e 'print RUBY_VERSION') ($(command -v ruby))"

os=$(uname -s | tr '[:upper:]' '[:lower:]')
# The expected output of a test whose name without extension is $1.
expected() {
  for e in "$1.$ver.$os.out" "$1.$os.out" "$1.$ver.out"; do
    [ -f "$e" ] && { echo "$e"; return; }
  done
  echo "$1.out"
}

pass=0; fail=0
for f in tests/ruby/*.rb; do
  exp=$(expected "${f%.rb}")
  flags=$(sed -n 's/^# kenny-run-flags: //p' "$f" | head -1)
  if [ -n "$flags" ]; then eval "set -- $flags"; else set --; fi
  got=$(./target/release/kenny run "$f" "$@" 2>&1)
  if [ "$got" = "$(cat "$exp")" ]; then pass=$((pass+1)); else fail=$((fail+1)); echo "FAIL $f"; printf '%s\n' "$got" | diff "$exp" - | head -20; fi
done
# Bundler projects (a Gemfile and Gemfile.lock next to test.rb): built from inside the directory
for d in tests/bundle/*/; do
  f="${d}test.rb"
  [ -f "$f" ] || continue
  exp=$(expected "${d}test")
  got=$(cd "$d" && KENNY_QUIET=1 ../../../target/release/kenny run test.rb 2>&1)
  if [ "$got" = "$(cat "$exp")" ]; then pass=$((pass+1)); else fail=$((fail+1)); echo "FAIL $f"; printf '%s\n' "$got" | diff "$exp" - | head -20; fi
done
# `kenny test` projects (tests/test_cmd/*/): the suite's output and exit status under Kenny, run
# with the arguments in `args`, against expected.out: CRuby's for the project's own test
# command (tests/test_cmd/expected.sh writes it), run times masked
. tests/test_cmd/mask.sh
for d in tests/test_cmd/*/; do
  [ -f "${d}args" ] || continue
  got=$(cd "$d" && { ../../../target/release/kenny test $(cat args) 2>&1; echo "exit $?"; } | sed "$mask" | sed "$(mask_dir)")
  if [ "$got" = "$(cat "${d}expected.out")" ]; then pass=$((pass+1)); else fail=$((fail+1)); echo "FAIL ${d}"; printf '%s\n' "$got" | diff "${d}expected.out" - | head -20; fi
done
# tools/test-diff.rb, which compares a CRuby run with a Kenny run test by test: on fixture
# results that differ (tests/test_cmd/diff), and on the RSpec suite's JSON results from both,
# which are the same
got=$(sh tests/test_cmd/diff/report.sh 2>&1)
if [ "$got" = "$(cat tests/test_cmd/diff/expected.out)" ]; then pass=$((pass+1)); else fail=$((fail+1)); echo "FAIL tests/test_cmd/diff"; printf '%s\n' "$got" | diff tests/test_cmd/diff/expected.out - | head -20; fi
# `kenny check`: a project's files that use what Kenny leaves out (tests/check/project), a
# file's, and the gems of a Gemfile.lock (the RSpec project's)
got=$(sh tests/check/report.sh 2>&1)
if [ "$got" = "$(cat tests/check/expected.out)" ]; then pass=$((pass+1)); else fail=$((fail+1)); echo "FAIL tests/check"; printf '%s\n' "$got" | diff tests/check/expected.out - | head -20; fi
tmp=$(mktemp -d)
(cd tests/test_cmd/rspec && unset BUNDLE_GEMFILE && bundle exec rspec --seed 5 --format json --out "$tmp/cruby.json" > /dev/null 2>&1
 ../../../target/release/kenny test --seed 5 --format json --out "$tmp/kenny.json" > /dev/null 2>&1)
got=$(ruby tools/test-diff.rb "$tmp/cruby.json" "$tmp/kenny.json" 2>&1 | tail -1)
if [ "$got" = "same: every test has the same result" ]; then pass=$((pass+1)); else fail=$((fail+1)); echo "FAIL tools/test-diff.rb on tests/test_cmd/rspec"; ruby tools/test-diff.rb "$tmp/cruby.json" "$tmp/kenny.json" 2>&1 | head -20; fi
rm -f "$tmp/cruby.json" "$tmp/kenny.json"; rmdir "$tmp"
# A test binary kept while the project changes: built from a copy of tests/test_cmd/rspec,
# run after tests/test_cmd/rspec_changes is copied over it (two files changed, two new). It
# compiles the changed files when they are required: the results are CRuby's for the files
# as they are now.
tmp=$(mktemp -d)
cp -R tests/test_cmd/rspec/. "$tmp"
(kenny=$PWD/target/release/kenny; changes=$PWD/tests/test_cmd/rspec_changes; cd "$tmp" && unset BUNDLE_GEMFILE
 "$kenny" test -o tests.bin > /dev/null 2>&1 && cp -R "$changes/lib" "$changes/spec" . && ./tests.bin --seed 5 --format json --out kenny.json > /dev/null 2>&1
 bundle exec rspec --seed 5 --format json --out cruby.json > /dev/null 2>&1)
got=$(ruby tools/test-diff.rb "$tmp/cruby.json" "$tmp/kenny.json" 2>&1 | tail -3)
if [ "$got" = "$(cat tests/test_cmd/rspec_changes/expected.out)" ]; then pass=$((pass+1)); else fail=$((fail+1)); echo "FAIL tests/test_cmd/rspec_changes"; ruby tools/test-diff.rb "$tmp/cruby.json" "$tmp/kenny.json" 2>&1 | head -20; fi
rm -rf "$tmp"
echo "$pass passed, $fail failed"
[ "$fail" -eq 0 ]
