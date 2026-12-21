# Kenny Ruby — language profile

Kenny compiles Ruby ahead of time to a single native binary, like Go.

## Rule 1: a strict subset of Ruby

- **No new syntax, keywords or core APIs.** Every valid Kenny program is a valid Ruby program
  and behaves the same under CRuby (except where noted below).
- Dropped syntax and the calls that go with it (flip-flop, `END`, `callcc`, `set_trace_func`) are
  **compile errors with a clear message** in your code. In dependencies (files found via `-I`
  load paths, gems, the stdlib) they are build warnings instead, and raise `NotImplementedError`
  only if that code path actually runs. The other dropped features are found when the program
  runs: most raise there (`TracePoint` is an unknown constant, `def +` in `Integer` raises
  `NotImplementedError`), and four run with another result (`$,` / `$;`, a local assigned
  through a `Binding` or an `eval`'d string, an operator of Integer or Float redefined with
  `define_method` or a refinement, a String in an encoding Kenny has none in). `kenny check`
  lists all of them for a project and its gems before anything is built (README,
  "Check a project").
- Syntax is parsed by Prism, Ruby's official parser, so the grammar is exactly Ruby's: the
  newest one, so a build against Ruby 3.4 also accepts 4.0's syntax (a line starting with `&&`
  or `||` continuing the one before).
- Core behavior follows the Ruby the program is built against, 3.4 or 4.0 (see the README).
  In 4.0 builds `Binding#implicit_parameters` is always empty (a block's `it` / `_1` aren't in
  a Binding's locals). `ObjectSpace._id2ref` and `Ractor` are dropped in both (below).

## Rule 2: drop runtime powers that tax every program

| Dropped | Reason |
|---|---|
| Writing a caller's local variables from an `eval`'d string or through a `Binding` | Locals must be able to live in registers. `binding` and `eval` / `class_eval` / `instance_eval` of a string see a snapshot of the locals taken at the call, so `ERB#result(binding)`, `local_variable_get` and `class_eval "... #{x} ..."` reading `x` work; an assignment inside the string (or `local_variable_set`) changes the snapshot, not the variable. A block that calls `binding` or evals a string keeps the enclosing locals in its heap environment |
| Redefining Integer and Float operators (`Integer#+`, `Float#<`, `Integer#&`, ...: `+ - * / % < <= > >= == != & \| ^`) | Lets arithmetic and comparisons compile inline, on unboxed values, with no guards |
| `ObjectSpace.each_object` (except for `Class`/`Module`), `ObjectSpace._id2ref` | Heap doesn't need to be walkable; GC can move objects. Classes are tracked anyway, so `each_object(Class)` works |
| `TracePoint`, `set_trace_func` | No hooks on every call/line (a debug build flag replaces them) |
| String encodings other than UTF-8, ASCII-8BIT (binary), US-ASCII | Strings skip per-operation encoding checks. CRuby's other encodings exist as `Encoding` objects (every constant, `Encoding.find`, `list`, `aliases`, `dummy?`) so code that compares against them or looks them up runs. `String#encode` converts between UTF-8, UTF-16/32 (LE, BE, with a BOM), US-ASCII, binary, ISO-8859-1 and Windows-1252 (ASCII-only text to and from any ASCII-compatible encoding; other text raises `Encoding::UndefinedConversionError`). A String in one of those other encodings (from `encode` or `force_encoding`) reports it from `encoding`, `encode` and `valid_encoding?`, but its other methods see bytes, as a binary String's do (`length` of a UTF-16 String is its byte count) |
| `require` / `autoload` of a library by name (searched on `$LOAD_PATH`) that wasn't compiled in | Whole program is compiled together. `load` of a file, `require` of an absolute path, and `require` through a `$LOAD_PATH` directory the program added (when it mentions `$LOAD_PATH` and a literal `require` wasn't found at build time), that is new or changed since the build are compiled at runtime by the embedded JIT (Rails' code reloading in development) |
| Calling C functions through FFI (`ffi` gem) | A Kenny binary doesn't load shared libraries (C extensions are compiled in: those of the gems in Gemfile.lock, and `--ext dir`). FFI declarations still work, so a gem that binds a C library loads; calling a bound function raises `NotImplementedError`. As with the ffi gem, `ffi_lib` raises `LoadError` when the library isn't installed. The `sassc` gem (libsass through FFI) is replaced by a native Sass compiler. So are two C extensions that embed a library a Kenny binary can't link: `mini_racer` (V8) runs on the JavaScript engine ExecJS uses (QuickJS), where an `attach`ed function throws when called (JavaScript can't call back into Ruby) and `timeout:`/`max_memory:` aren't enforced; `mini_suffix` (libpsl) runs on the `public_suffix` gem |
| `Thread#raise` / `Thread#kill` landing at arbitrary instructions | Delivered only at safe points (calls, loop back-edges, IO) |
| `RubyVM::*`, `Ractor`, `$;`, `$,`, `callcc`, flip-flop, `END` | CRuby internals, superseded, or deprecated (`BEGIN` works; use `at_exit` for `END`). `RubyVM` itself is an empty module, for gems that ask it about YJIT |

Other core methods (`Array#[]`, `Hash#[]=`, `String#==`, `Integer#times`, `Array#each`, ...) can
still be redefined, subclassed or refined: their specialised paths check through the call site's
inline cache that the builtin method is the one being called, and otherwise make a normal call.
Floats can't get singleton methods or instance variables (as in CRuby, they are immediate values
or frozen).

Refinements were on this list at first, but real gems (Rack among them) use them, so they are
supported in a way that costs nothing elsewhere: `using` is lexical, so the compiler knows exactly
which call sites come after it, and only those sites use a refinement-aware lookup.

`Coverage` (the `coverage` library, which SimpleCov uses) works the same way despite the
`TracePoint` row: a program that requires `coverage` is compiled with counters (a load, add and
store into its file's table at each line event, branch target and method entry); any other
program's code is unchanged. `setup` / `start` (`lines:`, `oneshot_lines:`, `branches:`,
`methods:`, `eval:`, `:all`, or none for the plain lines array), `resume`, `suspend`,
`result(stop:, clear:)`, `peek_result`, `running?`, `state`, `supported?` and `line_stub` act as
in CRuby 3.4, with the same errors. Which lines count (`nil` or a number), the branch keys and
ids, and the method keys are those of CRuby's compiler: a file starts being measured when it is
loaded after `setup`, as in CRuby. The differences:

- Code compiled at runtime (`eval`, and files the JIT compiles) isn't measured, `eval: true`
  notwithstanding; native code (`--ext`, and Kenny's built-in replacements for stdlib files) has
  no Ruby lines to measure.
- Methods are found in the class tables, not the heap: a method removed or redefined after it
  ran is missing. A `module_function` method's two copies share a counter, so the module's copy
  counts calls through either (CRuby counts only calls through that copy).
- `line_stub` of a file that wasn't compiled in gives `nil` for every line.
- Counts follow what Kenny runs: where Kenny's library runs other code than CRuby's (Bundler
  is resolved at build time, for one) those files' counts differ.

## Rule 3: defaults that differ from CRuby

- **String literals are chilled, as in Ruby 3.4 and 4.0, except where nothing can tell.** With
  `# frozen_string_literal: true` a literal is one frozen String for the whole run (no
  allocation), and, as in CRuby, literals with the same contents (also in other files and in
  eval'd code) are the same String, which `-str` and `str.dedup` return; with `false`, a new String each time. Without the comment it is *chilled*: a new
  String each time, not frozen (`"a".equal?("a")` and `"a".frozen?` are false), and its first
  change warns under `Warning[:deprecated] = true` (as CRuby does). A chilled String shares the
  literal's bytes until it is changed, so it costs one small object. Where the compiler sees that
  the String is only read by the call it is passed to (an operand of `==` or `+`,
  `h["key"]`, `h["key"] = v`, `s.start_with?("x")`, `s.split(",")`, `"%d" % n`, `puts "..."`,
  `"abc".size`, `"x".freeze`, `s << "x"` onto a String, ...), it is the frozen literal instead,
  costing nothing. Those calls are recognised by method name, so a method of the program with
  one of those names that keeps or changes such an argument gets a frozen String where CRuby
  would pass a chilled one.
- **Metaprogramming is free during boot, slower after.** `define_method`, `class_eval`, `include`,
  `extend` work any time; after boot they invalidate caches and take a slow path.
- **`$~` / `$1`** are tracked only in methods that reference them.
- **Objects may move in memory** (the GC compacts sparse pages), but identity is stable:
  `object_id` and the default `hash` are derived from the address, and an object whose
  `object_id` or identity hash was ever taken is never moved.
- **Gems are resolved at build time.** With a `Gemfile.lock`, `kenny build` compiles the locked
  gems of the groups not in `BUNDLE_WITHOUT` (default `development:test`; `kenny test` leaves
  out only `development`); in the binary,
  `require "bundler/setup"` and `Bundler.require(*groups)` use that build-time resolution.
  Application servers in the Gemfile (Puma, Unicorn, ...) are left out: the binary is the
  server. `require "bootsnap/setup"` does nothing (there is nothing to cache).
- **`YAML.load` follows the psych of the Ruby the program is built against** (or of a psych
  gem in the lock file): with psych 3 (Ruby ≤ 3.0) it is a full load that accepts aliases and
  any class, as older gems expect; with psych 4+ it is a safe load.
- **Prism at runtime is the compiler's libprism, Ripper runs on it.** `require "prism"` loads the
  prism gem's Ruby library on libprism 1.9.0 (linked into the binary only when Prism or Ripper's
  parser is used), so it needs that library at 1.9.0: the Gemfile.lock's prism, else an installed prism
  1.9.0 gem replaces the standard library's (Ruby 3.4 ships 1.5.x, so `Prism::VERSION` is newer
  than under CRuby); otherwise `kenny build` warns and `require "prism"` raises LoadError.
  Ripper is `Prism::Translation::Ripper` sending Ripper's parser events (and `Prism.lex_compat`
  giving `Ripper.lex` its tokens, with the lexer states of spaces, comments and heredoc ends
  corrected to CRuby's): `Ripper.sexp`, `Ripper.lex` and subclasses work, and in a scanner event
  `Ripper#state` and `#token` are the state and text `Ripper.lex` gives the token at that
  position (nil outside scanner events, also in parser events). `Ripper#parse` dispatches fewer
  scanner events than CRuby: no `on_sp`, `on_nl`, `on_ignored_nl`, `on_tstring_beg`/`_end`,
  `on_comma`, `on_lparen`, `on_kw "def"` and the like, and the comments come first, without
  their newline. In heredocs `#token` is `Ripper.lex`'s text too: a heredoc's end with its
  newline, and at the start of a `<<~` body line only the indentation (`on_ignored_sp`). Lexer
  states are checked against CRuby for a test corpus; where CRuby's parser changes the state
  between two tokens (after a method definition's name or parameters, an `alias` name, pattern
  matching's `in` ...), a space or comment there can get another state. Ripper's Prism backend
  is compiled in only when code outside Ripper's own
  files evaluates the constant `Ripper` other than for its data (`Ripper::EVENTS`, `EXPR_*`,
  `Ripper.lex_state_name` ...): `Ripper.sexp`, `Ripper.lex`, `Ripper.new`, a subclass,
  `Ripper::Lexer` and so on. So `require "ripper"` alone costs nothing, and parsing reached only
  dynamically (`Object.const_get(:Ripper).sexp(src)`, an eval'd string) raises
  NotImplementedError saying so.
- **Trailing-Hash keyword arguments in dependencies.** Methods and blocks defined in files found
  via load paths (gems, the stdlib) and in `eval`'d strings take a trailing positional Hash with
  Symbol keys as their keywords — older gems still pass options that way — unless the method has
  no `**rest`, the Hash has a key it doesn't take, and there is room for it as a positional
  argument (then it stays positional, as in Ruby 3). The app's own code
  keeps today's keyword semantics (except that a Hash which would otherwise be one positional
  argument too many is taken as keywords instead of raising ArgumentError).
- **`DidYouMean` and `ARGF` load on first use** (CRuby sets them up at startup): when code
  refers to them (Rails refers to `DidYouMean`, csv to `ARGF`), or, for `DidYouMean`, to report
  an uncaught `NameError`. `ErrorHighlight.spot` returns nil (it needs
  `RubyVM::AbstractSyntaxTree`), so error messages have no `^^^^` line under the code.
- **Backtraces show only Ruby code.** Frames carry Ruby 3.4's and 4.0's labels (`Foo#bar`, `Foo.baz`,
  `block in Foo#bar`, inlined methods and blocks included), but methods built into Kenny
  (`Array#map`, `Kernel#require` ...) have no frame of their own, where CRuby lists them.
- **Every `*args` method forwards keywords as if marked `ruby2_keywords`.** Keywords collected
  into a rest parameter stay flagged (`Hash.ruby2_keywords_hash?` is true), so `m(*args)` passes
  them on as keywords; in CRuby that needs `ruby2_keywords(:name)`, without it they become a
  positional Hash.

## Rule 4: concurrency is fixed with the APIs Ruby already has

No GVL. No new concurrency API. The existing ones become lightweight:

- **`Thread.new` is a lightweight task**, like a goroutine: its own small stack, cheap to create,
  switched by a scheduler when it blocks and every 10ms for fairness.
- **Status:** threads of one process run on all cores at once (M:N): one scheduler per OS
  thread (`KENNY_THREADS`, default one per core; one under `RAILS_ENV`/`RACK_ENV=development`,
  since Rails' autoloading in development counts on a GVL), each with its own run queue, allocator and
  caches. A scheduler with nothing to run takes a waiting thread from a busy one (work
  stealing), so threads move between cores as the load changes.
- **IO doesn't stop other threads.** A thread waiting on a socket, pipe or `IO.select` yields
  its core to the other threads; a file read or write, `fsync`, or SQLite query runs as a
  blocking call, during which the core's waiting threads are handed to an idle core (or a spare
  one when all are busy) and collections go ahead without waiting for it. Ruby's
  `Fiber::Scheduler` behaviour, built in, no gem. A thread waiting on a socket, pipe or
  terminal (`read`, `gets`, `write`, `IO.select`, `accept`, `connect`, `wait_readable`) or a
  child process (`Process.wait(pid)`) is parked, also inside a `Fiber`, and woken by kqueue
  (macOS and the BSDs) or epoll (Linux) when the fd is ready: a core with nothing to run waits
  in the event loop itself, so a wake costs one OS wake-up. Name resolution (`getaddrinfo`,
  `TCPSocket.new`, `Socket.tcp` with a host name) runs on a helper OS thread while the thread
  that asked is parked, and `resolv_timeout:` ends that wait too. Closing an IO another thread waits
  on raises `IOError` ("stream closed in another thread") in it; `Thread#raise`/`kill` and
  timeouts end the wait; a forked child gets its own event loop. Sockets and pipes are
  non-blocking at the OS level, as in CRuby. `KENNY_NO_POLLER=1` turns the event loop off
  (waits then poll in 2 ms steps).
- **`Mutex`, `Queue`, `SizedQueue`, `ConditionVariable`, `Monitor`** work as documented, backed by
  the scheduler (parking, not OS blocking).
- **`Fiber`** keeps its Ruby semantics (`Enumerator#next` etc.).
- **`fork`** works with threads running: the other threads stop at a safe point first (as for
  a GC), and the child has only the thread that forked, as in CRuby. `Process._fork` is what
  `fork` calls, so a gem can hook it (ActiveSupport's ForkTracker, Discourse). Unlike CRuby, a
  `Mutex` held by one of the threads that didn't survive stays locked in the child.
- **Memory safety under races:** a data race in Ruby code can give wrong answers but never crash
  the process. Readers of Arrays, Hashes, Strings, instance variables and class tables never
  lock; writers take a per-object spin lock, only once more than one OS thread runs Ruby code.
  A buffer that grows is replaced, never freed under a reader: the old one is freed by the GC
  once no stack points into it. Racy unsynchronized writes (two threads doing `@n += 1` or
  `h[k] = v` on the same object) can lose an update, as on JRuby; use a `Mutex` as there.
- **Compatibility bar:** Ruby code that is correct on JRuby / TruffleRuby (no GVL) is correct here.
  Rails is thread-safe and already tested that way.

## Rule 5: the server is part of the binary

Like Go's `net/http`, the runtime contains an HTTP/1.1 + HTTP/2 server written in Rust.
No Puma, no Unicorn, no new API: a standard Rack `config.ru` (`run MyApp`) is the entry point,
each request runs on one of a pool of lightweight `Thread`s (`KENNY_SERVER_THREADS`, default 4
per core), and `./app` starts serving. A request that waits (on the database, a socket, `sleep`)
leaves its core to the other requests. Its limits and timeouts are Puma's defaults
(`KENNY_MAX_BODY`, `KENNY_READ_TIMEOUT`, `KENNY_KEEPALIVE_TIMEOUT`; see the README).

```
kenny build config.ru -o app
./app            # listens on $PORT (default 3000)
```

## Compatibility target

Measured, not claimed: pass rate on `ruby/spec` for the kept features, then the test suites of
Rack, Sinatra, and Rails' default gem set.
