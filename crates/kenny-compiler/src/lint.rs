//! `kenny check` for a project: what in a Ruby file uses a feature Kenny leaves out
//! (docs/LANGUAGE.md, rule 2), found from the syntax tree alone, without compiling.
//!
//! Three kinds of finding: code that doesn't compile, code that raises when it is reached,
//! and code that runs with another result than under CRuby. Only uses the source shows are
//! found: `Object.const_get(:TracePoint)`, or an operator redefined through `send` with a
//! computed name, are not. A use behind `defined?(TracePoint)` (anywhere in the file), and a
//! `require` in a `begin` that rescues LoadError, are taken to be optional and not reported.

use ruby_prism::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Severity {
    /// The compiler rejects it (in a dependency's file: compiles to a raise).
    Build,
    /// Raises when reached.
    Raises,
    /// Runs, with another result than under CRuby.
    Differs,
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub line: usize,
    pub severity: Severity,
    /// A short name for the feature: findings are grouped by it.
    pub rule: &'static str,
    pub message: String,
}

/// Integer's and Float's operators that compile inline (docs/LANGUAGE.md).
const OPERATORS: &[&[u8]] = &[b"+", b"-", b"*", b"/", b"%", b"<", b"<=", b">", b">=", b"==", b"!=", b"&", b"|", b"^"];

/// Standard libraries that are C extensions Kenny has no replacement for.
const MISSING_LIBS: &[&str] = &["objspace", "fiddle", "pty"];

/// The encodings Strings can be in or `encode` converts between, as `canon` writes them.
const ENCODINGS: &[&str] = &[
    "UTF-8", "UTF8", "CP65001", "ASCII-8BIT", "BINARY", "US-ASCII", "ASCII", "ANSI-X3.4-1968", "646", "UTF-16", "UTF-16LE", "UTF-16BE", "UTF-32", "UTF-32LE", "UTF-32BE", "ISO-8859-1",
    "ISO8859-1", "LATIN1", "WINDOWS-1252", "CP1252", "LOCALE", "EXTERNAL", "INTERNAL", "FILESYSTEM",
];

fn canon(name: &[u8]) -> String {
    String::from_utf8_lossy(name).to_ascii_uppercase().replace('_', "-")
}

fn supported_encoding(name: &[u8]) -> bool {
    ENCODINGS.contains(&canon(name).as_str())
}

/// Whether a string is the name of one of CRuby's other encodings (and not, say, the
/// algorithm given to `JWT.encode`).
fn other_encoding(name: &[u8]) -> bool {
    let n = canon(name);
    let digit_after = |p: &str| n.strip_prefix(p).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    const NAMES: &[&str] = &["SHIFT-JIS", "SJIS", "EUCJP", "EUCKR", "EUCTW", "EUCCN", "GBK", "BIG5", "UTF-7", "UTF7", "UTF8-MAC", "UTF-8-MAC", "UTF-8-HFS", "CESU-8", "EMACS-MULE", "MACJAPANESE", "MACJAPAN", "PCK", "JOHAB", "UHC"];
    const PREFIXES: &[&str] = &["SHIFT-JIS", "SJIS-", "WINDOWS-", "EUC-", "EUCJP-", "BIG5-", "ISO-2022-", "STATELESS-ISO-2022-", "KOI8-", "TIS-", "MAC", "UTF8-", "GB"];
    !supported_encoding(name) && (NAMES.contains(&n.as_str()) || PREFIXES.iter().any(|p| n.starts_with(p)) || ["CP", "IBM", "ISO-8859-", "ISO8859-"].iter().any(|p| digit_after(p)))
}

pub fn lint(src: &[u8]) -> Vec<Finding> {
    let result = parse(src);
    let mut starts = vec![0];
    starts.extend(src.iter().enumerate().filter(|(_, c)| **c == b'\n').map(|(i, _)| i + 1));
    let mut v = Lint { starts, out: Vec::new(), guarded: Vec::new(), optional_require: 0, number: None, scopes: Vec::new() };
    if let Some(e) = result.errors().next() {
        // (nothing else: the tree of a file that doesn't parse says little)
        let line = v.line(e.location().start_offset());
        v.out.push(Finding { line, severity: Severity::Build, rule: "syntax error", message: format!("syntax error: {}", e.message()) });
        return v.out;
    }
    let root = result.node();
    let mut g = Guards { names: Vec::new() };
    g.visit(&root);
    v.guarded = g.names;
    v.source_encoding(src);
    v.visit(&root);
    v.out.sort_by_key(|f| f.line);
    v.out
}

/// The constants a file asks about before using them: `defined?(TracePoint)`,
/// `const_defined?(:Ractor)`.
struct Guards {
    names: Vec<Vec<u8>>,
}

impl<'pr> Visit<'pr> for Guards {
    fn visit_defined_node(&mut self, node: &DefinedNode<'pr>) {
        let mut n = node.value();
        // (`defined?(RubyVM::YJIT.enabled?)` asks about RubyVM::YJIT too)
        while let Some(c) = n.as_call_node() {
            match c.receiver() {
                Some(r) => n = r,
                None => return,
            }
        }
        if n.as_constant_read_node().is_some() || n.as_constant_path_node().is_some() {
            self.names.push(n.location().as_slice().to_vec());
        }
    }
    fn visit_call_node(&mut self, node: &CallNode<'pr>) {
        if node.name().as_slice() == b"const_defined?" {
            if let Some(a) = node.arguments().and_then(|a| a.arguments().iter().next()) {
                let name = a.as_symbol_node().map(|s| s.unescaped().to_vec()).or_else(|| a.as_string_node().map(|s| s.unescaped().to_vec()));
                if let Some(mut name) = name {
                    if let Some(r) = node.receiver().filter(|r| r.as_constant_read_node().is_some_and(|c| c.name().as_slice() != b"Object")) {
                        let mut full = r.location().as_slice().to_vec();
                        full.extend_from_slice(b"::");
                        full.append(&mut name);
                        name = full;
                    }
                    self.names.push(name);
                }
            }
        }
        visit_call_node(self, node);
    }
}

/// `Integer`, `::Float`: the class whose operators can't be redefined.
fn number_class(n: &Node) -> Option<&'static str> {
    match n.location().as_slice().strip_prefix(b"::").unwrap_or(n.location().as_slice()) {
        b"Integer" => Some("Integer"),
        b"Float" => Some("Float"),
        _ => None,
    }
}

fn is_const(n: &Node, name: &[u8]) -> bool {
    (n.as_constant_read_node().is_some() || n.as_constant_path_node().is_some()) && n.location().as_slice().strip_prefix(b"::").unwrap_or(n.location().as_slice()) == name
}

fn literal(n: &Node) -> Option<Vec<u8>> {
    n.as_symbol_node().map(|s| s.unescaped().to_vec()).or_else(|| n.as_string_node().map(|s| s.unescaped().to_vec()))
}

struct Lint {
    starts: Vec<usize>,
    out: Vec<Finding>,
    guarded: Vec<Vec<u8>>,
    /// inside a `begin` that rescues LoadError
    optional_require: usize,
    /// inside `class Integer` / `Integer.class_eval do` (false) or `refine(Integer) do` (true)
    number: Option<(&'static str, bool)>,
    /// the local variables of the scopes around, innermost last; `true` for a scope that
    /// doesn't see the ones outside it (a method, a class body, the file)
    scopes: Vec<(bool, Vec<Vec<u8>>)>,
}

impl Lint {
    fn line(&self, offset: usize) -> usize {
        self.starts.partition_point(|&s| s <= offset)
    }

    fn add(&mut self, offset: usize, severity: Severity, rule: &'static str, message: String) {
        let line = self.line(offset);
        self.out.push(Finding { line, severity, rule, message });
    }

    fn is_guarded(&self, name: &[u8]) -> bool {
        let name = name.strip_prefix(b"::").unwrap_or(name);
        self.guarded.iter().any(|g| {
            let g = g.strip_prefix(b"::").unwrap_or(g);
            g == name || (name.starts_with(g) && name[g.len()..].starts_with(b"::"))
        })
    }

    fn sees_local(&self, name: &[u8]) -> bool {
        for (closed, locals) in self.scopes.iter().rev() {
            if locals.iter().any(|l| l == name) {
                return true;
            }
            if *closed {
                break;
            }
        }
        false
    }

    fn scope<'pr>(&mut self, closed: bool, locals: ConstantList<'pr>, f: impl FnOnce(&mut Self)) {
        self.scopes.push((closed, locals.iter().map(|l| l.as_slice().to_vec()).collect()));
        let number = if closed { self.number.take() } else { self.number };
        f(self);
        self.number = number;
        self.scopes.pop();
    }

    /// `# encoding: shift_jis` in the first two lines of a file with non-ASCII bytes: Kenny
    /// reads every source file as UTF-8.
    fn source_encoding(&mut self, src: &[u8]) {
        if src.is_ascii() {
            return;
        }
        for (i, line) in src.split(|c| *c == b'\n').take(2).enumerate() {
            if !line.starts_with(b"#") {
                continue;
            }
            let Some(at) = line.windows(6).position(|w| w == b"coding") else { continue };
            let rest = &line[at + 6..];
            if !matches!(rest.first(), Some(b':' | b'=')) {
                continue;
            }
            let name: Vec<u8> = rest[1..].iter().copied().skip_while(|c| *c == b' ').take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.')).collect();
            if !name.is_empty() && !matches!(canon(&name).as_str(), "UTF-8" | "UTF8" | "CP65001") {
                let name = String::from_utf8_lossy(&name).into_owned();
                self.out.push(Finding { line: i + 1, severity: Severity::Differs, rule: "encoding", message: format!("source encoding {name}: Kenny reads source files as UTF-8, so this file's non-ASCII String literals are UTF-8 Strings with the same bytes") });
            }
        }
    }

    fn constant(&mut self, node: &Node) {
        let text = node.location().as_slice();
        let name = text.strip_prefix(b"::").unwrap_or(text);
        let (rule, what) = match name {
            b"TracePoint" => ("TracePoint", "TracePoint"),
            b"Ractor" => ("Ractor", "Ractor"),
            _ if name.starts_with(b"RubyVM::") => ("RubyVM", ""),
            _ => return,
        };
        if self.is_guarded(name) {
            return;
        }
        let what = if what.is_empty() { String::from_utf8_lossy(name).into_owned() } else { what.to_string() };
        self.add(node.location().start_offset(), Severity::Raises, rule, format!("{what} doesn't exist under Kenny (NameError)"));
    }

    /// The names a string of Ruby code assigns to, outside its own methods and classes.
    fn assigned_in(code: &[u8]) -> Vec<Vec<u8>> {
        struct W(Vec<Vec<u8>>);
        impl<'pr> Visit<'pr> for W {
            fn visit_def_node(&mut self, _: &DefNode<'pr>) {}
            fn visit_class_node(&mut self, _: &ClassNode<'pr>) {}
            fn visit_module_node(&mut self, _: &ModuleNode<'pr>) {}
            fn visit_singleton_class_node(&mut self, _: &SingletonClassNode<'pr>) {}
            fn visit_local_variable_write_node(&mut self, node: &LocalVariableWriteNode<'pr>) {
                self.0.push(node.name().as_slice().to_vec());
                visit_local_variable_write_node(self, node);
            }
            fn visit_local_variable_operator_write_node(&mut self, node: &LocalVariableOperatorWriteNode<'pr>) {
                self.0.push(node.name().as_slice().to_vec());
                visit_local_variable_operator_write_node(self, node);
            }
            fn visit_local_variable_or_write_node(&mut self, node: &LocalVariableOrWriteNode<'pr>) {
                self.0.push(node.name().as_slice().to_vec());
                visit_local_variable_or_write_node(self, node);
            }
            fn visit_local_variable_and_write_node(&mut self, node: &LocalVariableAndWriteNode<'pr>) {
                self.0.push(node.name().as_slice().to_vec());
                visit_local_variable_and_write_node(self, node);
            }
            fn visit_local_variable_target_node(&mut self, node: &LocalVariableTargetNode<'pr>) {
                self.0.push(node.name().as_slice().to_vec());
            }
        }
        let result = parse(code);
        if result.errors().next().is_some() {
            return Vec::new();
        }
        let mut w = W(Vec::new());
        w.visit(&result.node());
        w.0
    }

    fn global(&mut self, name: &[u8], offset: usize) {
        let message = match name {
            b"$," | b"$OFS" | b"$OUTPUT_FIELD_SEPARATOR" => "assigning $, has no effect: Array#join and print don't use it",
            b"$;" | b"$FS" | b"$FIELD_SEPARATOR" => "assigning $; has no effect: String#split doesn't use it",
            _ => return,
        };
        self.add(offset, Severity::Differs, "$, and $;", message.into());
    }

    /// An argument that names an encoding Kenny has no Strings in.
    fn encoding_argument(&mut self, method: &[u8], arg: &Node) {
        let name = if let Some(s) = arg.as_string_node() {
            if !other_encoding(s.unescaped()) {
                return;
            }
            s.unescaped().to_vec()
        } else if let Some(c) = arg.as_constant_path_node().filter(|c| c.parent().is_some_and(|p| is_const(&p, b"Encoding"))) {
            match c.name() {
                Some(n) => n.as_slice().to_vec(),
                None => return,
            }
        } else {
            return;
        };
        if supported_encoding(&name) {
            return;
        }
        let name = String::from_utf8_lossy(&name).into_owned();
        let method = String::from_utf8_lossy(method).into_owned();
        let message = if method.starts_with("encode") {
            format!("{method} with {name}: only ASCII text converts (other text raises); Kenny converts between UTF-8, UTF-16, UTF-32, ISO-8859-1 and Windows-1252")
        } else {
            format!("{method} with {name}: a String in that encoding is handled as bytes (its length is its byte count)")
        };
        self.add(arg.location().start_offset(), Severity::Differs, "encoding", message);
    }

    fn call(&mut self, node: &CallNode) {
        let name = node.name().as_slice();
        let at = node.location().start_offset();
        let args: Vec<Node> = node.arguments().map(|a| a.arguments().iter().collect()).unwrap_or_default();
        let recv = node.receiver();
        let on = |c: &[u8]| recv.as_ref().is_some_and(|r| is_const(r, c));
        match name {
            b"callcc" if recv.is_none() => self.add(at, Severity::Build, "callcc", "callcc is not supported".into()),
            b"set_trace_func" if recv.is_none() => self.add(at, Severity::Build, "set_trace_func", "set_trace_func is not supported".into()),
            b"trace_var" | b"untrace_var" if recv.is_none() => {
                let name = String::from_utf8_lossy(name).into_owned();
                self.add(at, Severity::Raises, "trace_var", format!("{name} doesn't exist under Kenny (NoMethodError)"));
            }
            b"each_object" if on(b"ObjectSpace") => {
                // works for Class, Module and singleton classes; an argument the source
                // doesn't name (a variable) is taken to be one of those
                let fine = match args.first() {
                    None => false,
                    Some(a) if a.as_constant_read_node().is_some() || a.as_constant_path_node().is_some() => is_const(a, b"Class") || is_const(a, b"Module"),
                    Some(_) => true,
                };
                if !fine {
                    self.add(at, Severity::Raises, "ObjectSpace.each_object", "ObjectSpace.each_object works for Class and Module only (NotImplementedError for other objects)".into());
                }
            }
            b"_id2ref" if on(b"ObjectSpace") => self.add(at, Severity::Raises, "ObjectSpace._id2ref", "ObjectSpace._id2ref doesn't exist under Kenny (NoMethodError)".into()),
            b"scheduler" | b"set_scheduler" if on(b"Fiber") => {
                let name = String::from_utf8_lossy(name).into_owned();
                self.add(at, Severity::Raises, "Fiber scheduler", format!("Fiber.{name} doesn't exist under Kenny (NoMethodError): threads don't block each other on IO without a scheduler"));
            }
            _ if on(b"RubyVM") && !self.is_guarded(b"RubyVM") => {
                let name = String::from_utf8_lossy(name).into_owned();
                self.add(at, Severity::Raises, "RubyVM", format!("RubyVM.{name} doesn't exist under Kenny (NoMethodError): RubyVM is an empty module"));
            }
            b"require" if recv.is_none() && self.optional_require == 0 => {
                if let Some(lib) = args.first().and_then(|a| a.as_string_node()).map(|s| String::from_utf8_lossy(s.unescaped()).into_owned()) {
                    if MISSING_LIBS.iter().any(|m| lib == *m || lib.strip_prefix(m).is_some_and(|r| r.starts_with('/'))) {
                        self.add(at, Severity::Raises, "require", format!("require \"{lib}\": Kenny has no {} library (LoadError)", lib.split('/').next().unwrap_or(&lib)));
                    }
                }
            }
            b"extend" | b"include" if args.iter().any(|a| is_const(a, b"FFI::Library")) => {
                self.add(at, Severity::Raises, "FFI", "FFI::Library: the declarations load, but calling a bound C function raises NotImplementedError".into());
            }
            b"local_variable_set" => self.add(at, Severity::Differs, "local_variable_set", "local_variable_set changes the Binding's copy of the variable, not the variable".into()),
            b"eval" | b"instance_eval" | b"class_eval" | b"module_eval" => {
                if let Some(code) = args.first().and_then(|a| a.as_string_node()) {
                    let mut names: Vec<Vec<u8>> = Self::assigned_in(code.unescaped()).into_iter().filter(|n| self.sees_local(n)).collect();
                    names.dedup();
                    if let Some(n) = names.first() {
                        let (n, name) = (String::from_utf8_lossy(n).into_owned(), String::from_utf8_lossy(name).into_owned());
                        self.add(at, Severity::Differs, "eval assigns a local", format!("the string given to {name} assigns the local variable {n}: under Kenny the assignment isn't seen outside the string"));
                    }
                }
            }
            b"encode" | b"encode!" | b"force_encoding" if recv.is_some() => {
                for a in &args {
                    self.encoding_argument(name, a);
                }
            }
            b"define_method" | b"send" | b"__send__" | b"public_send" => {
                // `Integer.define_method(:+)`, `Integer.send(:define_method, :+)`, and
                // `define_method(:+)` in `class Integer`
                let class = match &recv {
                    Some(r) => number_class(r),
                    None => self.number.map(|(c, _)| c),
                };
                let mut names = args.iter().filter_map(literal);
                let defines = name == b"define_method" || names.next().is_some_and(|n| n == b"define_method");
                if let (Some(class), true, Some(op)) = (class, defines, names.next()) {
                    if OPERATORS.contains(&op.as_slice()) {
                        let op = String::from_utf8_lossy(&op).into_owned();
                        self.add(at, Severity::Differs, "Integer and Float operators", format!("{class}#{op} can't be redefined: `a {op} b` keeps calling the built-in one"));
                    }
                }
            }
            _ => {}
        }
    }
}

impl<'pr> Visit<'pr> for Lint {
    fn visit_program_node(&mut self, node: &ProgramNode<'pr>) {
        self.scope(true, node.locals(), |s| visit_program_node(s, node));
    }
    fn visit_def_node(&mut self, node: &DefNode<'pr>) {
        if let (Some((class, refined)), None) = (self.number, node.receiver()) {
            let op = node.name().as_slice();
            if OPERATORS.contains(&op) {
                let op = String::from_utf8_lossy(op).into_owned();
                if refined {
                    self.add(node.location().start_offset(), Severity::Differs, "Integer and Float operators", format!("refining {class}#{op} has no effect: `a {op} b` keeps calling the built-in one"));
                } else {
                    self.add(node.location().start_offset(), Severity::Raises, "Integer and Float operators", format!("{class}#{op} can't be redefined (NotImplementedError)"));
                }
            }
        }
        self.scope(true, node.locals(), |s| visit_def_node(s, node));
    }
    fn visit_class_node(&mut self, node: &ClassNode<'pr>) {
        let number = number_class(&node.constant_path());
        self.scope(true, node.locals(), |s| {
            s.number = number.map(|c| (c, false));
            visit_class_node(s, node);
        });
    }
    fn visit_module_node(&mut self, node: &ModuleNode<'pr>) {
        self.scope(true, node.locals(), |s| visit_module_node(s, node));
    }
    fn visit_singleton_class_node(&mut self, node: &SingletonClassNode<'pr>) {
        self.scope(true, node.locals(), |s| visit_singleton_class_node(s, node));
    }
    fn visit_block_node(&mut self, node: &BlockNode<'pr>) {
        self.scope(false, node.locals(), |s| visit_block_node(s, node));
    }
    fn visit_lambda_node(&mut self, node: &LambdaNode<'pr>) {
        self.scope(false, node.locals(), |s| visit_lambda_node(s, node));
    }
    fn visit_call_node(&mut self, node: &CallNode<'pr>) {
        self.call(node);
        // `Integer.class_eval do ... end`, `refine(Integer) do ... end`
        let name = node.name().as_slice();
        let number = if matches!(name, b"class_eval" | b"module_eval" | b"class_exec" | b"module_exec") {
            node.receiver().and_then(|r| number_class(&r)).map(|c| (c, false))
        } else if name == b"refine" {
            node.arguments().and_then(|a| a.arguments().iter().next()).and_then(|a| number_class(&a)).map(|c| (c, true))
        } else {
            None
        };
        match number.filter(|_| node.block().is_some()) {
            Some(n) => {
                let saved = self.number.replace(n);
                visit_call_node(self, node);
                self.number = saved;
            }
            None => visit_call_node(self, node),
        }
    }
    fn visit_defined_node(&mut self, _: &DefinedNode<'pr>) {}
    fn visit_constant_read_node(&mut self, node: &ConstantReadNode<'pr>) {
        self.constant(&node.as_node());
    }
    fn visit_constant_path_node(&mut self, node: &ConstantPathNode<'pr>) {
        let text = node.location().as_slice();
        if text.strip_prefix(b"::").unwrap_or(text).starts_with(b"RubyVM::") || node.parent().is_none() {
            // (one finding for `RubyVM::InstructionSequence::Foo`, at the whole path)
            self.constant(&node.as_node());
        } else {
            visit_constant_path_node(self, node);
        }
    }
    fn visit_begin_node(&mut self, node: &BeginNode<'pr>) {
        let mut optional = false;
        let mut clause = node.rescue_clause();
        while let Some(r) = clause {
            optional |= r.exceptions().iter().any(|e| is_const(&e, b"LoadError") || is_const(&e, b"ScriptError") || is_const(&e, b"Exception"));
            clause = r.subsequent();
        }
        if optional {
            // (the handlers and the ensure clause too: they hold no `require` worth a finding)
            self.optional_require += 1;
            visit_begin_node(self, node);
            self.optional_require -= 1;
        } else {
            visit_begin_node(self, node);
        }
    }
    fn visit_flip_flop_node(&mut self, node: &FlipFlopNode<'pr>) {
        self.add(node.location().start_offset(), Severity::Build, "flip-flop", "flip-flops are not supported".into());
        visit_flip_flop_node(self, node);
    }
    fn visit_post_execution_node(&mut self, node: &PostExecutionNode<'pr>) {
        self.add(node.location().start_offset(), Severity::Build, "END", "END blocks are not supported (use at_exit)".into());
        visit_post_execution_node(self, node);
    }
    fn visit_match_last_line_node(&mut self, node: &MatchLastLineNode<'pr>) {
        self.add(node.location().start_offset(), Severity::Build, "regex against $_", "a bare regex as a condition (matched against $_) is not supported".into());
    }
    fn visit_interpolated_match_last_line_node(&mut self, node: &InterpolatedMatchLastLineNode<'pr>) {
        self.add(node.location().start_offset(), Severity::Build, "regex against $_", "a bare regex as a condition (matched against $_) is not supported".into());
        visit_interpolated_match_last_line_node(self, node);
    }
    fn visit_global_variable_write_node(&mut self, node: &GlobalVariableWriteNode<'pr>) {
        self.global(node.name().as_slice(), node.location().start_offset());
        visit_global_variable_write_node(self, node);
    }
    fn visit_global_variable_target_node(&mut self, node: &GlobalVariableTargetNode<'pr>) {
        self.global(node.name().as_slice(), node.location().start_offset());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(src: &str) -> Vec<(usize, Severity, &'static str)> {
        lint(src.as_bytes()).into_iter().map(|f| (f.line, f.severity, f.rule)).collect()
    }

    #[test]
    fn finds_what_kenny_leaves_out() {
        use Severity::*;
        assert_eq!(rules("x = 1\nTracePoint.new(:call) { }\n"), [(2, Raises, "TracePoint")]);
        assert_eq!(rules("Ractor.new { }\nRubyVM::InstructionSequence.compile('1')\nRubyVM.stat\n"), [(1, Raises, "Ractor"), (2, Raises, "RubyVM"), (3, Raises, "RubyVM")]);
        assert_eq!(rules("ObjectSpace.each_object(String) { }\nObjectSpace.each_object { }\nObjectSpace.each_object(Class) { }\nObjectSpace.each_object(k) { }\n"), [(1, Raises, "ObjectSpace.each_object"), (2, Raises, "ObjectSpace.each_object")]);
        assert_eq!(rules("if (a == 1)..(a == 2)\nend\nEND { }\ncallcc { }\n"), [(1, Build, "flip-flop"), (3, Build, "END"), (4, Build, "callcc")]);
        assert_eq!(rules("$, = '-'\n$; = ','\n$stdout = nil\n"), [(1, Differs, "$, and $;"), (2, Differs, "$, and $;")]);
        assert_eq!(rules("require 'objspace'\nrequire 'fiddle/import'\nrequire 'json'\n"), [(1, Raises, "require"), (2, Raises, "require")]);
        assert_eq!(rules("s.encode('Shift_JIS')\ns.force_encoding(Encoding::EUC_JP)\ns.encode('UTF-16LE', 'utf-8')\ns.force_encoding(Encoding::BINARY)\n"), [(1, Differs, "encoding"), (2, Differs, "encoding")]);
        assert_eq!(rules("JWT.encode(payload, key, 'RS256')\nIDN.encode('example.com')\ns.encode('cp932')\ns.encode('ISO-8859-15')\n"), [(3, Differs, "encoding"), (4, Differs, "encoding")]);
        assert_eq!(rules("# coding: euc-jp\nx = \"\u{e9}\"\n"), [(1, Differs, "encoding")]);
        assert_eq!(rules("# coding: euc-jp\nx = 1\n"), []);
        assert_eq!(rules("# frozen_string_literal: true\n# encoding: utf-8\n"), []);
        assert_eq!(rules("def +(o) = 1\nclass Integer\n  def +(o) = 1\n  def succ2 = 1\nend\nclass Float; def <(o) = true; end\n"), [(3, Raises, "Integer and Float operators"), (6, Raises, "Integer and Float operators")]);
        assert_eq!(rules("module M\n  refine(Integer) do\n    def *(o) = 1\n  end\nend\nInteger.send(:define_method, :-) { }\n"), [(3, Differs, "Integer and Float operators"), (6, Differs, "Integer and Float operators")]);
        assert_eq!(rules("module Lib\n  extend FFI::Library\nend\n"), [(2, Raises, "FFI")]);
        assert_eq!(rules("def a\n  x\n"), [(2, Build, "syntax error")]);
    }

    #[test]
    fn eval_strings_that_assign_a_local() {
        use Severity::*;
        assert_eq!(rules("x = 1\neval('x = 2')\neval('y = 2')\n"), [(2, Differs, "eval assigns a local")]);
        // a block sees the method's locals; a method doesn't see the file's
        assert_eq!(rules("def m\n  total = 0\n  [1].each { |i| binding.eval('total += i') }\nend\n"), [(3, Differs, "eval assigns a local")]);
        assert_eq!(rules("x = 1\ndef m\n  eval('x = 2')\nend\n"), []);
        // an assignment inside a method the string defines is that method's own
        assert_eq!(rules("name = :a\nclass_eval(\"def a; name = 1; end\")\n"), []);
        assert_eq!(rules("x = 1\nbinding.local_variable_set(:x, 2)\n"), [(2, Differs, "local_variable_set")]);
    }

    #[test]
    fn guarded_uses_are_not_findings() {
        assert_eq!(rules("TracePoint.new(:end) { } if defined?(TracePoint)\n"), []);
        assert_eq!(rules("if defined?(RubyVM::YJIT.enabled?) && RubyVM::YJIT.enabled?\n  RubyVM::YJIT.runtime_stats\nend\n"), []);
        assert_eq!(rules("if Object.const_defined?(:Ractor)\n  Ractor.new { }\nend\n"), []);
        assert_eq!(rules("begin\n  require 'objspace'\nrescue LoadError\nend\n"), []);
        assert_eq!(rules("begin\n  require 'pty'\nrescue StandardError\nend\n").len(), 1);
    }
}
