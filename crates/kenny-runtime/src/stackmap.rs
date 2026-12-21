//! Stack frames for the collector: walking the frame-pointer chains of the stopped threads,
//! and the stack maps of compiled code (kenny-compiler gcmap.rs).
//!
//! At each call, a compiled function keeps the Ruby objects it still needs after the call in
//! stack slots that the compiler lists for the call's return address (Cranelift's user stack
//! maps): [return offset, frame size, slots]. A compacting collection walks every stopped
//! stack's frame-pointer chain; a frame record whose return address has a map belongs to a
//! callee of a compiled frame stopped at that call, and the caller's slots are at its stack
//! pointer (its frame pointer minus the frame size) plus each offset. Those slots are
//! *precise*: the collector marks their objects without pinning them and writes the new
//! addresses back after moving (gc.rs `PRECISE`). Every other stack word (native frames,
//! the rest of compiled frames, registers) is still scanned conservatively and pins what it
//! points to, so a value the compiler didn't declare is safe, only not movable.
//!
//! A frame is taken as precise only when the chain and the map agree exactly: the callee's
//! frame record sits right below the caller's stack pointer, and the caller's frame lies
//! inside the stack. Otherwise it is scanned conservatively like a native frame.
//!
//! A runtime built without frame pointers (Linux: another toolchain's or a distribution's
//! build) has no such chain through its native frames. There the frames come from the unwind
//! tables instead (unwind.rs, `Frames::Unwind`): each native frame's caller, its stack
//! pointer at the call and its frame pointer; compiled frames keep their records either way.

use std::sync::atomic::Ordering;
use std::sync::RwLock;

struct MapFn {
    start: usize,
    end: usize,
    /// [sites, (ret, span, first, count) * sites, bitmaps...]: a site's slots are the set
    /// bits of words [first, first + (count & 0xFFFF)): bit i is the word at
    /// SP + 8 * (32 * (count >> 16) + i)
    table: *const u32,
    /// eval units: the table is a boxed copy (freed by `unregister_range`)
    owned: bool,
}
unsafe impl Send for MapFn {}
unsafe impl Sync for MapFn {}
struct Maps {
    fns: Vec<MapFn>,
    sorted: bool,
}
static MAPS: RwLock<Maps> = RwLock::new(Maps { fns: Vec::new(), sorted: true });

/// Called by the program's `main` (kenny-compiler gcmap.rs `emit_stack_maps`): `n` entries
/// [address: u64, code size: u32, table start: u32] and the tables (u32 words).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kn_register_stackmaps(fns: *const u8, n: u64, words: *const u8) {
    let mut m = MAPS.write().unwrap();
    m.fns.reserve(n as usize);
    for i in 0..n as usize {
        let e = unsafe { fns.add(i * 16) };
        let start = unsafe { *(e as *const usize) };
        let size = unsafe { *(e.add(8) as *const u32) } as usize;
        let at = unsafe { *(e.add(12) as *const u32) } as usize;
        m.fns.push(MapFn { start, end: start + size, table: unsafe { (words as *const u32).add(at) }, owned: false });
    }
    m.sorted = false;
}

/// Stack maps of an eval unit's functions: (address, code size, table).
pub fn register_jit(maps: &[(usize, u32, Vec<u32>)]) {
    if maps.is_empty() {
        return;
    }
    let mut m = MAPS.write().unwrap();
    for (start, size, t) in maps {
        let table = Box::leak(t.clone().into_boxed_slice()).as_ptr();
        m.fns.push(MapFn { start: *start, end: start + *size as usize, table, owned: true });
    }
    m.sorted = false;
}

/// Forget the maps of functions in [start, end) (an eval unit's code being freed).
pub fn unregister_range(start: usize, end: usize) {
    let mut m = MAPS.write().unwrap();
    m.fns.retain(|f| {
        if f.start < start || f.start >= end {
            return true;
        }
        if f.owned {
            let n = table_len(f.table);
            drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(f.table as *mut u32, n)) });
        }
        false
    });
}

fn table_len(t: *const u32) -> usize {
    let sites = unsafe { *t } as usize;
    let mut n = 1 + 4 * sites;
    for s in 0..sites {
        let e = unsafe { t.add(1 + 4 * s) };
        n = n.max(unsafe { *e.add(2) + (*e.add(3) & 0xFFFF) } as usize);
    }
    n
}

/// The map for return address `ret`: (frame size, index of the bitmap's first word, bitmap).
fn lookup(fns: &[MapFn], ret: usize) -> Option<(usize, usize, &'static [u32])> {
    let i = fns.partition_point(|f| f.start < ret);
    let f = fns.get(i.checked_sub(1)?)?;
    if ret <= f.start || ret > f.end {
        return None;
    }
    let off = (ret - f.start) as u32;
    let t = f.table;
    let sites = unsafe { *t } as usize;
    let site = |s: usize| unsafe { std::slice::from_raw_parts(t.add(1 + 4 * s), 4) };
    // sites are sorted by return offset
    let (mut lo, mut hi) = (0, sites);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let r = site(mid)[0];
        if r == off {
            let e = site(mid);
            let slots = unsafe { std::slice::from_raw_parts(t.add(e[2] as usize), (e[3] & 0xFFFF) as usize) };
            return Some((e[1] as usize, (e[3] >> 16) as usize, slots));
        }
        if r < off { lo = mid + 1 } else { hi = mid }
    }
    None
}

/// How a collection finds the frames of a stopped stack.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Frames {
    /// It doesn't: compiled frames are scanned conservatively, and every stack word is
    /// looked at for a native frame's return address.
    None,
    /// By the chain of frame records.
    Pointers,
    /// By the unwind tables (unwind.rs).
    Unwind,
}

/// Whether unwind.rs is built in.
pub const UNWIND: bool = cfg!(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")));
/// Whether every frame has a frame record: Apple platforms, and a runtime built with them
/// (Linux, by .cargo/config.toml).
pub const FRAME_POINTERS: bool = cfg!(any(target_vendor = "apple", kenny_frame_pointers));

/// Frame records where every frame has one, else the unwind tables where they can be read
/// (Linux). KENNY_GC_PRECISE overrides: 0 for none, 1 for frame records, 2 for the tables.
pub fn frames() -> Frames {
    static ON: std::sync::OnceLock<Frames> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match std::env::var("KENNY_GC_PRECISE").as_deref() {
        Ok("0") => Frames::None,
        Ok("1") => Frames::Pointers,
        Ok("2") if UNWIND => Frames::Unwind,
        _ if FRAME_POINTERS => Frames::Pointers,
        _ if UNWIND => Frames::Unwind,
        _ => Frames::None,
    })
}

/// Precise scanning of compiled frames (see `frames`).
pub fn precise_enabled() -> bool {
    frames() != Frames::None
}

/// Where a stack is stopped: what a walk of its frames starts from. `pc` is the address
/// after the instruction that read it.
#[derive(Clone, Copy, Default, Debug)]
pub struct Here {
    pub pc: usize,
    pub sp: usize,
    pub fp: usize,
    /// (AArch64) the link register
    pub lr: usize,
}

/// The calling function, here (inlined: its frame must stay while the result is used).
#[inline(always)]
pub fn here() -> Here {
    #[allow(unused_mut)]
    let mut h = Here::default();
    #[cfg(target_arch = "aarch64")]
    unsafe {
        std::arch::asm!("adr {pc}, 2f", "2:", "mov {sp}, sp", "mov {fp}, x29", "mov {lr}, x30",
            pc = out(reg) h.pc, sp = out(reg) h.sp, fp = out(reg) h.fp, lr = out(reg) h.lr, options(nomem, nostack, preserves_flags));
    }
    #[cfg(target_arch = "x86_64")]
    unsafe {
        std::arch::asm!("lea {pc}, [rip]", "mov {sp}, rsp", "mov {fp}, rbp",
            pc = out(reg) h.pc, sp = out(reg) h.sp, fp = out(reg) h.fp, options(nomem, nostack, preserves_flags));
    }
    h
}

/// A stopped stack: where it stopped, and the lowest and highest address a collection scans.
#[derive(Clone, Copy, Debug)]
pub struct Stack {
    pub at: Here,
    pub lo: usize,
    pub hi: usize,
}

/// Walk the frames of a stopped stack, innermost first: `f(ret, sp, fp)` for each frame, with
/// its return address and its caller's stack and frame pointer at that call. Returns whether
/// the walk got to the top of the stack: with frame records, the outermost one ends the chain
/// (0, or a link out of this stack: a coroutine's entry links to the stack that started it)
/// near the top of the stack (above it there's only the entry's own words, no method's
/// frame); with the unwind tables, see unwind.rs.
pub fn frames_of(s: &Stack, f: impl FnMut(usize, usize, usize)) -> bool {
    frames_by(frames(), s, f)
}

fn frames_by(how: Frames, s: &Stack, mut f: impl FnMut(usize, usize, usize)) -> bool {
    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
    if how == Frames::Unwind {
        return crate::unwind::walk(s.at, s.hi, |ret, sp, fp| {
            f(ret, sp, fp);
            true
        });
    }
    let _ = how;
    let mut last = 0;
    walk(s.at.fp, s.lo, s.hi, |rec, ret| {
        // (a frame record sits right below its caller's stack pointer in compiled code and
        // on x86-64; where it doesn't, the caller isn't taken as precise)
        f(ret, rec + 16, unsafe { *(rec as *const usize) });
        last = rec;
    });
    if last == 0 {
        return false;
    }
    let next = unsafe { *(last as *const usize) };
    (next == 0 || next < s.lo || next >= s.hi) && s.hi - last <= 4096
}

/// The return address of the frame stopped at `at` (taken there with `here`), 0 if it can't
/// be told: from its frame record where every frame has one, else from the unwind tables.
#[inline(always)]
pub fn return_address(at: Here) -> usize {
    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
    if !FRAME_POINTERS {
        return crate::unwind::return_address(at, crate::core::pst().heap.stack_base).unwrap_or(0);
    }
    if at.fp == 0 {
        return 0;
    }
    (unsafe { *((at.fp + 8) as *const usize) }) & 0x0000_ffff_ffff_ffff
}

fn sorted_maps() -> std::sync::RwLockReadGuard<'static, Maps> {
    if !MAPS.read().unwrap().sorted {
        let mut w = MAPS.write().unwrap();
        if !w.sorted {
            w.fns.sort_by_key(|f| f.start);
            w.sorted = true;
        }
    }
    MAPS.read().unwrap()
}

/// The stack slots of compiled frames that hold objects at their current calls, on the
/// given stacks: sorted, without duplicates.
pub fn precise_slots(stacks: &[Stack]) -> Vec<usize> {
    slots_by(frames(), stacks)
}

fn slots_by(how: Frames, stacks: &[Stack]) -> Vec<usize> {
    let mut out = Vec::new();
    let m = sorted_maps();
    if m.fns.is_empty() {
        return out;
    }
    for s in stacks {
        frames_by(how, s, |ret, sp, caller_fp| {
            let Some((span, lead, slots)) = lookup(&m.fns, ret) else { return };
            // the caller's frame: its stack pointer at the call is its frame pointer less
            // the frame's size
            if caller_fp < sp || caller_fp.wrapping_sub(span) != sp || sp < s.lo || caller_fp + 16 > s.hi {
                return;
            }
            for (w, &bits) in slots.iter().enumerate() {
                let mut bits = bits;
                while bits != 0 {
                    let b = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    let a = sp + 8 * (32 * (lead + w) + b);
                    if a + 8 <= caller_fp {
                        out.push(a);
                    }
                }
            }
        });
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// (KENNY_GC_COMPACT_VERIFY, where frame records and unwind tables can both be read) What
/// the two walks disagree on, stack by stack: a native method's frame that only one finds,
/// and a precise slot the frame records give that the tables don't. (The tables may give
/// more: a native frame's record needn't sit right below its caller's stack pointer.)
pub fn verify_walks(stacks: &[Stack], marks: &[usize]) {
    if !(UNWIND && FRAME_POINTERS) {
        return;
    }
    for s in stacks {
        let one = std::slice::from_ref(s);
        let found = |how| {
            let mut native = false;
            let top = frames_by(how, s, |ret, _, _| native |= marks.contains(&ret));
            (top, native)
        };
        let (p, u) = (found(Frames::Pointers), found(Frames::Unwind));
        if p.0 && u.0 && p.1 != u.1 {
            eprintln!("[compact verify] stack {:#x}..{:#x}: a native method's frame by frame records: {}, by unwind tables: {}", s.lo, s.hi, p.1, u.1);
        }
        if u.0 {
            let by_tables = slots_by(Frames::Unwind, one);
            for a in slots_by(Frames::Pointers, one) {
                if by_tables.binary_search(&a).is_err() {
                    eprintln!("[compact verify] stack {:#x}..{:#x}: slot {a:#x} is precise by frame records, not by unwind tables", s.lo, s.hi);
                }
            }
        }
    }
}

/// The frame pointer of the calling function (it must have a frame).
#[inline(always)]
pub fn frame_pointer() -> usize {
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

/// The stack pointer of the calling function. (Not the address of a local: on Linux a
/// frame's locals can sit above its frame record, so that address can be above the frame
/// pointer, which would end a walk from it at once.)
#[inline(always)]
pub fn stack_pointer() -> usize {
    let sp: usize;
    #[cfg(target_arch = "aarch64")]
    unsafe {
        std::arch::asm!("mov {}, sp", out(reg) sp, options(nomem, nostack, preserves_flags));
    }
    #[cfg(target_arch = "x86_64")]
    unsafe {
        std::arch::asm!("mov {}, rsp", out(reg) sp, options(nomem, nostack, preserves_flags));
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        let x = 0u8;
        sp = std::hint::black_box(&x) as *const u8 as usize;
    }
    sp
}

/// Walk a frame-pointer chain from `fp` while it stays inside [lo, hi): calls `f(record,
/// ret)` for each frame record (at `record`: the caller's frame pointer, then `ret`, the
/// return address into the caller). Stops at the first record that isn't above the last.
/// (A record is 8-aligned, not always 16: on AArch64 LLVM puts it wherever the frame's other
/// saves leave room, e.g. `add x29, sp, #0x28` under a saved d8; x86-64's `push rbp` and
/// Apple's arm64 frames happen to be 16-aligned.)
pub fn walk(mut fp: usize, lo: usize, hi: usize, mut f: impl FnMut(usize, usize)) {
    let mut n = 0;
    while fp >= lo && fp + 16 <= hi && fp % 8 == 0 && n < 1_000_000 {
        let next = unsafe { *(fp as *const usize) };
        let ret = unsafe { *((fp + 8) as *const usize) } & 0x0000_ffff_ffff_ffff;
        f(fp, ret);
        if next <= fp {
            break;
        }
        fp = next;
        n += 1;
    }
}

/// Whether a frame on the stack returns to one of `marks` (call_native's call of the native
/// function): None when the walk doesn't get to the top of the stack (a frame without a
/// record, or without unwind information, somewhere: the caller then scans every word
/// instead).
pub fn has_native(s: &Stack, marks: &[usize]) -> Option<bool> {
    let mut found = false;
    let top = frames_of(s, |ret, _, _| found |= marks.contains(&ret));
    if found { Some(true) } else { top.then_some(false) }
}

/// Native methods audited to keep object references only on their stack or in rooted
/// buffers (`RVec`/`Rooted`, which pin) while they call back into Ruby: called directly,
/// not through `call_native`, so a collection that finds a thread inside one can still
/// move objects. (The ones that blocked most collections in a Rails app under load.)
pub fn audited_natives() {
    use crate::core::{gc_transparent, rt};
    let c = rt().c;
    gc_transparent(c.array, &["each", "each_index", "map", "collect"]);
    gc_transparent(c.proc_, &["call", "()", "yield", "[]", "==="]);
    gc_transparent(c.kernel, &["send", "__send__", "public_send", "instance_exec", "tap", "then", "yield_self"]);
    gc_transparent(c.basic_object, &["__send__", "instance_exec"]);
    gc_transparent(c.hash, &["each", "each_pair", "each_key", "each_value", "fetch"]);
    gc_transparent(c.class, &["new"]);
    gc_transparent(c.kernel, &["respond_to?", "dup", "clone"]);
    gc_transparent(crate::core::singleton_class(c.string as crate::core::V), &["new"]);
    let named = |n: &str| crate::core::const_lookup(c.object, crate::core::sym(n)).map(|v| v as *mut crate::core::Class);
    if let Some(mon) = named("Monitor") {
        gc_transparent(mon, &["wait_for_cond"]);
    }
    if let Some(m) = named("Method") {
        gc_transparent(m, &["call", "()", "[]", "==="]);
    }
    // the next ones that blocked most collections (blog8 under load): they iterate rooted
    // snapshots (`Rooted`, `RVec`) or re-read through their receiver after each call, and
    // keep everything else in locals
    gc_transparent(
        c.array,
        &[
            "include?", "delete", "find", "detect", "inject", "reduce", "sort_by", "sort_by!", "map!", "collect!", "select", "filter", "find_all", "reject", "select!", "filter!",
            "reject!", "keep_if", "delete_if", "filter_map", "any?", "all?", "none?", "one?",
        ],
    );
    gc_transparent(c.hash, &["[]", "==", "eql?", "transform_keys", "transform_keys!", "select", "filter", "reject"]);
    gc_transparent(c.range, &["each", "to_a"]);
    gc_transparent(c.kernel, &["Array"]);
    gc_transparent(c.basic_object, &["!="]);
    gc_transparent(c.exception, &["message"]);
    // (String's bang methods that call the plain method and copy its bytes back)
    if let Some(re) = named("Regexp") {
        gc_transparent(re, &["match"]);
    }
    gc_transparent(c.string, &["match", "match?", "delete!", "delete_prefix!", "delete_suffix!", "tr!", "tr_s!", "scrub!", "unicode_normalize!", "succ!", "next!"]);
    gc_transparent(crate::core::singleton_class(c.struct_ as crate::core::V), &["new"]);
    if let Some(mon) = named("Monitor") {
        gc_transparent(mon, &["mon_check_owner"]);
    }
    // writes copy each argument's bytes (`to_s`) before they wait for the output lock or a
    // socket; `puts` roots the elements of an Array argument
    if let Some(io) = named("IO") {
        gc_transparent(io, &["write", "print", "puts", "<<", "syswrite"]);
    }
    gc_transparent(c.kernel, &["puts", "print", "p", "hash"]);
    // (Array#hash re-reads the Array by index after each element's `hash`)
    gc_transparent(c.array, &["hash", "each_with_object", "flat_map", "uniq"]);
    gc_transparent(c.hash, &["delete"]);
    gc_transparent(c.comparable, &["<", "<=", ">", ">=", "==", "between?"]);
    // the long tail (blog8 under load). sub/gsub copy the subject's bytes first and keep the
    // receiver, Regexp and replacement Hash in locals; the bang forms then write the result
    // into the receiver. (String#gsub is wrapped later by blockless_enumerators, which calls
    // this method as audited.)
    gc_transparent(c.string, &["sub", "gsub", "sub!", "gsub!"]);
    // sprintf reads its arguments by index and keeps each one in a local (String#% roots a
    // copy of an Array argument's elements)
    gc_transparent(c.kernel, &["format", "sprintf", "printf"]);
    gc_transparent(c.string, &["%"]);
    // (filter_bang: Hash#select's loop over a rooted snapshot of the pairs)
    gc_transparent(c.hash, &["delete_if", "keep_if", "select!", "filter!", "reject!"]);
    // (rooted snapshots of the pairs or elements)
    gc_transparent(c.hash, &["transform_values", "transform_values!", "any?"]);
    // (merge_into: a rooted snapshot of the other Hash's pairs; the old value is copied out
    // before the block runs; `to_hash` conversions keep their result in a local)
    gc_transparent(c.hash, &["merge", "merge!", "update"]);
    gc_transparent(c.array, &["drop_while"]);
    // (a rooted snapshot: sorted sorts one, and its merge buffer copies values it pins;
    // sort_by_keys keeps items and keys in RVecs; best_by keeps its best pair in a local)
    gc_transparent(c.array, &["reverse_each", "sort", "sort!", "min", "max", "minmax", "min_by", "max_by", "minmax_by", "sum"]);
    // these only call `Rational()` / `[]` on a String made from the name
    if let Some(t) = named("Time") {
        gc_transparent(t, &["subsec", "to_r"]);
    }
    gc_transparent(c.symbol, &["slice", "[]", "=~", "match", "match?", "capitalize"]);
    // what ends in a tail call of class_new_instance (Class#new's own: the native's frame is
    // gone, so a stack shows Class#new), and Array.new's fill, into an RVec
    gc_transparent(crate::core::singleton_class(c.array as crate::core::V), &["new"]);
    gc_transparent(c.array, &["initialize"]);
    gc_transparent(crate::core::singleton_class(c.exception as crate::core::V), &["exception"]);
    // (each_with_index re-reads through its receiver like each, or goes through a redefined
    // `each` with a closure holding only the block; inspect walks rooted snapshots of the
    // pairs, elements or instance variables)
    gc_transparent(c.array, &["each_with_index", "inspect", "to_s"]);
    gc_transparent(c.hash, &["inspect", "to_s"]);
    gc_transparent(c.kernel, &["inspect"]);
    // (arith: a non-number operand's `coerce`, then the operator on the pair it returns;
    // afterwards only that result, or its own arguments for the TypeError; Rails' Durations
    // under writes)
    let ops = ["+", "-", "*", "/", "%", "modulo", "**", "pow"];
    gc_transparent(c.integer, &ops);
    gc_transparent(c.float, &ops);
    if let Some(r) = named("Rational") {
        gc_transparent(r, &["+", "-", "*", "/", "quo"]);
    }
    // (index walks a rooted snapshot; Numeric#to_int is `to_i`; Time's constructors call
    // `to_int`/`to_r`/`to_f` on their arguments, keeping the rest in an RVec)
    gc_transparent(c.array, &["index", "find_index", "rindex"]);
    if let Some(n) = named("Numeric") {
        gc_transparent(n, &["to_int"]);
    }
    gc_transparent(crate::core::singleton_class(c.time as crate::core::V), &["new", "utc", "gm", "local", "mktime"]);
    // the ones on the stack of collections that skipped compaction in the gem smoke tests,
    // the server tests and the benchmarks (also with every collection a major one).
    // require keeps the name as a Rust String and runs the file (compiled, from disk through
    // the JIT, or a runtime feature's init, which runs no Ruby code); its $LOAD_PATH walk is a
    // rooted snapshot. load and __kenny_require_relative (a computed require_relative) also
    // keep only Strings across the file's run or the `to_path`/`require` they send
    gc_transparent(c.kernel, &["require", "load", "__kenny_require_relative"]);
    // (eval keeps the source as a Rust copy and the caller's locals in an Array on its stack;
    // instance_eval's block, as instance_exec, holds the object and its singleton class only)
    gc_transparent(c.kernel, &["eval", "instance_eval"]);
    // (`==` sent to the receiver with the argument, both in locals)
    gc_transparent(c.kernel, &["==="]);
    // (classes and modules don't move: these hold them, the block, and Rust Strings for
    // const_get's path and autoload's file; module_function re-reads its arguments after
    // `private`; class_eval's string goes through eval)
    gc_transparent(c.module, &["module_function", "class_exec", "module_exec", "class_eval", "module_eval", "const_get", "include", "autoload"]);
    gc_transparent(crate::core::singleton_class(c.class as crate::core::V), &["new"]);
    // (each_line and scan root the strings they made in an RVec before the first block call;
    // scan's subject is a Rust copy of the bytes)
    gc_transparent(c.string, &["each_line", "scan"]);
    // (partition: a rooted snapshot and two RVecs; grep: the elements and the result in RVecs,
    // the pattern in a local)
    gc_transparent(c.array, &["partition", "grep", "grep_v"]);
    // (a loop counter: the receiver and the block stay in locals)
    gc_transparent(c.integer, &["times"]);
    // foreach reads lines from a Rust IoState; open holds the new IO in a local until it closes
    // it; Dir's keep the path and the entry names as bytes
    if let Some(io) = named("IO") {
        let io = crate::core::singleton_class(io as crate::core::V);
        gc_transparent(io, &["foreach", "open"]);
    }
    if let Some(dir) = named("Dir") {
        gc_transparent(crate::core::singleton_class(dir as crate::core::V), &["foreach", "each_child", "chdir"]);
    }
    // (and the copies of these that boot made before this ran; later ones are marked as made)
    crate::core::mark_transparent_copies();
}


static NATIVES: std::sync::Mutex<Option<std::collections::BTreeMap<usize, (usize, u32)>>> = std::sync::Mutex::new(None);
fn diag() -> bool {
    static D: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *D.get_or_init(|| std::env::var("KENNY_GC_COMPACT_STATS").is_ok_and(|v| v == "2"))
}
/// (KENNY_GC_COMPACT_STATS=2) Remember which method a native function implements.
pub fn note_native(f: usize, c: *mut crate::core::Class, mid: u32) {
    if diag() {
        NATIVES.lock().unwrap().get_or_insert_with(Default::default).entry(f).or_insert((c as usize, mid));
    }
}

fn symbol(addr: usize) -> String {
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    if unsafe { libc::dladdr(addr as *const libc::c_void, &mut info) } != 0 && !info.dli_sname.is_null() {
        if let Some(&(c, mid)) = NATIVES.lock().unwrap().as_ref().and_then(|m| m.get(&(info.dli_saddr as usize))) {
            return method_label(c, mid);
        }
        let s = unsafe { std::ffi::CStr::from_ptr(info.dli_sname) }.to_string_lossy().into_owned();
        return format!("{s}+{:#x}", addr - info.dli_saddr as usize);
    }
    // (Linux: a function that isn't in the dynamic symbol table) its offset in the binary, for
    // `addr2line -f -e binary offset`, and the closest native method at or below it, which it
    // is likely in (`~`: a guess)
    let guess = NATIVES.lock().unwrap().as_ref().and_then(|m| m.range(..=addr).next_back().map(|(_, &(c, mid))| method_label(c, mid)));
    let guess = guess.map(|g| format!(" (~{g})")).unwrap_or_default();
    if !info.dli_fbase.is_null() && !info.dli_fname.is_null() {
        let file = unsafe { std::ffi::CStr::from_ptr(info.dli_fname) }.to_string_lossy().into_owned();
        return format!("{file}+{:#x}{guess}", addr - info.dli_fbase as usize);
    }
    format!("{addr:#x}{guess}")
}

fn method_label(c: usize, mid: u32) -> String {
    // (never class_name: a singleton class's name calls `inspect`)
    let k = unsafe { &*(c as *mut crate::core::Class) };
    let (owner, sep) = if k.is_singleton && crate::core::is_class(k.attached) { (unsafe { (*(k.attached as *mut crate::core::Class)).name.clone() }, ".") } else { (k.name.clone(), "#") };
    format!("{owner}{sep}{}", crate::core::sym_str(mid))
}

/// (KENNY_GC_COMPACT_STATS=2) The native methods that keep a collection from compacting: the
/// functions called by `call_native`/`call_native_block` on each stack.
pub fn native_report(stacks: &[Stack]) {
    let marks = crate::core::native_return_addresses();
    static REPORTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    if REPORTS.fetch_add(1, Ordering::Relaxed) >= 200 {
        return;
    }
    for s in stacks {
        // (return address, the caller's stack pointer) of each frame
        let mut frames = Vec::new();
        let top = frames_of(s, |ret, sp, _| frames.push((ret, sp)));
        let mut names: Vec<String> = Vec::new();
        for (i, &(ret, _)) in frames.iter().enumerate() {
            if ret == marks[0] || ret == marks[1] {
                // (the native function: the one the next frame down returns into, unless
                // that one was inlined or tail-called; for a block, what called it too)
                let prev = if i > 0 { frames[i - 1].0 } else { 0 };
                let up = frames.get(i + 1).map_or(0, |f| f.0);
                names.push(if ret == marks[1] { format!("{}<block {}", symbol(prev), symbol(up)) } else { symbol(prev) });
            }
        }
        // (a walk that stops short: the collector scans that stack word by word, and an old
        // return address in a dead slot blocks it; the last frames before the break)
        if names.is_empty() && !top {
            let tail: Vec<String> = frames.iter().rev().take(3).rev().map(|f| symbol(f.0)).collect();
            let last = frames.last().map_or(s.at.sp, |f| f.1);
            #[allow(unused_mut)]
            let mut why = String::new();
            #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
            if self::frames() == Frames::Unwind {
                let (what, pc) = crate::unwind::last_stop();
                why = format!(" ({what}: {})", symbol(pc));
            }
            names.push(format!("(the walk stops after {}{why}: at {last:#x}, stack {:#x}..{:#x}, {} below the top)", tail.join(" < "), s.lo, s.hi, s.hi.saturating_sub(last)));
        }
        eprintln!("[gc] stack natives: {}", names.join(" | "));
    }
}
