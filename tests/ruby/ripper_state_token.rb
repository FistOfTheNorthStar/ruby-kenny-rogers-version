# Ripper#token and Ripper#state in a Ripper subclass's scanner events: the token's text and its
# lexer state as an Integer; nil outside a parse. (Only events CRuby and Kenny both dispatch.)
require "ripper"

class StateRecorder < Ripper
  EVENTS = %i[const ident int float ivar gvar period tstring_content embexpr_beg embexpr_end lbracket rbracket]

  attr_reader :records

  def initialize(src)
    super
    @records = []
  end

  EVENTS.each do |event|
    define_method(:"on_#{event}") do |tok|
      @records << [lineno, column, event, tok, token, state]
      tok
    end
  end
end

src = <<'SRC'
def total(items, extra = 2)
  sum = items.size + extra * 10
  label = "n #{sum} done"
  Kernel.format(label.upcase)
end
list = [1, 2.5, @ivar, $gvar]
puts total(list)
SRC

r = StateRecorder.new(src)
p [r.state, r.token]
r.parse
r.records.sort_by { |rec| rec[0, 2] }.each do |line, col, event, tok, token, state|
  puts "#{line}:#{col} #{event} #{tok.inspect} #{token.inspect} #{Ripper.lex_state_name(state)} #{state.inspect}"
end
p [r.state, r.token]
