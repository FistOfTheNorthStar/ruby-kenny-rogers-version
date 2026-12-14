# frozen_string_literal: true
#
# Ripper's parser under Kenny (see ripper.so, lib/kenny/ripper_ext.rb): Prism parses, and
# Prism::Translation::Ripper walks the tree dispatching Ripper's events; Prism.lex_compat's tokens,
# with CRuby's lexer states (KennyLexStates), are Ripper.lex's and give Ripper#token / #state in
# scanner events. `kenny build` uses this file when the program's prism Ruby library matches the
# libprism Kenny links.
require "prism"

class Ripper
  # Prism.lex_compat's tokens, and the lexer state CRuby's Ripper gives each one: Ripper.lex's
  # states, and Ripper#state's in a scanner event. Prism doesn't try to match CRuby on spaces,
  # comments and heredoc ends (Prism::LexCompat's IgnoreStateToken); these follow CRuby's lexer:
  # - A heredoc's end has the state its body ended in. CRuby lexes the body (and the end) before
  #   the rest of the opener's line, so that is the state of the token Prism lexed before the end.
  # - At a newline that isn't ignored (an on_nl, or a comment ending a line in such a state),
  #   CRuby looks ahead for a leading `.` or `&.`: comment lines on the way, their indentation
  #   and spaces at the end of the source keep the state before the newline. Code ends the
  #   look-ahead with the state BEG.
  # - A space has the state the lexer scans it in: that of the comment after it on its line
  #   (Prism's state there includes what the parser set), else the state after the token before
  #   it, which is END after a heredoc opener (its body was lexed first, the end sets END) and
  #   after a regexp end (whose own state is, as CRuby's, the state before it).
  # Elsewhere CRuby's parser can change the state between tokens (after a def's parameters, an
  # `alias` name, pattern matching's `in` ...), which the tokens don't show: those spaces and
  # comments keep Prism's state.
  module KennyLexStates
    # [Prism.lex_compat's result, the state of each of its tokens]
    def self.lex(source, filename, lineno)
      options = { filepath: filename, line: lineno, version: "current" }
      result = ::Prism.lex_compat(source, **options)
      tokens = result.value
      [result, states(tokens, heredoc_ends(source, options, tokens))]
    end

    # [line, column] of each heredoc end => the state of the token Prism lexed before it (Prism.lex,
    # in lexing order, only when there are heredocs)
    def self.heredoc_ends(source, options, tokens)
      ends = {}
      if tokens.any? { |t| t.event == :on_heredoc_end }
        prev = EXPR_BEG
        ::Prism.lex(source, **options).value.each do |token, state|
          ends[[token.location.start_line, token.location.start_column]] = prev if token.type == :HEREDOC_END
          prev = state.to_int
        end
      end
      ends
    end

    def self.states(tokens, ends)
      states = tokens.map { |t| t.state.to_int }
      after = EXPR_BEG # the state after the last token (outside heredoc bodies)
      before_nl = nil  # looking ahead past a newline: the state before it
      openers = 0      # heredocs opened on this line
      depth = 0        # in heredoc bodies: how many are open
      tokens.each_with_index do |t, i|
        event = t.event
        states[i] = ends.fetch(t.location) if event == :on_heredoc_end
        if depth > 0
          depth += 1 if event == :on_heredoc_beg
          depth -= 1 if event == :on_heredoc_end
          next
        end
        case event
        when :on_sp
          nxt = tokens[i + 1]
          if before_nl && (!nxt || nxt.event == :on_comment || leading_dot?(nxt))
            states[i] = before_nl
          elsif before_nl
            before_nl = nil
            states[i] = after = EXPR_BEG
          elsif nxt && nxt.event == :on_comment && nxt.location[0] == t.location[0]
            states[i] = nxt.state.to_int
          else
            states[i] = after
          end
        when :on_comment
          if before_nl
            states[i] = before_nl
          else
            after = states[i]
            before_nl = after if t.value.end_with?("\n") && !ignores_newline?(after)
          end
        when :on_nl
          before_nl = after
        else
          before_nl = nil
          after = event == :on_heredoc_beg || event == :on_regexp_end ? EXPR_END : states[i]
          openers += 1 if event == :on_heredoc_beg
        end
        # (the bodies of the heredocs opened on a line follow its end)
        if openers > 0 && t.value.end_with?("\n")
          depth = openers
          openers = 0
        end
      end
      states
    end

    # (CRuby's parser_yylex: no newline token in these states)
    def self.ignores_newline?(state)
      (state & (EXPR_BEG | EXPR_CLASS | EXPR_FNAME | EXPR_DOT) != 0 && state & EXPR_LABELED == 0) ||
        state & (EXPR_ARG | EXPR_LABELED) == (EXPR_ARG | EXPR_LABELED)
    end

    def self.leading_dot?(token)
      token.event == :on_period || (token.event == :on_op && token.value == "&.")
    end
  end

  # A Prism::Translation::Ripper whose events go to a ::Ripper object (a SexpBuilder, a user's
  # subclass ...), which sees the event's position through its own `lineno` / `column`, and in a
  # scanner event the token's text and lexer state through `token` / `state`.
  class KennyParser < ::Prism::Translation::Ripper
    def initialize(target, source, filename, lineno)
      super(source, filename, lineno)
      @kenny_target = target
      @kenny_line = lineno
      @kenny_scanning = false
      @kenny_tokens = nil
    end

    ::Prism::Translation::Ripper::EVENTS.each do |event|
      name = :"on_#{event}"
      scanner = ::Prism::Translation::Ripper::SCANNER_EVENTS.include?(event)
      # (a Ripper without the stdlib's ripper/core.rb has no handlers: the event's value is its
      # first argument, as Ripper's default handlers return)
      define_method(name) do |*args|
        t = @kenny_target
        if !t.respond_to?(name, true)
          args[0]
        elsif scanner
          @kenny_scanning = true
          begin
            t.__send__(name, *args)
          ensure
            @kenny_scanning = false
          end
        else
          t.__send__(name, *args)
        end
      end
      private name
    end

    def kenny_end_seen?
      !result.data_loc.nil?
    end

    # Ripper#token / #state: in a scanner event, the text and state Ripper.lex gives the token at
    # the event's position (lexed on the first call in a parse); else nil.
    def kenny_token
      kenny_lex_token&.first
    end

    def kenny_state
      kenny_lex_token&.last
    end

    private

    def kenny_lex_token
      return nil unless @kenny_scanning
      unless @kenny_tokens
        result, states = KennyLexStates.lex(source, filename, @kenny_line)
        @kenny_tokens = {}
        result.value.each_with_index { |t, i| @kenny_tokens[t.location] ||= [t.value, states[i]] }
      end
      @kenny_tokens[[lineno, column]]
    end

    def warn(fmt, *args)
      @kenny_target.__send__(:warn, fmt, *args)
    end

    def warning(fmt, *args)
      @kenny_target.__send__(:warning, fmt, *args)
    end

    def compile_error(msg)
      @kenny_target.__send__(:compile_error, msg)
    end

    def dedent_string(string, width)
      @kenny_target.__send__(:dedent_string, string, width)
    end

    # (as Prism::Translation::Ripper's, with the file name and first line number)
    def result
      @result ||= ::Prism.parse(source, filepath: filename, line: @kenny_line, partial_script: true, version: "current")
    end
  end

  class Lexer
    private

    # Ripper::Lexer#parse: Prism.lex_compat's tokens as Elems, with CRuby's states
    # (KennyLexStates); syntax errors as on_parse_error Elems in `errors`.
    def __kenny_lex(raise_errors)
      @errors = []
      @stack = []
      @buf = []
      result, states = KennyLexStates.lex(__kenny_source, filename, @__lineno)
      result.errors.each do |e|
        loc = e.location
        @errors << Elem.new([loc.start_line, loc.start_column], :on_parse_error, loc.slice, State.new(EXPR_NONE), e.message)
      end
      if raise_errors && !@errors.empty?
        raise SyntaxError, @errors.map(&:message).join(" ;")
      end
      result.value.each_with_index.map do |t, i|
        Elem.new(t.location.dup, t.event, t.value, states[i])
      end
    end
  end
end
