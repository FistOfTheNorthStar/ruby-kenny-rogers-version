# puts of an empty Array prints nothing (not an empty line), also nested and on an IO
puts []
puts [[], []]
puts "a"
puts [nil]
puts [[], "b", []]
$stdout.puts []
$stdout.puts [[]], "c"
puts
puts "end"
