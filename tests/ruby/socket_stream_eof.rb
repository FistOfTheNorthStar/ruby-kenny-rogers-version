# Stream sockets at end of file: recv, recv_nonblock and UNIXSocket#recvfrom return nil
require "socket"

# the three cases from issue #98
x, y = UNIXSocket.pair
x.close
p y.recv(10)
p y.recv(10)
y.close

x, y = UNIXSocket.pair
x.close
p y.recv_nonblock(10, exception: false)
y.close

server = TCPServer.new("127.0.0.1", 0)
client = TCPSocket.new("127.0.0.1", server.addr[1])
conn = server.accept
conn.close
p client.recv(5)
client.close
server.close

# recv_nonblock with exception: true at end of file
x, y = UNIXSocket.pair
x.close
p y.recv_nonblock(10)
y.close

# an outbuf is left as it was at end of file
x, y = UNIXSocket.pair
x.close
buf = +"keep"
p y.recv(10, 0, buf), buf
buf = +"keep"
p y.recv_nonblock(10, 0, buf, exception: false), buf
buf = +"keep"
p y.recv_nonblock(10, 0, buf), buf
y.close

# pending data is drained in maxlen pieces before nil
x, y = UNIXSocket.pair
x.write("abcdefgh")
x.close
got = []
while (d = y.recv(3))
  got << d
end
p got
y.close

# a half-closed peer
x, y = UNIXSocket.pair
x.close_write
p y.recv(4)
x.close
y.close

# UNIXSocket#recvfrom: data with an address, then plain nil
x, y = UNIXSocket.pair
x.write("hi")
x.close
p y.recvfrom(10)
p y.recvfrom(10)
y.close

# an open peer with no data is not end of file
x, y = UNIXSocket.pair
p y.recv_nonblock(10, exception: false)
begin
  y.recv_nonblock(10)
rescue IO::EAGAINWaitReadable => e
  p e.class
end
x.write("ok")
y.wait_readable
p y.recv_nonblock(10)
x.close
y.close
