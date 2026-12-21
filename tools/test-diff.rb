#!/usr/bin/env ruby
# Compare two runs of one test suite, test by test: CRuby's and Kenny's (`kenny test`).
#
#   tools/test-diff.rb [options] CRUBY KENNY
#
# CRUBY and KENNY are the two runs' results in the same format:
#
#   RSpec JSON    rspec --format json --out FILE
#   JUnit XML     a file, or a directory of them (rspec_junit_formatter, minitest-reporters'
#                 JUnitReporter, ci_reporter ...)
#   --text        the two runs' output, compared line by line (run both with one --seed)
#
# A test is the same in both when its status (passed, failed, error, skipped), the class of
# its exception and its message are. Run times, object addresses (0x000...) and temporary
# directory names are masked first.
#
#   --backtraces     compare backtraces too (they differ by design where a built-in method
#                    has a frame under CRuby: docs/LANGUAGE.md)
#   --mask REGEXP    also mask what REGEXP matches (repeatable)
#   --text           compare two logs instead
#
# Exit status: 0 when the runs are the same, 1 when they differ, 2 when they can't be read.
# Run it with plain `ruby` (not `bundle exec`): JUnit files are read with rexml.

require "json"

class TestDiff
  Result = Struct.new(:name, :status, :type, :message, :backtrace)

  MASKS = [
    [/0x[0-9a-f]{6,}/, "0xXXXX"],
    [/\b\d{8}-\d+-[a-z0-9]+\b/, "TMPNAME"],
    [/\b\d+(?:\.\d+)?(?:e-?\d+)? ?(?:seconds?|secs?|ms|milliseconds?)\b/, "N seconds"],
  ].freeze
  # (the frameworks' own timing lines, for --text)
  TEXT_MASKS = [
    [/^Finished in .*$/, "Finished in X"],
    [/ = \d+\.\d+ s = /, " = X s = "],
    [/\(\d+\.\d+s\)$/, "(Xs)"],
  ].freeze

  def initialize(argv)
    @backtraces = false
    @text = false
    @masks = MASKS.dup
    files = []
    until argv.empty?
      case (arg = argv.shift)
      when "--backtraces" then @backtraces = true
      when "--text" then @text = true
      when "--mask" then @masks << [Regexp.new(argv.shift || usage), "MASKED"]
      when "-h", "--help" then usage(0)
      when /\A--/ then usage
      else files << arg
      end
    end
    usage unless files.size == 2
    @cruby, @kenny = files
  end

  def usage(status = 2)
    (status == 0 ? $stdout : $stderr).puts File.read(__FILE__)[/^# Compare.*?(?=^\n|^require)/m].gsub(/^# ?/, "")
    exit status
  end

  def mask(text, extra = [])
    text = text.to_s.dup
    text.force_encoding(Encoding::UTF_8)
    text = text.scrub("?") unless text.valid_encoding?
    (@masks + extra).each { |re, with| text.gsub!(re, with) }
    text
  end

  def run
    exit(@text ? text_diff : results_diff)
  rescue Errno::ENOENT, Errno::EISDIR, JSON::ParserError => e
    warn "test-diff: #{e.message[0, 300]}"
    exit 2
  end

  # ---------- reading ----------

  def read(path)
    if File.directory?(path)
      files = Dir.glob(File.join(path, "**/*.xml")).sort
      raise Errno::ENOENT, "no .xml files in #{path}" if files.empty?
      index(files.flat_map { |f| junit(File.read(f)) })
    else
      src = File.read(path)
      index(src.lstrip.start_with?("{") ? rspec_json(src) : junit(src))
    end
  end

  # Tests by a key that is the same in both runs: RSpec's id, or JUnit's class and name; a
  # key that occurs again gets a number.
  def index(results)
    seen = Hash.new(0)
    results.to_h do |key, result|
      n = (seen[key] += 1)
      [n == 1 ? key : "#{key} (#{n})", result]
    end
  end

  def rspec_json(src)
    JSON.parse(src).fetch("examples").map do |ex|
      e = ex["exception"]
      status = ex["status"] == "pending" ? "skipped" : ex["status"]
      message = e ? e["message"] : ex["pending_message"]
      [ex["id"] || "#{ex["file_path"]}:#{ex["line_number"]}", Result.new(ex["full_description"], status, e && e["class"], message, e && Array(e["backtrace"]).join("\n"))]
    end
  end

  def junit(src)
    require "rexml/document"
    doc = REXML::Document.new(src)
    REXML::XPath.match(doc, "//testcase").map do |tc|
      name = tc.attributes["name"]
      key = [tc.attributes["classname"], name].compact.join(" ")
      outcome = tc.elements["failure"] || tc.elements["error"] || tc.elements["skipped"]
      status = outcome ? { "failure" => "failed", "error" => "error", "skipped" => "skipped" }[outcome.name] : "passed"
      [key, Result.new(name, status, outcome && outcome.attributes["type"], outcome && outcome.attributes["message"], outcome && outcome.text.to_s)]
    end
  end

  # ---------- comparing ----------

  def results_diff
    cruby = read(@cruby)
    kenny = read(@kenny)
    only_cruby = cruby.keys - kenny.keys
    only_kenny = kenny.keys - cruby.keys
    changed = (cruby.keys & kenny.keys).filter_map do |key|
      lines = differences(cruby[key], kenny[key])
      [key, cruby[key].name, lines] unless lines.empty?
    end

    list("only under CRuby", only_cruby.map { |k| [k, cruby[k].name, ["#{cruby[k].status} under CRuby"]] })
    list("only under Kenny", only_kenny.map { |k| [k, kenny[k].name, ["#{kenny[k].status} under Kenny"]] })
    list("different result", changed)

    differing = only_cruby.size + only_kenny.size + changed.size
    counts = ->(h) { h.values.map(&:status).tally.sort.map { |s, n| "#{n} #{s}" }.join(", ") }
    puts "CRuby: #{cruby.size} tests (#{counts[cruby]})"
    puts "Kenny: #{kenny.size} tests (#{counts[kenny]})"
    puts differing.zero? ? "same: every test has the same result" : "#{differing} of #{(cruby.keys | kenny.keys).size} tests differ"
    differing.zero? ? 0 : 1
  end

  def differences(a, b)
    lines = []
    lines << "status: #{a.status} under CRuby, #{b.status} under Kenny" if a.status != b.status
    lines << "exception: #{a.type.inspect} under CRuby, #{b.type.inspect} under Kenny" if a.type != b.type
    lines.concat(text_difference("message", a.message, b.message))
    lines.concat(text_difference("backtrace", a.backtrace, b.backtrace)) if @backtraces
    lines
  end

  # The first line that differs, from each side.
  def text_difference(what, a, b)
    a = mask(a).strip.lines(chomp: true)
    b = mask(b).strip.lines(chomp: true)
    return [] if a == b
    i = (0...[a.size, b.size].max).find { |n| a[n] != b[n] }
    ["#{what} differs at line #{i + 1}:", "  CRuby: #{(a[i] || "(nothing)")[0, 300]}", "  Kenny: #{(b[i] || "(nothing)")[0, 300]}"]
  end

  def list(title, entries)
    return if entries.empty?
    puts "#{title} (#{entries.size}):"
    entries.each do |key, name, lines|
      puts "  #{key}#{" #{name}" if name && !key.include?(name)}"
      lines.each { |l| puts "    #{l}" }
    end
    puts
  end

  def text_diff
    a = mask(File.read(@cruby), TEXT_MASKS).lines(chomp: true)
    b = mask(File.read(@kenny), TEXT_MASKS).lines(chomp: true)
    if a == b
      puts "same: #{a.size} lines"
      return 0
    end
    # the lines each side has that the other doesn't, in order (a suite's output is mostly
    # the same lines: a full diff would bury the difference)
    i = (0...[a.size, b.size].max).find { |n| a[n] != b[n] }
    puts "the output differs from line #{i + 1}:"
    puts "  CRuby: #{(a[i] || "(nothing)")[0, 300]}"
    puts "  Kenny: #{(b[i] || "(nothing)")[0, 300]}"
    extra_a = a.tally
    extra_b = b.tally
    only_a = extra_a.sum { |l, n| [n - extra_b.fetch(l, 0), 0].max }
    only_b = extra_b.sum { |l, n| [n - extra_a.fetch(l, 0), 0].max }
    puts "#{only_a} lines only under CRuby, #{only_b} only under Kenny (of #{a.size} and #{b.size})"
    1
  end
end

TestDiff.new(ARGV).run if $0 == __FILE__
