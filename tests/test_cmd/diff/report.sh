# tools/test-diff.rb on the fixture results in this directory (run by tests/run.sh, with
# `ruby` on PATH; its output is expected.out).
cd "$(dirname "$0")"
t=../../../tools/test-diff.rb
echo "== json"; ruby $t cruby.json kenny.json; echo "exit $?"
echo "== json, backtraces"; ruby $t --backtraces cruby.json kenny.json | grep -A3 "backtrace differs"
echo "== junit"; ruby $t cruby.xml kenny.xml; echo "exit $?"
echo "== text"; ruby $t --text cruby.log kenny.log; echo "exit $?"
echo "== the same"; ruby $t cruby.json cruby.json; echo "exit $?"
ruby $t --text --mask 'seed \d+' cruby.log cruby.log; echo "exit $?"
echo "== unreadable"; ruby $t cruby.json missing.json; echo "exit $?"
