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

## What the build costs, and how to pay it once

`kenny test` compiles the suite, the application and its gems: about 8 seconds for a small
gem's suite and 71 for `examples/blog8` (a Rails 8.1 application) on an M4 Pro, on one core.
That doesn't have to happen on every run. `kenny test -o tmp/kenny-tests` keeps the binary,
and a kept binary follows the project: when it starts it compares the project's own files
with what it was built from and compiles the changed ones as they are required (new files
are found as under CRuby). It only has to be built again when something outside the
project's files changes, so that is its cache key:

```yaml
      - uses: actions/cache@v5
        id: tests
        with:
          path: tmp/kenny-tests
          key: kenny-tests-${{ runner.os }}-${{ runner.arch }}-${{ hashFiles('.kenny/Cargo.lock', '.ruby-version', 'Gemfile.lock') }}
      - if: steps.tests.outputs.cache-hit != 'true'
        run: .kenny/target/release/kenny test -o tmp/kenny-tests
      - run: tmp/kenny-tests --seed 1234
```

- The binary holds the absolute paths of the files it was built from: run it in the same
  directory (GitHub Actions checks a repository out at one path; on GitLab set
  `GIT_CLONE_PATH` if the runner's build directory varies).
- Changed files are compiled at startup of the run that needs them, each time: with many
  changed files (a long-lived cache key and a big refactoring) a rebuild is the faster run.
  `KENNY_VERBOSE=1` lists them.
- A change of `BUNDLE_WITHOUT`, or of gems installed from a path outside the project, needs a
  rebuild too: put what applies into the key.

Splitting a suite over several jobs works as with CRuby: build once, pass the binary on as
an artifact, and give each job its share of the files as arguments.

## What to expect of the run itself

Measured on an M4 Pro with Ruby 3.4.13 (no YJIT), one process:

| Suite | CRuby | Kenny |
|---|---|---|
| RSpec, 5,000 examples of plain Ruby | 2.8 s | 2.5 to 2.9 s |
| Minitest, 5,000 tests of plain Ruby | 2.1 to 2.3 s | 2.0 to 2.7 s |
| The same with `parallelize_me!`, 12 threads | 2.1 s | 1.0 to 1.2 s (3x the CPU time) |
| Rails' activesupport tests | 5.4 to 6.3 s | 5.6 to 7.4 s |
| `examples/blog8`, 22 tests (bootsnap's cache warm) | 0.5 s | 1.6 s |

So a suite doesn't get faster today by moving it to Kenny as it is. On the Rails application
both parts are slower: the 170 MB binary takes 1.0 s to boot where CRuby with bootsnap takes
0.4, a file of two tests takes 0.12 s where CRuby takes 0.006, and the controller tests 0.52 s
against 0.08. Those look like costs of first use (fixtures, each template's first rendering)
that a long suite spreads out, as activesupport's 4,000 tests do; they haven't been looked
into further. Where Kenny is ahead is threads: they run on all cores, so tests that are safe
to run in parallel threads (Minitest's `parallelize_me!`, Rails' `parallelize(with:
:threads)`) scale without the cost of forked workers, where CRuby's global lock gives
nothing. Rails' default process workers run under Kenny as under CRuby.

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
