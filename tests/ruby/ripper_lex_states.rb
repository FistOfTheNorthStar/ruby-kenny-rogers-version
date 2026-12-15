# Ripper.lex gives each token CRuby's lexer state: spaces (also after a heredoc opener), comments,
# heredoc ends (plain, dash, squiggly, nested, several on a line), interpolation, keywords as
# method names, __END__
require "ripper"

# (a `$` ends a line with trailing spaces)
src = <<'CORPUS'.gsub("$\n", "   \n") + "__END__\nleft as data\n"
# a comment on the first line
x = <<PLAIN + <<-DASH
  plain #{x} text
PLAIN
    dash text
    DASH
y = <<~SQUIGGLY
  first #{y + 1} line
    second line
SQUIGGLY
foo(<<~A, <<~B)
  a
A
  b
B
outer = <<OUTER
before #{<<INNER} after
inner
INNER
OUTER
empty = <<EMPTY  # a comment after an opener
EMPTY
# a comment after a heredoc
a  =   1   # a trailing comment
# a comment after it
  # an indented one

b = "s #{a} t #@ivar u"$
z = /re/ =~ b
def end; end
obj.class
obj.then { |v| v }
x.if
  .then
puts(a, b)$
CORPUS

Ripper.lex(src).each do |pos, event, tok, state|
  # (CRuby's Ripper::Lexer gives an on_ignored_sp the State of a State)
  n = state.to_int
  n = n.to_int until n.is_a?(Integer)
  puts "#{pos.inspect} #{event} #{tok.inspect} #{Ripper.lex_state_name(n)} #{n}"
end
