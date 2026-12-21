# exit!(status = false): the status, no at_exit handlers, and what stdout still buffers is lost
# (stdout is a pipe here), as in CRuby.
def child(name)
  $stdout.flush
  r, w = IO.pipe
  pid = fork do
    r.close
    $stdout.reopen(w)
    $stderr.reopen(w)
    $stdout.sync = false
    yield
  end
  w.close
  out = r.read
  _, st = Process.wait2(pid)
  puts "#{name}: exit #{st.exitstatus} #{out.lines.first.to_s.sub(/\A.*: (?=no implicit)/, "").inspect}"
end

child("no argument") { exit! }
child("false") { exit! false }
child("true") { exit! true }
child("7") { exit! 7 }
child("Process.exit!") { Process.exit!(5) }
child("a String") { exit! "x" }
child("buffered output") { puts "lost"; exit! 0 }
child("flushed output") { puts "kept"; $stdout.flush; puts "lost"; exit! 0 }
child("no handlers") { at_exit { $stdout.puts "handler"; $stdout.flush }; exit! 2 }
child("ensure doesn't run") { begin; exit! 4; ensure; $stdout.puts "ensure"; $stdout.flush; end }
