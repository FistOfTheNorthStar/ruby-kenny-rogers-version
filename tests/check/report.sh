# `kenny check` on the fixture project in this directory, on one of its files, and on the gems
# of tests/test_cmd/rspec (run by tests/run.sh; its output is expected.out).
cd "$(dirname "$0")"
kenny=$PWD/../../target/release/kenny
echo "== project"; (cd project && "$kenny" check --no-gems; echo "exit $?")
echo "== project, from outside"; "$kenny" check --no-gems project | sed -n 1,2p
echo "== file"; (cd project && "$kenny" check app/tracer.rb; echo "exit $?")
echo "== gems"; (cd ../test_cmd/rspec && unset BUNDLE_GEMFILE && "$kenny" check; echo "exit $?")
echo "== gems, listed"; (cd ../test_cmd/rspec && unset BUNDLE_GEMFILE && "$kenny" check --gems | grep '^    ' | sed 's|^ *.*/gems/|    |')
