# kenny-run-flags: -I "$(ruby -e 'print Gem::Specification.find_by_name("sassc", "2.4.0").gem_dir')/lib"
# A custom SassC::Importer (not sassc-rails'): its `imports(path, parent_path)` is asked for each
# Sass @import, and what it returns is imported. CSS is printed with whitespace collapsed. The test
# runs in a temporary directory with relative names, so every path it prints is relative.
require "sassc"
require "json"
require "tmpdir"

class TestImporter < SassC::Importer
  CALLS = []

  def imports(path, parent_path)
    CALLS << [path, parent_path]
    case path
    when "inline" then Import.new("inline.scss", source: ".inline { a: 1; }")
    when "byPath" then Import.new("real")
    when "list" then [Import.new("one.scss", source: ".one { b: 1; }"), Import.new("real"), Import.new("two.scss", source: ".two { b: 2; }")]
    when "none" then []
    when "outer" then Import.new("nested/outer.scss", source: "@import 'inner';\n.outer { c: 1; }")
    when "inner" then Import.new("deep/inner.scss", source: ".inner { c: 2; }")
    when "withImport" then Import.new("with_import")
    when "named_sass" then Import.new("named.sass", source: ".named { d: 1; }")
    when "mapped" then Import.new("mapped.scss", source: ".mapped { e: 1; }", source_map_path: "mapped.scss.map")
    when "boom" then raise ArgumentError, "boom from importer"
    when "nestedBoom" then Import.new("nested_boom.scss", source: "@import 'boom';\n.nb { f: 1; }")
    when "missing" then Import.new("does-not-exist")
    end
  end
end

def render(label, src, map: false, **opts)
  TestImporter::CALLS.clear
  puts "== #{label}"
  engine = SassC::Engine.new(src, style: :expanded, importer: TestImporter, load_paths: ["lp"], **opts)
  begin
    css = engine.render
    puts "css: #{css.sub(%r{/\*# sourceMappingURL=.*\*/}m, "").split.join(" ")}"
  rescue SassC::SyntaxError => e
    puts "raised #{e.class}"
  rescue => e
    puts "raised #{e.class}: #{e.message}"
  end
  TestImporter::CALLS.each { |path, parent| puts "imports(#{path.inspect}, #{parent.inspect})" }
  if map
    json = JSON.parse(engine.source_map)
    puts "sources: #{json["sources"].inspect}"
    puts "sourcesContent: #{json["sourcesContent"].inspect}" if json.key?("sourcesContent")
  end
end

Dir.mktmpdir do |dir|
  Dir.chdir(File.realpath(dir)) do
    Dir.mkdir("lp")
    File.write("lp/_real.scss", ".real { r: 1; }\n")
    File.write("lp/_with_import.scss", "@import 'inline';\n.with-import { w: 1; }\n")
    File.write("lp/_none.scss", ".none-on-load-path { n: 1; }\n")
    File.write("lp/_declined.scss", ".declined-on-load-path { n: 1; }\n")

    render("inline source, no filename", "@import 'inline';")
    render("inline source, a filename", "@import 'inline';", filename: "main.scss")
    render("a path only", "@import 'byPath';", filename: "main.scss")
    render("an array", "@import 'list';\n.after { z: 1; }", filename: "main.scss")
    render("an empty array", "@import 'none';\n.after { z: 1; }", filename: "main.scss")
    render("nil (a file of that name is on the load path)", "@import 'declined';\n.after { z: 1; }", filename: "main.scss")
    render("nested in an inline source", "@import 'outer';", filename: "main.scss")
    render("nested in a file the importer named", "@import 'withImport';", filename: "main.scss")
    render("two in one rule, one twice", "@import 'inline', 'byPath';\n@import 'inline';", filename: "main.scss")
    render("inside a rule", ".wrap { @import 'inline'; }", filename: "main.scss")
    render("an inline source named .sass is SCSS", "@import 'named_sass';", filename: "main.scss")
    render("url() is not asked", "@import url(foo.css);\n@import 'inline';", filename: "main.scss")
    render("an exception in imports", "@import 'boom';\n@import 'inline';", filename: "main.scss")
    render("an exception in a nested import", "@import 'nestedBoom';\n@import 'inline';", filename: "main.scss")
    render("a path that isn't there", "@import 'missing';", filename: "main.scss")
    render("source map", "@import 'inline';\n@import 'byPath';\n@import 'mapped';\n.m { a: 1; }\n",
      map: true, filename: "main.scss", source_map_file: "main.css.map", source_map_contents: true)
    render("source map, no filename", "@import 'outer';\n", map: true, source_map_file: "out.map")
  end
end
