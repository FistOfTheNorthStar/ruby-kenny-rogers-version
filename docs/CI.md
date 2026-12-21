# Running a project's tests under Kenny in CI

`kenny test` builds a project's test suite into one binary and runs it (README,
[Run your tests](../README.md#run-your-tests)). This page is about putting that next to the
CRuby run a project already has, and checking that the two agree.

Kenny is pre-alpha. Start with a **shadow job**: CRuby stays the job that decides whether a
change may merge, and a second job runs the suite under Kenny and reports where the two differ.
Make Kenny the gate only once that job has been quiet for a while, and keep a CRuby run (on the
main branch, or nightly) after that.

## Before the first run

`kenny check` in the project's directory lists what its files and gems use that Kenny leaves
out (README, [Check a project](../README.md#check-a-project)): it only reads the files, takes
seconds, and exits 1 when the project's own code has findings. Run it once by hand to see
what to expect, and keep it as a step of the shadow job if new uses should be noticed.

## The three steps

Run in the project's directory, with the project's gems installed for the Ruby it uses:

```sh
# 1. CRuby, as the project runs its tests today, writing results to a file
bundle exec rspec --seed 1234 --format progress --format json --out tmp/cruby.json

# 2. Kenny: the same arguments
kenny test --seed 1234 --format progress --format json --out tmp/kenny.json

# 3. Compare, test by test
ruby /path/to/kenny/tools/test-diff.rb tmp/cruby.json tmp/kenny.json
```

`tools/test-diff.rb` exits 0 when every test has the same status, exception class and message in
both runs, 1 when some differ (it lists them), and 2 when a result file is missing or unreadable:
a Kenny build that fails or a run that crashes shows up as that. It masks run times, object
addresses (`0x000...`) and temporary directory names; `--mask REGEXP` masks more. It reads:

| Results | How to write them |
|---|---|
| RSpec JSON | `--format json --out FILE` |
| JUnit XML (a file or a directory) | `rspec_junit_formatter`, `minitest-reporters`' `JUnitReporter`, `ci_reporter` |
| The suite's output (`--text`) | Redirect both runs to files; pass both the same `--seed` |

Minitest has no result file of its own. Without a JUnit reporter, compare the output:

```sh
bin/rails test --seed 1234 > tmp/cruby.log 2>&1
kenny test --seed 1234 > tmp/kenny.log 2>&1
ruby /path/to/kenny/tools/test-diff.rb --text tmp/cruby.log tmp/kenny.log
```

With Rails' parallel workers (`parallelize(workers: ...)`, used from 50 tests up) the order of
that output changes from run to run under CRuby too: set `PARALLEL_WORKERS=1` for both runs
when comparing text, or use a JUnit reporter.

## GitHub Actions

```yaml
jobs:
  test:                      # CRuby: decides
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - uses: ruby/setup-ruby@v1
        with: { bundler-cache: true }
      - run: bundle exec rspec

  kenny:                     # Kenny: reports
    runs-on: ubuntu-latest
    continue-on-error: true
    steps:
      - uses: actions/checkout@v7
      - uses: ruby/setup-ruby@v1
        with: { bundler-cache: true }
      - uses: actions/checkout@v7
        with:
          repository: FistOfTheNorthStar/ruby-kenny-rogers-version
          ref: <a commit you have tried>
          path: .kenny
      - uses: Swatinem/rust-cache@v2
        with: { workspaces: .kenny }
      - run: cargo build --release --manifest-path .kenny/Cargo.toml
      - name: Uses of what Kenny leaves out
        run: .kenny/target/release/kenny check || true
      - name: CRuby
        run: bundle exec rspec --seed ${{ github.run_number }} --format progress --format json --out tmp/cruby.json || true
      - name: Kenny
        run: .kenny/target/release/kenny test --seed ${{ github.run_number }} --format progress --format json --out tmp/kenny.json || true
      - name: Compare
        run: ruby .kenny/tools/test-diff.rb tmp/cruby.json tmp/kenny.json
```

The `|| true` lets the comparison run when the suite has failing tests: the Compare step is the
one that says whether Kenny agrees with CRuby. Databases and other services go into the `kenny`
job as they are in `test`. `kenny test` finds the gems where `bundler-cache` put them
(`BUNDLE_PATH`, from the environment or `.bundle/config`).

## GitLab CI

```yaml
kenny:
  stage: test
  allow_failure: true
  script:
    - git clone https://github.com/FistOfTheNorthStar/ruby-kenny-rogers-version .kenny
    - git -C .kenny checkout <a commit you have tried>
    - cargo build --release --manifest-path .kenny/Cargo.toml
    - bundle exec rspec --seed $CI_PIPELINE_IID --format progress --format json --out tmp/cruby.json || true
    - .kenny/target/release/kenny test --seed $CI_PIPELINE_IID --format progress --format json --out tmp/kenny.json || true
    - ruby .kenny/tools/test-diff.rb tmp/cruby.json tmp/kenny.json
  cache:
    key: kenny
    paths: [.kenny/target]
```

The image needs the project's Ruby, a C compiler and Rust (`cargo`).

## What the build costs

`kenny test` compiles the suite, the application and its gems each time: about 8 seconds for a
small gem's suite and 80 for `examples/blog8` (a Rails 8.1 application) on an M4 Pro; it uses
one core. `kenny test -o tmp/tests` keeps the binary, and it can be cached with a key over
everything that goes into it:

```yaml
      - uses: actions/cache@v5
        id: tests
        with:
          path: tmp/kenny-tests
          key: kenny-tests-${{ runner.os }}-${{ hashFiles('.kenny/Cargo.lock', '.ruby-version', 'Gemfile.lock', '**/*.rb', '**/*.erb', 'config/**') }}
      - if: steps.tests.outputs.cache-hit != 'true'
        run: .kenny/target/release/kenny test -o tmp/kenny-tests
      - run: tmp/kenny-tests --seed 1234
```

That saves the build only when a job is run again on the same files: a change to any Ruby file
is a new build. Splitting a suite over several jobs works as with CRuby: build once, pass the
binary on as an artifact, and give each job its share of the files as arguments.

## When the two runs differ

- A test that fails only under Kenny usually names what it needs in its message: a feature
  [docs/LANGUAGE.md](LANGUAGE.md) leaves out (`TracePoint`, an encoding other than UTF-8, a
  C function through FFI), or a C extension the build left out (`kenny test -o` prints those
  warnings; a run without `-o` prints them with `KENNY_VERBOSE=1`).
- Backtraces are compared only with `--backtraces`: CRuby lists a frame for built-in methods
  (`Integer#times`, `Kernel#require`), Kenny lists Ruby code only.
- Gems of the `development` group are left out of the binary. A suite that requires one
  (`require "pry"` in a helper) gets a LoadError: build with `BUNDLE_WITHOUT=` to put them in.
- Tests that pass under CRuby only because of its global lock can fail on Kenny's threads,
  which run on all cores: threads that share one database connection, or unsynchronised
  writes to one object. Rails' default parallel workers are processes, which are not affected.
- Anything else is a Kenny bug: please report it with the test and both messages.
