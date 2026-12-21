# minitest/autorun as a CI job runs it: the tests run from an at_exit handler, which finds
# minitest's plugins with Gem.find_files, and the exit status says whether they passed.
require "bundler/setup"
require "minitest"

p Gem.find_files("minitest/*_plugin.rb").map { |f| f.sub(/.*\/gems\//, "") }
p Gem.find_files("minitest/pride_plugin").size, Gem.find_files("minitest/no_such_file").size

def run_suite(name, args = [])
  $stdout.flush
  r, w = IO.pipe
  pid = fork do
    r.close
    $stdout.reopen(w)
    $stderr.reopen(w)
    ARGV.replace(["--seed", "42", *args])
    require "minitest/autorun"
    yield
  end
  w.close
  out = r.read.gsub(/Finished in [\d.e-]+s, [\d.e-]+ runs\/s, [\d.e-]+ assertions\/s\./, "Finished in X.")
  _, st = Process.wait2(pid)
  # (of an uncaught exception's report only the first line: the rest is its backtrace)
  out = out.lines.first if out.include?("\tfrom ")
  puts "== #{name}: exit #{st.exitstatus}", out
end

run_suite("passing") do
  Class.new(Minitest::Test) do
    def self.name = "PassingTest"
    def test_adds = assert_equal(4, 2 + 2)
    def test_includes = assert_includes([1, 2], 2)
  end
end
run_suite("failing") do
  Class.new(Minitest::Test) do
    def self.name = "FailingTest"
    def test_ok = assert(true)
    def test_fails = assert_equal(5, 2 + 2, "sum")
    def test_skips = skip("later")
  end
end
run_suite("erroring, verbose", ["-v"]) do
  Class.new(Minitest::Test) do
    def self.name = "ErrorTest"
    def test_raises = assert_equal("a", nil.upcase)
  end
end
# a program that fails before the tests run doesn't run them
run_suite("load error") do
  Class.new(Minitest::Test) { def test_never = flunk }
  raise ArgumentError, "bad setup"
end
