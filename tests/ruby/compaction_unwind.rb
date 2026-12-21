# Compaction with the frames of every stack taken from the unwind tables (Linux:
# KENNY_GC_PRECISE=2, what a runtime built without frame pointers does; elsewhere the
# setting changes nothing): through natives that call blocks, deep in a recursion, on a
# Fiber and on a thread, and with other threads and Fibers stopped in sleep, a Queue, a
# Mutex and Fiber.yield. KENNY_GC_COMPACT_VERIFY compares that walk with the frame records'
# where a runtime has both, and pages emptied by a compaction are made inaccessible
# (KENNY_GC_COMPACT_POISON), so a reference the collector didn't update would crash.
ENV["KENNY_GC_PRECISE"] = "2"
ENV["KENNY_GC_COMPACT_VERIFY"] = "1"
ENV["KENNY_GC_COMPACT_POISON"] = "1"

def junk = Array.new(200) { |i| "junk #{i}" * 3 }
def compacts = !GC.compact.nil?
def held(tag) = Array.new(20) { |i| "#{tag}-#{i}" * 2 }

words = %w[apple banana cherry date elder fig grape]
mk = -> { words.map { |w| w + "!" } }

# natives calling blocks, nested
rows = mk.().map do |w|
  inner = mk.().select { |x| junk; x.size > w.size }
  sorted = inner.sort_by { |x| junk; -x.size }
  [w, sorted.first, { w => inner.size }.each { |k, v| junk; k + v.to_s }.size, compacts]
end
p rows

# deep in a recursion through a native
def deep(n, acc, &blk) = n.zero? ? blk.call(acc) : [n].map { |k| deep(n - 1, acc + ["d#{k}" * 2], &blk) }.first
p deep(60, []) { |acc| junk; [compacts, acc.size, acc.first, acc.last] }

# other threads stopped in sleep, Queue#pop and Mutex#synchronize, holding strings
q = Queue.new
m = Mutex.new
m.lock
ts = [
  Thread.new { a = held("sleep"); [1, 2].each { |x| sleep(0.2) if x == 2 }; [a.first, a.last] },
  Thread.new { a = held("queue"); v = [1].map { q.pop }; [a.last, v] },
  Thread.new { a = held("mutex"); m.synchronize { a.first } },
]
sleep 0.01 until ts.all? { |t| t.status == "sleep" }
r = Array.new(3) { junk; compacts }
q << "v" * 3
m.unlock
p r, ts.map(&:value)

# Fibers suspended inside a native's block (Fiber.yield and resume aren't audited, so these
# collections needn't move anything: their stacks are walked all the same)
fibers = Array.new(4) { |i| Fiber.new { a = held("fiber#{i}"); [1, 2, 3].map { |x| Fiber.yield(x); a[x] } } }
fibers.each(&:resume)
2.times { junk; GC.compact }
fibers.each(&:resume)
GC.compact
p fibers.map { |f| f.resume; f.resume }

# the collector itself on a Fiber's stack, and on another thread's
p Fiber.new { a = held("in-fiber"); [a].each { junk }; GC.compact; a[3] }.resume
p Thread.new { a = held("in-thread"); [a].each { junk }; [compacts, a[4]] }.value
