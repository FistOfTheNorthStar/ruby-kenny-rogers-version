# Marshal keeps an exception's backtrace (DRb sends exceptions between processes: Rails'
# parallel test workers report failures that way), also one nothing has asked for yet.
class MyError < StandardError
  def initialize(msg = "custom", extra: 1)
    super(msg)
    @extra = extra
  end
  attr_reader :extra
end
def boom = raise(MyError.new("bad", extra: 7))

e = Marshal.load(Marshal.dump((boom rescue $!)))
p e.class, e.message, e.extra, e.backtrace, e.backtrace_locations
e = Marshal.load(Marshal.dump(RuntimeError.new("never raised")))
p e.message, e.backtrace
e = Marshal.load(Marshal.dump((Integer("x") rescue $!)))
p e.class, e.message, e.backtrace.last
e = Marshal.load(Marshal.dump((nil.foo rescue $!)))
p e.class, e.message, e.name, e.backtrace
p Marshal.dump(RuntimeError.new("m"))
raised = (boom rescue $!)
raised.backtrace
p Marshal.load(Marshal.dump(raised)).backtrace
raised.set_backtrace(["a:1", "b:2"])
p Marshal.load(Marshal.dump(raised)).backtrace
