# A closed file gives its buffers back when it is closed, not when the object is collected:
# a program that keeps (or hasn't yet collected) many closed File objects doesn't keep a
# read buffer for each. (2,000 of them held 128 MB.)
def rss_mb
  if File.readable?("/proc/self/statm")
    File.read("/proc/self/statm").split[1].to_i * 4096 / (1 << 20)
  else
    `ps -o rss= -p #{Process.pid}`.to_i / 1024
  end
end

files = []
before = rss_mb
2000.times do
  f = File.open(__FILE__)
  f.read(1)
  f.close
  files << f
end
p files.size
p files.all?(&:closed?)
p rss_mb - before < 64

# and a closed file is still a closed file
f = files.first
p((f.read rescue $!.class))
p((f.write("x") rescue $!.class))
p f.close

# one that is closed while its buffer holds unread and unwritten data
require "tempfile"
t = Tempfile.new("buffers")
t.write("a" * 100_000)
t.close
r = File.open(t.path)
p r.read(10)
r.close
p File.size(t.path)
w = File.open(t.path, "a")
w.write("b" * 10)
w.close
p File.size(t.path)
t.unlink
