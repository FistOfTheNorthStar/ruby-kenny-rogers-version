//! The Ruby a program is built against: its standard library and gems are what Kenny
//! compiles in. In order: `KENNY_RUBY` (a ruby executable), the version a `.ruby-version` or
//! `.tool-versions` next to the program (or above it) names, found among rvm, rbenv, asdf,
//! chruby, mise and rv installs, then `ruby` on PATH.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

pub struct Ruby {
    /// RUBY_VERSION, e.g. "3.4.12"
    pub version: String,
    /// RUBY_PATCHLEVEL and RUBY_RELEASE_DATE (the program reports the same)
    pub patchlevel: String,
    pub release_date: String,
    /// the ABI version gem directories are named after, e.g. "3.4.0"
    pub abi: String,
    pub libdir: Option<PathBuf>,
    /// where this Ruby keeps its bundled and default gems
    pub default_gem_dir: Option<PathBuf>,
    pub gem_path: Vec<PathBuf>,
    /// the ruby executable, and the GEM_HOME / GEM_PATH it runs with (None: inherited)
    pub exe: PathBuf,
    gem_env: Option<(PathBuf, Vec<PathBuf>)>,
}

static RUBY: OnceLock<Option<Ruby>> = OnceLock::new();

/// Choose the Ruby for building `src` (the first call decides).
pub fn select(src: &Path) {
    RUBY.get_or_init(|| {
        let (exe, gem_env) = choose(src);
        let r = query(&exe, gem_env);
        if let Some(r) = &r {
            if !SUPPORTED.iter().any(|s| r.minor_version() == *s) && std::env::var_os("KENNY_QUIET").is_none() {
                let mode = if r.is_ruby4() { "4.0" } else { "3.4" };
                eprintln!(
                    "kenny: warning: building against Ruby {} ({}); Kenny supports Ruby {}. The program gets that Ruby's standard library and gems but behaves as Ruby {mode}",
                    r.version,
                    exe.display(),
                    SUPPORTED.join(" and ")
                );
            }
        }
        r
    });
}

/// The Ruby versions whose behavior Kenny implements (major.minor).
pub const SUPPORTED: [&str; 2] = ["3.4", "4.0"];

/// The chosen Ruby (None: no Ruby installed, or `select` not called).
pub fn get() -> Option<&'static Ruby> {
    RUBY.get().and_then(|r| r.as_ref())
}

/// The ruby executable, and the GEM_HOME / GEM_PATH to run it with (None: inherit them).
fn choose(src: &Path) -> (PathBuf, Option<(PathBuf, Vec<PathBuf>)>) {
    if let Some(r) = std::env::var_os("KENNY_RUBY") {
        let exe = PathBuf::from(r);
        let env = rvm_gem_env(&exe);
        return (exe, env);
    }
    let Some((want, file)) = wanted_version(src) else { return (PathBuf::from("ruby"), None) };
    match find_install(&want) {
        Some(exe) => {
            let env = rvm_gem_env(&exe);
            (exe, env)
        }
        None => {
            // (a Ruby installed some other way, e.g. a Docker image's or CI's setup-ruby, is
            // fine when it is that version)
            let on_path = Command::new("ruby").args(["-e", "print RUBY_VERSION"]).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
            if !on_path.is_some_and(|v| v == want || v.starts_with(&format!("{want}."))) {
                eprintln!("kenny: {} asks for Ruby {want}, which isn't installed (rvm, rbenv, asdf, chruby, mise, rv); using `ruby` on PATH", file.display());
            }
            (PathBuf::from("ruby"), None)
        }
    }
}

/// The version a `.ruby-version` / `.tool-versions` in `src`'s directory or above names.
fn wanted_version(src: &Path) -> Option<(String, PathBuf)> {
    let abs = std::fs::canonicalize(src).ok().or_else(|| std::env::current_dir().ok().map(|d| d.join(src)))?;
    let mut dir = if abs.is_dir() { Some(abs.as_path()) } else { abs.parent() };
    while let Some(d) = dir {
        let rv = d.join(".ruby-version");
        if let Ok(s) = std::fs::read_to_string(&rv) {
            // "ruby-3.4.12", "3.4.12", "3.4", rvm's "ruby-3.4.12@gemset"
            let v = s.lines().next().unwrap_or("").trim();
            let v = v.split('@').next().unwrap_or("").trim_start_matches("ruby-").trim();
            if !v.is_empty() {
                return Some((v.to_string(), rv));
            }
        }
        let tv = d.join(".tool-versions");
        if let Ok(s) = std::fs::read_to_string(&tv) {
            if let Some(v) = s.lines().find_map(|l| l.trim().strip_prefix("ruby ")).and_then(|r| r.split_whitespace().next()) {
                return Some((v.to_string(), tv));
            }
        }
        dir = d.parent();
    }
    None
}

/// Numeric parts of a version, for sorting ("3.4.12" > "3.4.9").
fn version_key(v: &str) -> Vec<u64> {
    v.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(|p| p.parse().unwrap_or(0)).collect()
}

/// An installed Ruby `want` (exact, or the newest one `want` is a prefix of: "3.4").
fn find_install(want: &str) -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    // (dir holding one directory per installed Ruby, prefix of those names, rvm-style)
    let roots: [(PathBuf, &str); 7] = [
        (home.join(".rvm/rubies"), "ruby-"),
        (home.join(".rbenv/versions"), ""),
        (home.join(".asdf/installs/ruby"), ""),
        (home.join(".rubies"), "ruby-"),
        (home.join(".local/share/mise/installs/ruby"), ""),
        (home.join(".local/share/rv/rubies"), "ruby-"),
        (PathBuf::from("/opt/rubies"), "ruby-"),
    ];
    for (root, prefix) in roots {
        let Ok(rd) = std::fs::read_dir(&root) else { continue };
        let mut found: Vec<(String, PathBuf)> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let v = name.strip_prefix(prefix)?.to_string();
                let matches = v == want || v.starts_with(&format!("{want}."));
                let exe = e.path().join("bin/ruby");
                (matches && exe.is_file()).then_some((v, exe))
            })
            .collect();
        found.sort_by_key(|(v, _)| version_key(v));
        if let Some((_, exe)) = found.pop() {
            return Some(exe);
        }
    }
    None
}

/// rvm installs gems outside a Ruby's own directory and sets GEM_HOME for the shell's current
/// Ruby only: for an rvm Ruby `exe` (`~/.rvm/rubies/ruby-X/bin/ruby`), its own gem directories.
/// (rv lays its Rubies out the same way, `~/.local/share/rv/rubies/ruby-X`, but installs gems
/// into the Ruby's own directory: no `gems/ruby-X` beside `rubies`, and nothing to set.)
fn rvm_gem_env(exe: &Path) -> Option<(PathBuf, Vec<PathBuf>)> {
    let name = exe.parent()?.parent()?.file_name()?.to_string_lossy().into_owned();
    let rubies = exe.parent()?.parent()?.parent()?;
    if rubies.file_name()? != "rubies" || !name.starts_with("ruby-") {
        return None;
    }
    let gems = rubies.parent()?.join("gems");
    let own = gems.join(&name);
    if !own.is_dir() {
        return None;
    }
    let global = gems.join(format!("{name}@global"));
    let path = [own.clone(), global].into_iter().filter(|p| p.is_dir()).collect();
    Some((own, path))
}

fn ruby_command(exe: &Path, gem_env: &Option<(PathBuf, Vec<PathBuf>)>) -> Command {
    let mut cmd = Command::new(exe);
    match gem_env {
        Some((home, path)) => {
            cmd.env("GEM_HOME", home);
            cmd.env("GEM_PATH", std::env::join_paths(path).unwrap_or_default());
        }
        None if exe != Path::new("ruby") => {
            // (the shell's GEM_HOME belongs to its own Ruby)
            cmd.env_remove("GEM_HOME").env_remove("GEM_PATH");
        }
        None => {}
    }
    cmd
}

fn query(exe: &Path, gem_env: Option<(PathBuf, Vec<PathBuf>)>) -> Option<Ruby> {
    let mut cmd = ruby_command(exe, &gem_env);
    cmd.args([
        "-e",
        "puts RUBY_VERSION, RUBY_PATCHLEVEL, RUBY_RELEASE_DATE, RbConfig::CONFIG['ruby_version'], RbConfig::CONFIG['rubylibdir'], (Gem.default_dir rescue ''), (Gem.path.join(File::PATH_SEPARATOR) rescue '')",
    ]);
    let out = cmd.output().ok().filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut l = text.lines();
    let version = l.next()?.to_string();
    let patchlevel = l.next().unwrap_or("0").to_string();
    let release_date = l.next().unwrap_or("").to_string();
    let abi = l.next().unwrap_or("").to_string();
    let dir = |s: Option<&str>| s.map(PathBuf::from).filter(|p| p.is_dir());
    let libdir = dir(l.next());
    let default_gem_dir = dir(l.next());
    let gem_path = l.next().map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
    Some(Ruby { version, patchlevel, release_date, abi, libdir, default_gem_dir, gem_path, exe: exe.to_path_buf(), gem_env })
}

impl Ruby {
    /// A command running this Ruby (with its gem directories).
    pub fn command(&self) -> Command {
        ruby_command(&self.exe, &self.gem_env)
    }

    /// "3.4", "4.0"
    pub fn minor_version(&self) -> String {
        self.version.split('.').take(2).collect::<Vec<_>>().join(".")
    }

    /// Whether programs built against this Ruby get Ruby 4.0's behavior (4.0 and later).
    pub fn is_ruby4(&self) -> bool {
        version_key(&self.version).first().is_some_and(|m| *m >= 4)
    }

    /// What the program is told about its Ruby (see kenny-runtime's `kn_register_ruby`):
    /// "VERSION PATCHLEVEL RELEASE_DATE".
    pub fn release_line(&self) -> String {
        format!("{} {} {}", self.version, self.patchlevel, self.release_date)
    }

    /// Whether gem directory `d` belongs to this Ruby (rvm's `ruby-3.4.12[@set]`, or a
    /// directory named after its ABI version: `~/.gem/ruby/3.4.0`, `.../lib/ruby/gems/3.4.0`).
    pub fn owns_gem_dir(&self, d: &Path) -> bool {
        let rvm = format!("ruby-{}", self.version);
        d.components().any(|c| {
            let c = c.as_os_str().to_string_lossy();
            c == rvm || c.starts_with(&format!("{rvm}@"))
        }) || (!self.abi.is_empty() && d.file_name().is_some_and(|n| n.to_string_lossy() == self.abi))
    }

    /// The `lib` directories of the gems this Ruby bundles in place of former standard
    /// libraries (csv, bigdecimal, base64 ... in 3.4), which it lets you require without a
    /// Gemfile: the newest installed copy of each.
    pub fn bundled_gem_libs(&self) -> Vec<PathBuf> {
        let (Some(lib), Some(gems)) = (&self.libdir, &self.default_gem_dir) else { return Vec::new() };
        let Ok(src) = std::fs::read_to_string(lib.join("bundled_gems.rb")) else { return Vec::new() };
        // `SINCE = { "csv" => "3.4.0", ... }`: the gems that left the standard library, and when
        let Some(block) = src.split("SINCE = {").nth(1).and_then(|s| s.split('}').next()) else { return Vec::new() };
        let me = version_key(&self.version);
        let names: Vec<&str> = block
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .filter_map(|l| {
                let mut q = l.split('"');
                let (name, since) = (q.nth(1)?, q.nth(1)?);
                (version_key(since) <= me).then_some(name)
            })
            .collect();
        let Ok(rd) = std::fs::read_dir(gems.join("gems")) else { return Vec::new() };
        let mut all: Vec<(String, PathBuf)> = rd.flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).collect();
        all.sort_by_key(|(n, _)| version_key(n));
        let mut out = Vec::new();
        for name in names {
            let pre = format!("{name}-");
            let newest = all.iter().rev().find(|(n, _)| n.strip_prefix(&pre).is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit())));
            if let Some((_, dir)) = newest {
                let l = dir.join("lib");
                if l.is_dir() {
                    out.push(l);
                }
            }
        }
        out
    }
}
