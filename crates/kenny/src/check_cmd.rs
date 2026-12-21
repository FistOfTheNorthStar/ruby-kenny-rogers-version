//! `kenny check` for a project: before any build, list what in the project's Ruby files uses a
//! feature Kenny leaves out (kenny-compiler's lint.rs has the rules), and the same for the gems
//! of its Gemfile.lock.
//!
//!   kenny check [--gems | --no-gems] [<dir>]
//!
//! The project is the current directory, or <dir>. Its files (`*.rb`, `*.rake`, `*.ru`,
//! Rakefile; not vendor/, node_modules/, tmp/ and the like) get one line per finding,
//! `path:line: [kind] message`, where kind is `build` (doesn't compile), `raises` (raises when
//! reached) or `differs` (runs, with another result than under CRuby). The gems get one line
//! each, counting the findings by feature (`--gems` lists them like the project's; `--no-gems`
//! skips the gems): a gem's code is often never reached, or sits behind a check the source
//! doesn't show, so gem findings say where to look when a test fails, not that one will.
//!
//! Exit status 1 when the project's own files have findings or its gems can't be found, else 0.
//! Parsing only: nothing is compiled, so this takes seconds where a build takes a minute. What
//! it can't see is listed in docs/CI.md (the check that counts is the test suite, run under
//! both and compared).

use kenny_compiler::lint::{lint, Finding, Severity};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// println!, for a reader that may stop reading (`kenny check | head`).
macro_rules! out {
    ($($arg:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

/// Directories of a project that hold no code of its own.
const SKIP_DIRS: &[&str] = &["vendor", "node_modules", "tmp", "log", "coverage", "public", "storage", "pkg", "target"];

#[derive(PartialEq)]
enum Gems {
    Summary,
    List,
    Skip,
}

pub struct CheckOpts {
    gems: Gems,
    root: PathBuf,
}

/// The arguments of a project check; None when they name a file (`kenny check file.rb`
/// compiles that file).
pub fn parse(args: &[String]) -> Result<Option<CheckOpts>, String> {
    let mut o = CheckOpts { gems: Gems::Summary, root: PathBuf::from(".") };
    let mut dir = None;
    for a in args {
        match a.as_str() {
            "--gems" => o.gems = Gems::List,
            "--no-gems" => o.gems = Gems::Skip,
            _ if a.starts_with('-') => return Ok(None),
            _ if dir.is_none() && Path::new(a).is_dir() => dir = Some(PathBuf::from(a)),
            _ => return Ok(None),
        }
    }
    if let Some(d) = dir {
        o.root = d;
    }
    Ok(Some(o))
}

fn is_ruby(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "rb" || e == "rake" || e == "ru") || path.file_name().is_some_and(|n| n == "Rakefile")
}

/// The Ruby files under `dir`, sorted. `project`: skip what isn't the project's own code.
fn ruby_files(dir: &Path, project: bool, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let Ok(kind) = e.file_type() else { continue };
        let path = e.path();
        if kind.is_dir() {
            if name.starts_with('.') || (project && SKIP_DIRS.contains(&&*name)) {
                continue;
            }
            ruby_files(&path, project, out);
        } else if kind.is_file() && is_ruby(&path) {
            out.push(path);
        }
    }
}

fn kind(s: Severity) -> &'static str {
    match s {
        Severity::Build => "build",
        Severity::Raises => "raises",
        Severity::Differs => "differs",
    }
}

fn check_file(path: &Path) -> Vec<Finding> {
    match std::fs::read(path) {
        Ok(src) => lint(&src),
        Err(_) => Vec::new(),
    }
}

/// The findings of one file, as `kenny check <file.rb>` adds them to its compile check.
pub fn file_findings(path: &Path) -> Vec<String> {
    check_file(path).iter().map(|f| format!("{}:{}: [{}] {}", path.display(), f.line, kind(f.severity), f.message)).collect()
}

/// "rspec-core 3.13.7" for `.../gems/rspec-core-3.13.7/lib`; the directory itself for a gem
/// that isn't in a gem directory (a `path:` gem).
fn gem_label(dir: &Path) -> String {
    let parts: Vec<String> = dir.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if let Some(i) = parts.iter().rposition(|p| p == "gems").filter(|i| i + 1 < parts.len()) {
        let full = &parts[i + 1];
        return match full.rfind('-').filter(|d| full[d + 1..].starts_with(|c: char| c.is_ascii_digit())) {
            Some(d) => format!("{} {}", &full[..d], &full[d + 1..]),
            None => full.clone(),
        };
    }
    dir.display().to_string()
}

pub fn run(o: &CheckOpts) -> Result<i32, String> {
    let root = o.root.canonicalize().map_err(|e| format!("{}: {e}", o.root.display()))?;
    let shown = |p: &Path| p.strip_prefix(&root).map(|r| o.root.join(r)).unwrap_or(p.to_path_buf()).display().to_string().trim_start_matches("./").to_string();
    let mut files = Vec::new();
    ruby_files(&root, true, &mut files);
    let mut counts = [0usize; 3];
    let mut with_findings = 0;
    for f in &files {
        let findings = check_file(f);
        if !findings.is_empty() {
            with_findings += 1;
        }
        for x in findings {
            counts[x.severity as usize] += 1;
            out!("{}:{}: [{}] {}", shown(f), x.line, kind(x.severity), x.message);
        }
    }
    let total: usize = counts.iter().sum();
    let failed = total > 0;
    if total > 0 {
        out!();
    }
    let parts: Vec<String> = [(0, "build"), (1, "raises"), (2, "differs")].iter().filter(|(i, _)| counts[*i] > 0).map(|(i, what)| format!("{} {what}", counts[*i])).collect();
    match total {
        0 => out!("{} files: nothing Kenny leaves out is used", files.len()),
        _ => out!("{} files, {with_findings} with findings: {}", files.len(), parts.join(", ")),
    }

    if o.gems == Gems::Skip {
        return Ok(failed as i32);
    }
    // the gems a build would compile in (those of `kenny test`: every group but development)
    let anchor = root.join("Gemfile");
    let Some(lock) = crate::bundle::find_lockfile(&anchor) else {
        return Ok(failed as i32);
    };
    crate::ruby::select(&anchor);
    crate::bundle::default_without("development");
    let bundle = match crate::bundle::resolve(&lock) {
        Ok(b) => b,
        Err(e) => {
            out!("\ngems: {e}");
            return Ok(1);
        }
    };
    // (a gem's directories together; a `path:` gem inside the project was checked above)
    let mut gems: Vec<(String, Vec<PathBuf>)> = Vec::new();
    for dir in bundle.load_paths.iter().chain(bundle.engine_dirs.iter()) {
        let c = dir.canonicalize().unwrap_or(dir.clone());
        if c.starts_with(&root) && !c.strip_prefix(&root).is_ok_and(|r| r.components().any(|p| SKIP_DIRS.contains(&&*p.as_os_str().to_string_lossy()))) {
            continue;
        }
        let label = gem_label(&c);
        match gems.iter_mut().find(|(l, _)| *l == label) {
            Some((_, dirs)) => dirs.push(c),
            None => gems.push((label, vec![c])),
        }
    }
    let mut lines = Vec::new();
    let mut gem_files = 0;
    for (label, dirs) in &gems {
        let mut files = Vec::new();
        for d in dirs {
            ruby_files(d, false, &mut files);
        }
        files.dedup();
        gem_files += files.len();
        let mut by_rule: BTreeMap<&'static str, usize> = BTreeMap::new();
        let mut listed = Vec::new();
        for f in &files {
            // (a gem's file that doesn't parse is a generator's template, not code)
            for x in check_file(f).into_iter().filter(|x| x.rule != "syntax error") {
                *by_rule.entry(x.rule).or_default() += 1;
                listed.push(format!("    {}:{}: [{}] {}", f.display(), x.line, kind(x.severity), x.message));
            }
        }
        if !by_rule.is_empty() {
            lines.push(format!("  {label}: {}", by_rule.iter().map(|(r, n)| if *n == 1 { r.to_string() } else { format!("{r} ({n})") }).collect::<Vec<_>>().join(", ")));
            if o.gems == Gems::List {
                lines.append(&mut listed);
            }
        }
    }
    out!();
    let without = if bundle.without.is_empty() { String::new() } else { format!(", without the groups {}", bundle.without.join(", ")) };
    if lines.is_empty() {
        out!("{} gems ({gem_files} files{without}): nothing Kenny leaves out is used", gems.len());
    } else {
        out!("{} gems ({gem_files} files{without}). These use something Kenny leaves out, in code that may never run:", gems.len());
        for l in lines {
            out!("{l}");
        }
    }
    if !bundle.exts.is_empty() {
        let mut names: Vec<&str> = bundle.exts.iter().map(|e| e.gem.as_str()).collect();
        names.dedup();
        out!("\nC extensions, compiled into the binary by the build (which names any it has to leave out): {}", names.join(", "));
    }
    Ok(failed as i32)
}
