# UDP datagram I/O: UDPSocket, Socket#send/recvfrom on SOCK_DGRAM, datagram boundaries,
# recvfrom_nonblock and IO.select, flags (MSG_PEEK), and a thread parked in recvfrom
require "socket"

p UDPSocket.ancestors.take(4)

# IPv4 round trip between two bound sockets
a = UDPSocket.new
a.bind("127.0.0.1", 0)
port = a.addr[1]
b = UDPSocket.new
b.bind("127.0.0.1", 0)
p a.addr.values_at(0, 2, 3), port > 0
p b.send("hello", 0, "127.0.0.1", port)
data, from = a.recvfrom(10)
p data, data.encoding, from[0], from[2], from[3], from[1] == b.addr[1]
# a reply to the sender's address, as a sockaddr String and as an Addrinfo
p a.send("reply", 0, Socket.sockaddr_in(from[1], from[3]))
p b.recv(10)
p a.send("again", 0, Addrinfo.udp("127.0.0.1", from[1]))
p b.recvfrom(10)[0]

# IPv6 on ::1
v6 = UDPSocket.new(Socket::AF_INET6)
v6.bind("::1", 0)
s6 = UDPSocket.new(:INET6)
p s6.send("six", 0, "::1", v6.addr[1])
data, from = v6.recvfrom(10)
p data, from[0], from[2], from[3], v6.local_address.ipv6?

# a connected socket: send(mesg, flags) and the receiver's recv
c = UDPSocket.new
p c.connect("127.0.0.1", port)
p c.peeraddr.values_at(0, 1, 3) == ["AF_INET", port, "127.0.0.1"]
p c.send("connected", 0)
p a.recv(20)
a.send("back", 0, "127.0.0.1", c.addr[1])
p c.recv(10)

# datagram boundaries: one send is one datagram, an empty one is "", a long one is truncated
b.send("one", 0, "127.0.0.1", port)
b.send("two", 0, "127.0.0.1", port)
p a.recvfrom(10)[0], a.recvfrom(10)[0]
b.send("", 0, "127.0.0.1", port)
b.send("abcdef", 0, "127.0.0.1", port)
p a.recvfrom(10)[0], a.recvfrom(3)[0]
p a.recvfrom_nonblock(10, exception: false)

# recvfrom_nonblock with nothing waiting, then after IO.select
begin
  a.recvfrom_nonblock(10)
rescue IO::WaitReadable => e
  p e.class, e.message, e.is_a?(IO::WaitReadable)
end
p a.recvfrom_nonblock(10, exception: false), a.recv_nonblock(10, exception: false)
b.send("ready", 0, "127.0.0.1", port)
r = IO.select([a], nil, nil, 5)
p r[0].size, r[0][0].equal?(a)
buf = +"old contents"
data, from = a.recvfrom_nonblock(10, 0, buf)
p data, data.equal?(buf), buf, from[0], from[3]
b.send("into", 0, "127.0.0.1", port)
out = +"x"
p a.recv(10, 0, out).equal?(out), out

# Socket with SOCK_DGRAM: send to a sockaddr or an Addrinfo, recvfrom gives an Addrinfo
s = Socket.new(:INET, :DGRAM)
s.bind(Addrinfo.udp("127.0.0.1", 0))
t = Socket.new(Socket::AF_INET, Socket::SOCK_DGRAM, 0)
p t.send("sock", 0, s.getsockname)
data, ai = s.recvfrom(10)
p data, ai.class, ai.ip_address, ai.socktype == Socket::SOCK_DGRAM, ai.inspect.end_with?(" UDP>")
p t.send("info", 0, s.local_address)
IO.select([s], nil, nil, 5)
data, ai = s.recvfrom_nonblock(10)
p data, ai.class, ai.ip_address
p s.recvfrom_nonblock(10, exception: false)

# no destination on an unconnected socket
[UDPSocket.new, Socket.new(:INET, :DGRAM)].each do |x|
  x.send("x", 0)
rescue SystemCallError => e
  p e.class, e.message
end

# MSG_PEEK leaves the datagram queued
b.send("peek", 0, "127.0.0.1", port)
p a.recv(10, Socket::MSG_PEEK), a.recvfrom(10, Socket::MSG_PEEK)[0], a.recvfrom(10)[0]
p a.recvfrom_nonblock(10, exception: false)

# a thread parked in recvfrom while the main thread keeps running
waiter = UDPSocket.new
waiter.bind("127.0.0.1", 0)
got = nil
th = Thread.new { got = waiter.recvfrom(10)[0] }
sum = 0
1_000_000.times { |i| sum += i }   # runs while th waits
p sum, got, th.alive?
progress = 0
5.times { sleep 0.01; progress += 1 }
p progress, got, th.alive?
b.send("wake", 0, "127.0.0.1", waiter.addr[1])
th.join
p got, th.alive?

[a, b, c, s, t, v6, s6, waiter].each(&:close)
p a.closed?
