ENV["KENNY_TEST_RESOLVE_DELAY_MS"] = "2000"
# Name resolution parks the thread: Kenny looks a host name up on a helper OS thread, so the
# core's other threads run and collections go ahead meanwhile, and resolv_timeout:,
# Thread#raise and Thread#kill end the wait. The variable above (a Kenny test aid, which
# CRuby ignores) makes every lookup of a host name take 2 s; the expected output is what
# CRuby prints with a resolver that slow. Only localhost and loopback addresses are used.
require "socket"

def now = Process.clock_gettime(Process::CLOCK_MONOTONIC)

# a port nothing listens on
server = TCPServer.new("127.0.0.1", 0)
port = server.addr[1]
server.close

# (a) other threads keep running while a lookup waits
count = 0
counter = Thread.new { loop { count += 1; sleep 0.01 } }
t0 = now
ai = Addrinfo.getaddrinfo("localhost", 80, nil, :STREAM)
took = now - t0
counter.kill
p [:slow, took >= 1.8]
p [:counted, count > 50]
p [:result, !ai.empty?, ai.first.ip?, ai.first.ip_port]

# (b) a collection doesn't wait for a lookup
resolver = Thread.new { Addrinfo.getaddrinfo("localhost", 80) }
sleep 0.2
t0 = now
Thread.new { GC.start }.join
p [:gc, now - t0 < 1]
resolver.join

# (c) TCPSocket.new with resolv_timeout:
t0 = now
begin
  TCPSocket.new("localhost", port, resolv_timeout: 1)
  p [:tcpsocket, :connected]
rescue => e
  p [:tcpsocket, e.class, e.message[/user specified timeout/], (0.8..2.0).cover?(now - t0)]
end

# (d) Socket.tcp with resolv_timeout:
t0 = now
begin
  Socket.tcp("localhost", port, resolv_timeout: 1)
  p [:tcp, :connected]
rescue => e
  p [:tcp, e.class, e.message[/user specified timeout/], (0.8..2.0).cover?(now - t0)]
end

# (e) Thread#raise and Thread#kill end the wait
got = nil
t = Thread.new do
  Addrinfo.getaddrinfo("localhost", 80)
rescue => e
  got = [e.class, e.message, now]
end
sleep 0.2
t0 = now
t.raise(RuntimeError, "stop")
t.join
p [:raise, got[0], got[1], got[2] - t0 < 1]
t = Thread.new { Addrinfo.getaddrinfo("localhost", 80) }
sleep 0.2
t0 = now
t.kill
p [:kill, t.join(1).equal?(t), now - t0 < 1, t.alive?]

# (f) many abandoned lookups
errors = Array.new(20) do
  Thread.new do
    TCPSocket.new("localhost", port, resolv_timeout: 0.2)
    nil
  rescue => e
    e.class
  end
end.map(&:value)
p [:abandoned, errors.count { |c| c == errors.first && c != nil }, errors.first]
GC.start
p [:after_gc, Array.new(1000) { |i| i.to_s }.size]

# (g) numeric hosts aren't looked up
t0 = now
a = Addrinfo.getaddrinfo("127.0.0.1", 80)
s = TCPServer.new("127.0.0.1", 0)
p [:numeric, now - t0 < 0.5, a.first.ip_address, s.addr[3]]
s.close
p :done
