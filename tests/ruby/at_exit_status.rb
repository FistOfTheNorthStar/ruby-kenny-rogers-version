# The exit status after at_exit handlers: `exit` in a handler sets it, an exception a handler
# raises makes it 1, and $! in a handler is what ended the program. Each case is a forked
# child whose block is the "program" (minitest/autorun runs the tests from a handler and
# exits from one registered inside it).
def child(name)
  $stdout.flush
  r, w = IO.pipe
  pid = fork do
    r.close
    $stderr.reopen(w)
    $stdout.sync = true
    yield
  end
  w.close
  # (a report's first line: backtraces through `fork` list Kernel#fork under CRuby)
  err = r.read.lines.reject { |l| l.start_with?("\t") }
  _, st = Process.wait2(pid)
  puts err
  puts "#{name}: #{st.exitstatus}"
end

child("handler exits 3") { at_exit { exit 3 } }
child("handler exits false") { at_exit { exit false } }
child("handler exits true after exit 4") { at_exit { exit true }; exit 4 }
child("handler raises") { at_exit { raise "boom" } }
child("exit 4, quiet handler") { at_exit { $stdout.puts "handler" }; exit 4 }
child("last handler to exit wins") { at_exit { exit 3 }; at_exit { exit 5 } }
child("raise, then exit 3") { at_exit { exit 3 }; at_exit { raise "boom" } }
child("exit 3, then raise") { at_exit { raise "boom" }; at_exit { exit 3 } }
child("nested handler exits 7") { at_exit { at_exit { exit 7 } } }
child("abort in a handler") { at_exit { abort "aborted" } }
child("program raises, handler exits 0") { at_exit { exit 0 }; raise "main" }
child("program raises, handler quiet") { at_exit { }; raise "main" }
child("$! after exit 2") { at_exit { $stdout.puts $!.inspect, $!.status }; exit 2 }
child("$! after raise") { at_exit { $stdout.puts $!.inspect }; raise ArgumentError, "bad" }
child("$! after a normal end") { at_exit { $stdout.puts $!.inspect } }
child("$! after an earlier handler raised") { at_exit { $stdout.puts $!.inspect }; at_exit { raise "first" } }
child("$! after an earlier handler exited") { at_exit { $stdout.puts $!.inspect; exit 6 }; at_exit { exit 9 } }
child("minitest's autorun shape") do
  at_exit do
    next if $! and not ($!.kind_of?(SystemExit) and $!.success?)
    code = nil
    at_exit { exit code || false }
    code = false
  end
end
child("autorun shape, program failed") do
  at_exit do
    next if $! and not ($!.kind_of?(SystemExit) and $!.success?)
    at_exit { exit 0 }
  end
  exit 2
end
child("handlers run before the report") { at_exit { $stderr.puts "handler" }; raise "main" }
child("a handler's report leaves out the program's exception") { at_exit { raise "handler" }; raise "main" }
child("and an earlier handler's") { at_exit { raise "second" }; at_exit { raise "first" } }
child("but not a cause from inside the handler") { at_exit { begin; raise "a"; rescue; raise "b"; end }; raise "main" }
