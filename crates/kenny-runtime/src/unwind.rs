//! The frames of a stopped stack without frame pointers in native code (Linux): the caller
//! of each native frame is found from the unwind tables that the binary and its libraries
//! carry (`.eh_frame`, through the search table in `.eh_frame_hdr`); compiled frames keep
//! their frame records as ever. The collector's stack walks (stackmap.rs `frames_of`) use it
//! in a runtime built without frame pointers, or with KENNY_GC_PRECISE=2, and so do
//! backtraces in such a runtime (backtrace.rs).
//!
//! Every stack a collection looks at is stopped at a call (a safepoint, a blocking call, a
//! thread switch), so the table row at each return address is all it takes: no prologue or
//! epilogue is ever in the way, and there are no signal frames. The rows it follows: the
//! caller's stack pointer is sp or fp plus n, or the word at sp or fp plus n (a frame that
//! realigned its stack keeps it there); the return address and the caller's frame pointer
//! are n off that, in a word n off this frame's sp or fp, or unchanged. Any other row ends
//! the walk there, and so does an address without unwind information: the walk is then
//! broken, and its caller treats the stack as it does one whose frame-pointer chain breaks.
//!
//! A walk is whole when it ends at the top of its stack: at a frame that reaches past the
//! highest address the collector scans (a thread's own stack: `stack_base` lies in the
//! frame that started the runtime there), or at a coroutine's entry (a thread's or Fiber's
//! stack: corosensei's trampoline, whose row finds its caller through the link it keeps at
//! the top of the stack, where its frame pointer points).

use crate::stackmap::Here;
use gimli::{BaseAddresses, CfaRule, EhFrame, EhFrameHdr, EndianSlice, NativeEndian, Operation, ParsedEhFrameHdr, Register, RegisterRule, UnwindContext, UnwindExpression, UnwindSection};
use rustc_hash::FxHashMap;
use std::sync::Mutex;

type Bytes = EndianSlice<'static, NativeEndian>;

#[cfg(target_arch = "x86_64")]
const REGS: (Register, Register, Register) = (gimli::X86_64::RSP, gimli::X86_64::RBP, gimli::X86_64::RA);
#[cfg(target_arch = "aarch64")]
const REGS: (Register, Register, Register) = (gimli::AArch64::SP, gimli::AArch64::X29, gimli::AArch64::X30);

/// A loaded object (the program, a shared library, the vDSO) with unwind tables.
struct Module {
    /// its executable segments
    code: Vec<(usize, usize)>,
    bases: BaseAddresses,
    hdr: ParsedEhFrameHdr<Bytes>,
    eh_frame: EhFrame<Bytes>,
}

/// Where a frame keeps a register of its caller.
#[derive(Clone, Copy)]
enum Loc {
    /// still in the register
    Same,
    /// in the word this far from the caller's stack pointer
    At(i32),
    /// in the word this far from this frame's frame pointer (true) or stack pointer
    AtReg(bool, i32),
    /// nowhere: the outermost frame
    Undefined,
}

/// The table row for one address: the caller's stack pointer is `fp` or `sp` plus `cfa`, or
/// with `indirect` the word at `fp` or `sp` plus `at`, plus `cfa` (a frame that realigned its
/// stack; a coroutine's entry, whose caller is on the stack that resumed it).
#[derive(Clone, Copy)]
struct Rule {
    from_fp: bool,
    indirect: bool,
    at: i32,
    cfa: i32,
    ra: Loc,
    fp: Loc,
}

/// A row's expression of the one shape the compilers write for the above: a register plus
/// an offset, then perhaps "the word there", then perhaps plus a constant. (register,
/// offset, whether it reads the word, the constant)
fn reg_expr(m: &Module, e: &UnwindExpression<usize>) -> Option<(Register, i64, bool, i64)> {
    let enc = gimli::Encoding { address_size: 8, format: gimli::Format::Dwarf32, version: 4 };
    let mut ops = e.get(&m.eh_frame).ok()?.operations(enc);
    let Some(Operation::RegisterOffset { register, offset, .. }) = ops.next().ok()? else { return None };
    let (mut deref, mut plus) = (false, 0i64);
    while let Some(op) = ops.next().ok()? {
        match op {
            Operation::Deref { size: 8, space: false, .. } if !deref && plus == 0 => deref = true,
            Operation::PlusConstant { value } => plus = plus.checked_add(i64::try_from(value).ok()?)?,
            _ => return None,
        }
    }
    Some((register, offset, deref, plus))
}

struct State {
    modules: Vec<Module>,
    /// (address, its rule, or why the walk can't go on from there)
    rules: FxHashMap<usize, Result<Rule, &'static str>>,
    ctx: Box<UnwindContext<usize>>,
    /// the objects loaded when `modules` was read (dl_phdr_info's `dlpi_adds`)
    adds: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

unsafe extern "C" fn each_object(info: *mut libc::dl_phdr_info, _size: usize, data: *mut libc::c_void) -> libc::c_int {
    let (out, adds) = unsafe { &mut *(data as *mut (Vec<Module>, u64)) };
    let info = unsafe { &*info };
    *adds = info.dlpi_adds;
    if info.dlpi_phdr.is_null() {
        return 0;
    }
    let bias = info.dlpi_addr as usize;
    let (mut code, mut loads, mut hdr) = (Vec::new(), Vec::new(), None);
    for ph in unsafe { std::slice::from_raw_parts(info.dlpi_phdr, info.dlpi_phnum as usize) } {
        let seg = (bias.wrapping_add(ph.p_vaddr as usize), bias.wrapping_add(ph.p_vaddr as usize).wrapping_add(ph.p_memsz as usize));
        match ph.p_type {
            libc::PT_LOAD => {
                loads.push(seg);
                if ph.p_flags & libc::PF_X != 0 {
                    code.push(seg);
                }
            }
            libc::PT_GNU_EH_FRAME => hdr = Some(seg),
            _ => {}
        }
    }
    let Some((h0, h1)) = hdr.filter(|&(a, b)| b > a && !code.is_empty()) else { return 0 };
    let bytes = |a: usize, b: usize| -> &'static [u8] { unsafe { std::slice::from_raw_parts(a as *const u8, b - a) } };
    let bases = BaseAddresses::default().set_eh_frame_hdr(h0 as u64);
    let Ok(parsed) = EhFrameHdr::new(bytes(h0, h1), NativeEndian).parse(&bases, 8) else { return 0 };
    let in_load = |a: usize| loads.iter().find(|&&(s, e)| a >= s && a + 8 <= e).copied();
    let eh = match parsed.eh_frame_ptr() {
        gimli::Pointer::Direct(a) => a as usize,
        gimli::Pointer::Indirect(a) if in_load(a as usize).is_some() => unsafe { *(a as usize as *const usize) },
        _ => return 0,
    };
    // (the section's size isn't recorded: an entry is only ever read from its own offset,
    // which lies inside the segment that holds the section)
    let Some((_, end)) = in_load(eh) else { return 0 };
    out.push(Module { code, bases: bases.set_eh_frame(eh as u64), hdr: parsed, eh_frame: EhFrame::new(bytes(eh, end), NativeEndian) });
    0
}

fn load(st: &mut Option<State>) {
    let mut found: (Vec<Module>, u64) = (Vec::new(), 0);
    unsafe { libc::dl_iterate_phdr(Some(each_object), &mut found as *mut _ as *mut libc::c_void) };
    *st = Some(State { modules: found.0, rules: FxHashMap::default(), ctx: Box::new(UnwindContext::new()), adds: found.1 });
}

fn row(m: &Module, ctx: &mut UnwindContext<usize>, pc: usize) -> Result<Rule, &'static str> {
    let (sp, fp, ra) = REGS;
    let row = m.hdr.table().and_then(|t| t.unwind_info_for_address(&m.eh_frame, &m.bases, ctx, pc as u64, EhFrame::cie_from_offset).ok()).ok_or("no unwind information")?;
    let base = |r: Register| if r == sp { Some(false) } else if r == fp { Some(true) } else { None };
    let small = |n: i64| i32::try_from(n).ok();
    const CFA: &str = "a row whose rule for the caller's stack pointer this walk can't follow";
    let (from_fp, indirect, at, cfa) = match row.cfa() {
        CfaRule::RegisterAndOffset { register, offset } => (base(*register).ok_or(CFA)?, false, 0, small(*offset).ok_or(CFA)?),
        CfaRule::Expression(e) => match reg_expr(m, e).ok_or(CFA)? {
            (r, off, true, plus) => (base(r).ok_or(CFA)?, true, small(off).ok_or(CFA)?, small(plus).ok_or(CFA)?),
            (r, off, false, plus) => (base(r).ok_or(CFA)?, false, 0, off.checked_add(plus).and_then(small).ok_or(CFA)?),
        },
    };
    let loc = |r: Register| {
        Some(match row.register(r) {
            None | Some(RegisterRule::SameValue) => Loc::Same,
            Some(RegisterRule::Offset(n)) => Loc::At(small(n)?),
            Some(RegisterRule::Undefined) => Loc::Undefined,
            Some(RegisterRule::Expression(e)) => match reg_expr(m, &e)? {
                (r, off, false, plus) => Loc::AtReg(base(r)?, small(off.checked_add(plus)?)?),
                _ => return None,
            },
            _ => return None,
        })
    };
    const REG: &str = "a row whose rule for the return address or the frame pointer this walk can't follow";
    Ok(Rule { from_fp, indirect, at, cfa, ra: loc(ra).ok_or(REG)?, fp: loc(fp).ok_or(REG)? })
}

impl State {
    fn rule(&mut self, pc: usize) -> Result<Rule, &'static str> {
        if let Some(&r) = self.rules.get(&pc) {
            return r;
        }
        let r = match self.modules.iter().find(|m| m.code.iter().any(|&(s, e)| pc >= s && pc < e)) {
            Some(m) => row(m, &mut self.ctx, pc),
            None => Err("an address in no loaded object with unwind tables"),
        };
        if self.rules.len() >= 1 << 16 {
            self.rules.clear();
        }
        self.rules.insert(pc, r);
        r
    }
}

/// A library loaded since the tables were read (nothing in the runtime loads one after
/// boot; a C library might): read them again. Called before a collection's walks.
pub fn refresh() {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(st) = g.as_ref() {
        unsafe extern "C" fn adds(info: *mut libc::dl_phdr_info, _size: usize, data: *mut libc::c_void) -> libc::c_int {
            unsafe { *(data as *mut u64) = (*info).dlpi_adds };
            1
        }
        let mut n = 0u64;
        unsafe { libc::dl_iterate_phdr(Some(adds), &mut n as *mut u64 as *mut libc::c_void) };
        if n == st.adds {
            return;
        }
    }
    load(&mut g);
}

const ADDR: usize = 0x0000_ffff_ffff_ffff;

/// Why the last walk on this thread ended, and at which address (KENNY_GC_COMPACT_STATS=2).
pub fn last_stop() -> (&'static str, usize) {
    STOP.with(|s| s.get())
}
thread_local!(static STOP: std::cell::Cell<(&'static str, usize)> = const { std::cell::Cell::new(("", 0)) });

/// Walk the frames of the stack stopped at `at`, up to `hi`: `f(ret, sp, fp)` for each frame,
/// innermost first, with its return address and its caller's stack and frame pointer at that
/// call, until it returns false. Returns whether the walk got to the top of the stack (or was
/// told to stop).
pub fn walk(at: Here, hi: usize, f: impl FnMut(usize, usize, usize) -> bool) -> bool {
    walk_in(&crate::backtrace::compiled(), at, hi, f)
}

/// `walk`, for a caller that holds the table of compiled functions already.
pub fn walk_in(compiled: &crate::backtrace::Compiled, at: Here, hi: usize, mut f: impl FnMut(usize, usize, usize) -> bool) -> bool {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        load(&mut g);
    }
    let st = g.as_mut().unwrap();
    let Here { mut pc, mut sp, mut fp, lr } = at;
    let lo = sp;
    if sp == 0 || sp % 8 != 0 || sp >= hi {
        STOP.with(|s| s.set(("no stack pointer to start from", pc)));
        return false;
    }
    let read = |a: usize| (a >= lo && a % 8 == 0 && a.checked_add(8).is_some_and(|e| e <= hi)).then(|| unsafe { *(a as *const usize) });
    for n in 0..1_000_000 {
        let broken = |why: &'static str| {
            STOP.with(|s| s.set((why, pc)));
            false
        };
        let (cfa, ret, caller_fp);
        if compiled.returns_into(pc) {
            // a compiled frame: its record is at its frame pointer
            if fp < sp || fp % 8 != 0 {
                return broken("a compiled frame's frame pointer is off its stack");
            }
            let (Some(next), Some(r)) = (read(fp), read(fp + 8)) else { return true };
            (cfa, ret, caller_fp) = (fp + 16, r, next);
        } else {
            // (a return address can be the end of its function: the row is the call's)
            let rule = match st.rule(pc.wrapping_sub(1)) {
                Ok(r) => r,
                Err(why) => return broken(why),
            };
            if rule.indirect && rule.from_fp && fp >= sp && fp < hi && hi - fp <= 32 {
                // a coroutine's entry: its frame pointer is at the link to the stack that
                // resumed it, right under the top of this one
                return true;
            }
            let base = if rule.from_fp { fp } else { sp };
            let c = if rule.indirect { base.checked_add_signed(rule.at as isize).and_then(read) } else { Some(base) };
            let Some(c) = c.and_then(|c| c.checked_add_signed(rule.cfa as isize)).filter(|&c| c % 8 == 0 && c >= sp) else { return broken("the caller's stack pointer is off the stack") };
            if c > hi {
                // the frame that reaches past the top of what the collector scans
                return true;
            }
            let slot = |l: Loc, same: Option<usize>| match l {
                Loc::Same => same,
                Loc::At(o) => c.checked_add_signed(o as isize).and_then(read),
                Loc::AtReg(from_fp, o) => (if from_fp { fp } else { sp }).checked_add_signed(o as isize).and_then(read),
                Loc::Undefined => Some(0),
            };
            // (only the innermost frame can still have its return address in the link
            // register: every other one has made a call)
            let Some(r) = slot(rule.ra, (n == 0 && cfg!(target_arch = "aarch64")).then_some(lr)) else { return broken("the return address isn't on the stack") };
            let Some(nf) = slot(rule.fp, Some(fp)) else { return broken("the caller's frame pointer isn't on the stack") };
            (cfa, ret, caller_fp) = (c, r, nf);
        }
        let ret = ret & ADDR;
        if ret == 0 {
            // the outermost frame of a thread returns nowhere
            return hi - sp <= 4096 || broken("a frame that returns nowhere, far from the top of the stack");
        }
        if cfa == sp && n > 0 {
            // (only the innermost frame can take no stack)
            return broken("a frame that takes no stack");
        }
        if !f(ret, cfa, caller_fp) || cfa >= hi {
            return true;
        }
        (pc, sp, fp) = (ret, cfa, caller_fp);
    }
    false
}

/// The return address of the frame stopped at `at`.
pub fn return_address(at: Here, hi: usize) -> Option<usize> {
    let mut first = None;
    walk(at, hi, |ret, _, _| {
        first = Some(ret);
        false
    });
    first
}
