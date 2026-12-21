# Uses that ask first are not findings.
begin
  require "objspace"
rescue LoadError
  nil
end

TracePoint.new(:raise) { }.enable if defined?(TracePoint)
puts RubyVM::YJIT.enabled? if defined?(RubyVM::YJIT)
Ractor.new { 1 } if Object.const_defined?(:Ractor)
jwt = JWT.encode({ "a" => 1 }, "secret", "HS256") if defined?(JWT)
