//! Backtraces without runtime cost: compiled code keeps frame pointers, and the compiler
//! emits a table of every compiled function (address, size, label) with the source line of
//! each of its calls, keyed by the call's return-address offset. Taking a backtrace walks the
//! frame-pointer chain of the current stack and maps each return address that lies in
//! compiled code to "file:line:in 'label'". Runtime (Rust) frames in between are skipped.
//!
//! A call inside a method body the compiler inlined has a location with `INLINE` set: the
//! rest is the offset (in the unit's strings) of a record [line, label, file, outer
//! location] for the inlined method's frame, and the outer location is the call site's (a
//! line, or another record when inlined code was itself inlined). `capture` lists such a
//! return address once per frame, the frame index in the top byte.

use crate::core::*;
use std::sync::RwLock;

struct Func {
    start: usize,
    end: usize,
    label: *const u8,
    file: *const u8,
    /// (return-address offset, line), sorted by offset; points into the compiled tables
    /// (or, for eval units, a boxed copy: `owned`, freed by `unregister_jit`)
    calls: &'static [[u32; 2]],
    owned: bool,
    /// Only return addresses of `calls` are frames (a fast entry's wrapper: a frame for
    /// its arity error, not for the call into the method it wraps).
    exact: bool,
    /// The unit's strings (inline records).
    strs: *const u8,
    /// The line of its `def` or block, 0 if none (Method/Proc#source_location).
    def_line: u32,
    /// An eval unit's top level (`EVAL_TOP`) or a block in it (its nesting depth): their
    /// label is the eval's context's (`relabel_evals`).
    eval: u32,
}
const EVAL_TOP: u32 = u32::MAX;
/// A call location that is an inline record (see the module docs).
const INLINE: u32 = 1 << 31;
/// Frame index of a captured address (frames of inlined methods at one return address).
const FRAME_SHIFT: u32 = 56;
const ADDR_MASK: usize = (1 << FRAME_SHIFT) - 1;
/// Top bit of a table entry's size: `Func::exact`.
const EXACT: u32 = 1 << 31;
unsafe impl Send for Func {}
unsafe impl Sync for Func {}

pub struct Table {
    funcs: Vec<Func>,
    sorted: bool,
}

static TABLE: RwLock<Table> = RwLock::new(Table { funcs: Vec::new(), sorted: true });

/// Raw table entry written by the compiler (see kenny-compiler `finish`).
#[repr(C)]
struct RawFn {
    addr: usize,
    size: u32,
    label: u32,
    file: u32,
    def_line: u32,
    calls_start: u32,
    calls_len: u32,
}

/// Called by the program's `main` before the runtime starts.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kn_register_debug(fns: *const u8, n: u64, calls: *const u8, strs: *const u8) {
    let fns = fns as *const RawFn;
    let calls = calls as *const [u32; 2];
    let mut t = TABLE.write().unwrap();
    t.funcs.reserve(n as usize);
    for i in 0..n as usize {
        let f = unsafe { &*fns.add(i) };
        let cs = unsafe { std::slice::from_raw_parts(calls.add(f.calls_start as usize), f.calls_len as usize) };
        t.funcs.push(Func {
            start: f.addr,
            end: f.addr + (f.size & !EXACT) as usize,
            label: unsafe { strs.add(f.label as usize) },
            file: unsafe { strs.add(f.file as usize) },
            calls: cs,
            owned: false,
            exact: f.size & EXACT != 0,
            strs,
            def_line: f.def_line,
            eval: 0,
        });
    }
    t.sorted = false;
}

/// Register functions compiled at runtime (eval units): (address, size, label offset,
/// [(return offset, loc offset)]) with offsets into `strs`, which must live forever.
pub fn register_jit(funcs: &[(usize, u32, u32, u32, Vec<(u32, u32)>, u32)], strs: *const u8) {
    let mut t = TABLE.write().unwrap();
    for (addr, size, label, file, calls, def_line) in funcs {
        // (only read with the table locked; freed when the unit is: `unregister_jit`)
        let cs: &'static [[u32; 2]] = Box::leak(calls.iter().map(|&(r, l)| [r, l]).collect::<Vec<_>>().into_boxed_slice());
        t.funcs.push(Func {
            start: *addr,
            end: addr + (*size & !EXACT) as usize,
            label: unsafe { strs.add(*label as usize) },
            file: unsafe { strs.add(*file as usize) },
            calls: cs,
            owned: true,
            exact: *size & EXACT != 0,
            strs,
            def_line: *def_line,
            eval: eval_kind(&cstr(unsafe { strs.add(*label as usize) })),
        });
    }
    t.sorted = false;
}

/// Forget eval-unit functions starting at these addresses (their code is being freed).
pub fn unregister_jit(starts: &[usize]) {
    let set: std::collections::HashSet<usize> = starts.iter().copied().collect();
    let mut t = TABLE.write().unwrap();
    t.funcs.retain(|f| {
        if !set.contains(&f.start) {
            return true;
        }
        if f.owned {
            // readers only use a table while holding the lock
            drop(unsafe { Box::from_raw(f.calls as *const [[u32; 2]] as *mut [[u32; 2]]) });
        }
        false
    });
}

fn cstr(p: *const u8) -> String {
    unsafe { std::ffi::CStr::from_ptr(p as *const std::ffi::c_char) }.to_string_lossy().into_owned()
}

#[inline(always)]
fn frame_pointer() -> usize {
    let fp: usize;
    #[cfg(target_arch = "aarch64")]
    unsafe {
        std::arch::asm!("mov {}, x29", out(reg) fp, options(nomem, nostack, preserves_flags));
    }
    #[cfg(target_arch = "x86_64")]
    unsafe {
        std::arch::asm!("mov {}, rbp", out(reg) fp, options(nomem, nostack, preserves_flags));
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        fp = 0;
    }
    fp
}

/// The low bound of the walk: `lo` is the address of a local in the walker's frame, which
/// may lie above the frame's own record (aarch64 often keeps x29/x30 at the bottom of the
/// frame), and then the walk stopped at once (Linux: eval had no "(eval at f:l)" or label).
/// The frame pointer counts when it is just below.
#[inline(always)]
fn frame_low(lo: usize, fp: usize) -> usize {
    if fp < lo && lo - fp <= 4096 { fp } else { lo }
}

/// The table, sorted by address.
fn sorted() -> std::sync::RwLockReadGuard<'static, Table> {
    if !TABLE.read().unwrap().sorted {
        let mut t = TABLE.write().unwrap();
        if !t.sorted {
            t.funcs.sort_by_key(|f| f.start);
            t.sorted = true;
        }
    }
    TABLE.read().unwrap()
}

/// The frames of the current stack, innermost first, until `f` returns false: `f(ret, rec)`
/// with a frame's return address and where its frame record is (two words under its
/// caller's stack pointer). By the chain of frame records where every frame has one, else
/// by the unwind tables (unwind.rs).
#[inline(always)]
fn each_frame(t: &Compiled, mut f: impl FnMut(usize, usize) -> bool) {
    // (the registers before the stack bounds: current_stack's `lo` is its own frame's)
    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
    let at = crate::stackmap::here();
    let mut fp = frame_pointer();
    let Some((lo, hi)) = crate::thread::current_stack() else { return };
    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
    if !crate::stackmap::FRAME_POINTERS {
        let mut n = 0;
        crate::unwind::walk_in(t, at, hi, |ret, sp, _| {
            n += 1;
            f(ret, sp.wrapping_sub(16)) && n < 100_000
        });
        return;
    }
    let _ = t;
    let lo = frame_low(lo, fp);
    let mut n = 0;
    while fp >= lo && fp + 16 <= hi && fp % 8 == 0 && n < 100_000 {
        let next = unsafe { *(fp as *const usize) };
        // strip pointer-authentication bits, if any
        let ret = unsafe { *((fp + 8) as *const usize) } & 0x0000_ffff_ffff_ffff;
        if !f(ret, fp) || next <= fp {
            break;
        }
        fp = next;
        n += 1;
    }
}

/// Return addresses of the compiled-code frames on the current stack, innermost first.
#[inline(never)]
pub fn capture() -> Vec<usize> {
    let mut out = Vec::new();
    let t = Compiled(sorted());
    if t.0.funcs.is_empty() {
        return out;
    }
    // (each entry's frame record, and whether one is an eval unit's)
    let mut fps = Vec::new();
    let mut evals = false;
    each_frame(&t, |ret, rec| {
        if let Some(f) = find(&t.0.funcs, ret) {
            if !f.exact || f.calls.iter().any(|c| f.start + c[0] as usize == ret) {
                // one entry per frame: the inlined methods' ones first
                let n = call_loc(f, ret).map(|l| frames(f, l).len()).unwrap_or(1).min(255);
                for j in 0..n {
                    out.push(ret | (j << FRAME_SHIFT));
                    fps.push(rec);
                }
                evals |= f.eval != 0;
            }
        }
        true
    });
    if evals {
        relabel_evals(&t.0, &mut out, &fps);
    }
    out
}

/// The kind of frame a label names: `EVAL_TOP` for an eval unit's top level, the nesting
/// depth for a block in it, 0 otherwise.
fn eval_kind(label: &str) -> u32 {
    if label == "<eval>" {
        return EVAL_TOP;
    }
    let Some(rest) = label.strip_suffix(" in <eval>") else { return 0 };
    block_levels(rest)
}

/// "block" -> 1, "block (3 levels)" -> 3, else 0.
fn block_levels(s: &str) -> u32 {
    if s == "block" {
        return 1;
    }
    s.strip_prefix("block (").and_then(|r| r.strip_suffix(" levels)")).and_then(|n| n.parse().ok()).unwrap_or(0)
}

/// The label of a block `levels` deep in a frame labelled `base` (CRuby's "block in X",
/// "block (2 levels) in X").
fn block_label(base: &str, levels: u32) -> String {
    let (more, inner) = match base.split_once(" in ") {
        Some((b, rest)) if block_levels(b) > 0 => (block_levels(b), rest),
        _ => (0, base),
    };
    match levels + more {
        1 => format!("block in {inner}"),
        n => format!("block ({n} levels) in {inner}"),
    }
}

/// Frames relabelled for one backtrace: an entry `RELABEL | i` is `RELABELS[i]` (the
/// captured entry and its label). Kept once per pair, so the table stays as small as the
/// set of eval call sites and contexts.
const RELABEL: usize = 1 << 55;
static RELABELS: std::sync::Mutex<(Vec<(usize, String)>, Option<std::collections::HashMap<(usize, String), usize>>)> = std::sync::Mutex::new((Vec::new(), None));

/// Code `eval`'d from a string is labelled as in CRuby: with the label of the frame it was
/// evaluated in (the caller of `eval`, or where the Binding it went through was made), and
/// "block in ..." of that for its blocks. Eval units are shared by every call site of the
/// same source, so this is worked out per backtrace, from the frames around each eval.
fn relabel_evals(t: &Table, out: &mut [usize], fps: &[usize]) {
    let label_of = |e: usize| -> Option<(String, u32)> {
        let j = e >> FRAME_SHIFT;
        let ret = e & ADDR_MASK;
        let f = find(&t.funcs, ret)?;
        let fr = frames(f, call_loc(f, ret)?);
        let label = cstr(fr.get(j).or(fr.last())?.2);
        // (an eval unit's function: its own frame, or a block inlined into it)
        let kind = if f.eval != 0 { eval_kind(&label) } else { 0 };
        Some((label, kind))
    };
    let ctxs: Vec<(usize, String)> = pst().eval_ctx.clone();
    let mut resolved: Vec<Option<String>> = vec![None; out.len()];
    // (outermost first: an eval's context is resolved before the frames run inside it)
    let mut cur: Option<String> = None;
    for i in (0..out.len()).rev() {
        let Some((label, kind)) = label_of(out[i]) else { continue };
        if kind == EVAL_TOP {
            // run through a Binding: the binding's label (its eval was called between this
            // frame and the next one out); else the next frame's, the caller of `eval`
            let hi = fps.get(i + 1).copied().unwrap_or(usize::MAX);
            let lbl = ctxs.iter().rev().find(|(sp, _)| *sp > fps[i] && *sp < hi).map(|c| c.1.clone()).or_else(|| {
                let k = i + 1;
                if k < out.len() { resolved[k].clone().or_else(|| label_of(out[k]).map(|l| l.0)) } else { None }
            });
            let lbl = lbl.unwrap_or_else(|| "<main>".to_string());
            cur = Some(lbl.clone());
            resolved[i] = Some(lbl);
        } else if kind != 0 {
            if let Some(c) = &cur {
                resolved[i] = Some(block_label(c, kind));
            }
        }
        let _ = label;
    }
    let mut tab = RELABELS.lock().unwrap_or_else(|e| e.into_inner());
    let (list, index) = &mut *tab;
    let index = index.get_or_insert_with(Default::default);
    for (e, r) in out.iter_mut().zip(resolved) {
        if let Some(l) = r {
            let key = (*e, l);
            let i = match index.get(&key) {
                Some(&i) => i,
                None => {
                    list.push(key.clone());
                    index.insert(key, list.len() - 1);
                    list.len() - 1
                }
            };
            *e = RELABEL | i;
        }
    }
}

/// Run `f`, an eval through binding `b`: its code is labelled as where `b` was made.
pub fn with_binding_label(b: V, f: impl FnOnce() -> V) -> V {
    let pc = ivar_get(b, sym("@__pc"));
    let label = if is_fix(pc) {
        symbolize(fix(pc) as usize).map(|x| x.2)
    } else if ivar_get(b, sym("@__self")) == rt().main_obj {
        Some("<main>".to_string())
    } else {
        None
    };
    let Some(label) = label else { return f() };
    let sp = crate::core::approx_sp();
    pst().eval_ctx.push((sp, label));
    let r = f();
    let ctx = &mut pst().eval_ctx;
    if let Some(i) = ctx.iter().rposition(|c| c.0 == sp) {
        ctx.remove(i);
    }
    r
}

/// The label of the innermost compiled-code frame on the stack ("A#foo", "block in A#foo",
/// "<main>" ...), cached by return address.
pub fn caller_label() -> Option<String> {
    static CACHE: std::sync::Mutex<Option<rustc_hash::FxHashMap<usize, Option<String>>>> = std::sync::Mutex::new(None);
    let ret = innermost()?;
    if let Some(l) = CACHE.lock().unwrap().as_ref().and_then(|c| c.get(&ret)) {
        return l.clone();
    }
    let l = symbolize(ret).map(|x| x.2);
    CACHE.lock().unwrap().get_or_insert_with(Default::default).insert(ret, l.clone());
    l
}

/// The return address of the innermost Ruby frame on the stack (for `symbolize`), cheaply:
/// the walk stops there.
#[inline(never)]
pub fn innermost() -> Option<usize> {
    let t = Compiled(sorted());
    if t.0.funcs.is_empty() {
        return None;
    }
    let mut found = None;
    each_frame(&t, |ret, _| {
        if let Some(f) = find(&t.0.funcs, ret) {
            if !f.exact || f.calls.iter().any(|c| f.start + c[0] as usize == ret) {
                found = Some(ret);
            }
        }
        found.is_none()
    });
    found
}

/// The compiled functions, for asking whether a return address is into one of them (the
/// collector's stack walk: unwind.rs).
pub struct Compiled(std::sync::RwLockReadGuard<'static, Table>);
impl Compiled {
    pub fn returns_into(&self, ret: usize) -> bool {
        if self.0.sorted { find(&self.0.funcs, ret).is_some() } else { self.0.funcs.iter().any(|f| ret > f.start && ret <= f.end) }
    }
}
pub fn compiled() -> Compiled {
    if !TABLE.read().unwrap().sorted {
        // (during a collection: never wait for a thread that stopped while reading the table)
        if let Ok(mut t) = TABLE.try_write() {
            if !t.sorted {
                t.funcs.sort_by_key(|f| f.start);
                t.sorted = true;
            }
        }
    }
    Compiled(TABLE.read().unwrap())
}

fn find(funcs: &[Func], addr: usize) -> Option<&Func> {
    let i = funcs.partition_point(|f| f.start < addr);
    let f = funcs.get(i.checked_sub(1)?)?;
    (addr > f.start && addr <= f.end).then_some(f)
}

/// The location recorded for the call returning to `ret`.
fn call_loc(f: &Func, ret: usize) -> Option<u32> {
    let off = (ret - f.start) as u32;
    let i = f.calls.partition_point(|c| c[0] <= off);
    Some(f.calls.get(i.checked_sub(1)?).or(f.calls.first())?[1])
}

/// The frames (file, line, label) of one call location, innermost first.
fn frames(f: &Func, mut loc: u32) -> Vec<(*const u8, u32, *const u8)> {
    let mut out = Vec::new();
    while loc & INLINE != 0 && out.len() < 64 {
        let p = unsafe { f.strs.add((loc & !INLINE) as usize) } as *const [u32; 4];
        let [line, label, file, outer] = unsafe { std::ptr::read_unaligned(p) };
        out.push((unsafe { f.strs.add(file as usize) }, line, unsafe { f.strs.add(label as usize) }));
        loc = outer;
    }
    out.push((f.file, loc & !INLINE, f.label));
    out
}

/// [file, line] of the `def` or block whose compiled function starts at `addr`
/// (Method/Proc#source_location).
pub fn def_location(addr: usize) -> Option<(String, i64)> {
    if !TABLE.read().unwrap().sorted {
        let mut t = TABLE.write().unwrap();
        if !t.sorted {
            t.funcs.sort_by_key(|f| f.start);
            t.sorted = true;
        }
    }
    let t = TABLE.read().unwrap();
    let i = t.funcs.partition_point(|f| f.start < addr);
    let f = t.funcs.get(i).filter(|f| f.start == addr && f.def_line != 0)?;
    Some((cstr(f.file), f.def_line as i64))
}

/// (path, line, label) of one captured return address.
pub fn symbolize(ret: usize) -> Option<(String, i64, String)> {
    if ret & RELABEL != 0 && ret >> FRAME_SHIFT == 0 {
        let (e, label) = RELABELS.lock().unwrap_or_else(|e| e.into_inner()).0.get(ret & !RELABEL)?.clone();
        let (file, line, _) = symbolize(e)?;
        return Some((file, line, label));
    }
    let t = TABLE.read().unwrap();
    let j = ret >> FRAME_SHIFT;
    let ret = ret & ADDR_MASK;
    let f = find(&t.funcs, ret)?;
    let loc = call_loc(f, ret)?;
    let fr = frames(f, loc);
    let (file, line, label) = *fr.get(j).or(fr.last())?;
    Some((cstr(file), line as i64, cstr(label)))
}

/// "file:line:in 'label'" lines for captured return addresses.
pub fn lines(addrs: &[usize]) -> Vec<String> {
    addrs.iter().filter_map(|&a| symbolize(a)).map(|(p, l, lb)| format!("{p}:{l}:in '{lb}'")).collect()
}

/// Pack return addresses into a binary String (kept on exceptions until `backtrace` is called).
pub fn pack(addrs: &[usize]) -> V {
    let mut b = Vec::with_capacity(addrs.len() * 8);
    for a in addrs {
        b.extend_from_slice(&(*a as u64).to_le_bytes());
    }
    str_new(b)
}

pub fn unpack(s: V) -> Vec<usize> {
    if !is_str(s) {
        return vec![];
    }
    rstr(s).b.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap()) as usize).collect()
}

/// Thread::Backtrace::Location objects for captured return addresses.
pub fn locations(addrs: &[usize]) -> V {
    let th = const_lookup(rt().c.object, sym("Thread")).unwrap() as *mut Class;
    let b = const_get_under(th, sym("Backtrace")).unwrap() as *mut Class;
    let lc = const_get_under(b, sym("Location")).unwrap() as *mut Class;
    let mut out = Vec::new();
    for &a in addrs {
        if let Some((p, l, lb)) = symbolize(a) {
            let o = object_new(lc);
            ivar_set(o, sym("@__loc"), str_from(&format!("{p}:{l}")));
            ivar_set(o, sym("@__label"), str_from(&lb));
            out.push(o);
        }
    }
    ary_new(out)
}

/// Exception#backtrace: the strings, made from the captured addresses on first use.
pub fn exc_backtrace(e: V) -> V {
    let b = ivar_get(e, sym("@__backtrace"));
    if b != QNIL || ivar_defined(e, sym("@__backtrace")) {
        return b;
    }
    let raw = ivar_get(e, sym("@__bt_raw"));
    if raw == QNIL {
        return QNIL;
    }
    let lines = ary_new(lines(&unpack(raw)).iter().map(|l| str_from(l)).collect());
    ivar_set(e, sym("@__backtrace"), lines);
    lines
}
