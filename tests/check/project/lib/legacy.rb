# Each of these runs under Kenny, with another result than under CRuby.
$, = ", "

def total(prices)
  sum = 0
  prices.each { |price| eval("sum += price") }
  sum
end

def sjis(text)
  text.encode("Shift_JIS")
end

module Doubling
  refine(Integer) do
    def *(other) = "#{self} times #{other}"
  end
end

b = binding
b.local_variable_set(:answer, 42)
