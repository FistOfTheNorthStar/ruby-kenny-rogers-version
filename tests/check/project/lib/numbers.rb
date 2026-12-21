class Integer
  def +(other)
    "#{self} plus #{other}"
  end

  # (fine: only the inlined operators can't be redefined)
  def double = self * 2
end

lines = File.readlines(__FILE__)
lines.each { |line| puts line if (line =~ /^class/)..(line =~ /^end/) }
