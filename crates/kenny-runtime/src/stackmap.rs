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

/// Precise scanning of compiled frames: where frame pointers are always kept (Apple
/// platforms, and a runtime built with them: Linux, by .cargo/config.toml); KENNY_GC_PRECISE=0
/// / =1 overrides.
pub fn precise_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match std::env::var("KENNY_GC_PRECISE").as_deref() {
        Ok("0") => false,
        Ok("1") => true,
        _ => cfg!(any(target_vendor = "apple", kenny_frame_pointers)),
    })
}

/// The stack slots of compiled frames that hold objects at their current calls, on the
/// given stacks (frame pointer, lowest, highest address): sorted, without duplicates.
pub fn precise_slots(stacks: &[(usize, usize, usize)]) -> Vec<usize> {
    let mut out = Vec::new();
    {
        let m = MAPS.read().unwrap();
        if m.fns.is_empty() {
            return out;
        }
        if !m.sorted {
            drop(m);
            let mut w = MAPS.write().unwrap();
            if !w.sorted {
                w.fns.sort_by_key(|f| f.start);
                w.sorted = true;
            }
        }
    }
    let m = MAPS.read().unwrap();
    for &(fp, lo, hi) in stacks {
        walk(fp, lo, hi, |rec, ret| {
            let Some((span, lead, slots)) = lookup(&m.fns, ret) else { return };
            // the caller's frame: its frame pointer is the record's link, its stack pointer
            // at the call is right above the callee's record
            let caller_fp = unsafe { *(rec as *const usize) };
            let sp = caller_fp.wrapping_sub(span);
            if caller_fp <= rec || sp != rec + 16 || sp < lo || caller_fp + 16 > hi {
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

/// Index of the frame pointer in `PHeap::regs` (see gc::spill_registers).
#[cfg(target_arch = "aarch64")]
pub const FP_REG: usize = 10;
#[cfg(not(target_arch = "aarch64"))]
pub const FP_REG: usize = 1;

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

/// Whether a frame record on the stack returns to one of `marks` (call_native's call of the
/// native function): None when the chain of frame records doesn't reach the top of the stack
/// (a frame without a record somewhere: the caller then scans every word instead).
pub fn chain_has(fp: usize, lo: usize, hi: usize, marks: &[usize]) -> Option<bool> {
    let mut found = false;
    let mut last = 0;
    walk(fp, lo, hi, |rec, ret| {
        found |= marks.contains(&ret);
        last = rec;
    });
    if found {
        return Some(true);
    }
    if last == 0 {
        return None;
    }
    let next = unsafe { *(last as *const usize) };
    // the outermost record ends the chain (0, or a link out of this stack: a coroutine's
    // entry links to the stack that started it) near the top of the stack (above it there's
    // only the entry's own words, no method's frame)
    if (next == 0 || next < lo || next >= hi) && hi - last <= 4096 { Some(false) } else { None }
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
pub fn native_report(stacks: &[(usize, usize, usize)]) {
    let marks = crate::core::native_return_addresses();
    static REPORTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    if REPORTS.fetch_add(1, Ordering::Relaxed) >= 200 {
        return;
    }
    for &(fp, lo, hi) in stacks {
        let mut names: Vec<String> = Vec::new();
        let mut prev_ret = 0;
        walk(fp, lo, hi, |rec, ret| {
            if ret == marks[0] || ret == marks[1] {
                // (the native function: the one the next frame down returns into, unless
                // that one was inlined or tail-called; for a block, what called it too)
                let caller_fp = unsafe { *(rec as *const usize) };
                let up = unsafe { *((caller_fp + 8) as *const usize) } & 0x0000_ffff_ffff_ffff;
                names.push(if ret == marks[1] { format!("{}<block {}", symbol(prev_ret), symbol(up)) } else { symbol(prev_ret) });
            }
            prev_ret = ret;
        });
        // (a chain that stops short: the collector scans that stack word by word, and an old
        // return address in a dead slot blocks it; the last frames before the break)
        let mut tail = std::collections::VecDeque::new();
        let mut last = 0;
        walk(fp, lo, hi, |rec, ret| {
            if tail.len() == 3 {
                tail.pop_front();
            }
            tail.push_back(ret);
            last = rec;
        });
        if names.is_empty() && chain_has(fp, lo, hi, &marks).is_none() {
            let next = if last != 0 { unsafe { *(last as *const usize) } } else { 0 };
            names.push(format!(
                "(chain breaks after {}: record {last:#x} -> {next:#x}, stack {lo:#x}..{hi:#x}, {} below the top)",
                tail.iter().map(|&r| symbol(r)).collect::<Vec<_>>().join(" < "),
                hi.saturating_sub(last)
            ));
        }
        eprintln!("[gc] stack natives: {}", names.join(" | "));
    }
}
