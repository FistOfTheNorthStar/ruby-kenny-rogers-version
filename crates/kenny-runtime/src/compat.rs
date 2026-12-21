//! Small compatibility shims found while compiling real gems (Rack, stdlib).

use crate::core::*;
use crate::tri;

pub const FL_BINARY: u32 = 16;

/// String#encode / encode! (the Encoding class itself is set up in extra.rs).
fn init_encoding() {
    let st = rt().c.string;
    fn set_enc(s: V, e: V) {
        let name = if is_str(e) {
            String::from_utf8_lossy(&rstr(e).b).to_ascii_uppercase()
        } else {
            let n = ivar_get(e, sym("@__name"));
            if is_str(n) { String::from_utf8_lossy(&rstr(n).b).into_owned() } else { "UTF-8".into() }
        };
        let h = hdr(s);
        h.flags &= !(FL_BINARY | (FL_BINARY << 1));
        match name.as_str() {
            "ASCII-8BIT" | "BINARY" => h.flags |= FL_BINARY,
            "US-ASCII" | "ASCII" => h.flags |= FL_BINARY << 1,
            _ => {}
        }
    }
    let _ = set_enc;
    defn(st, "encode", 0, -1, |s, a, _| crate::transcode::encode(s, a, false));
    defn(st, "encode!", 0, -1, |s, a, _| crate::transcode::encode(s, a, true));
}

fn urandom(n: usize) -> Vec<u8> {
    crate::openssl::urandom(n)
}
fn rng_next(s: V) -> u64 {
    let st = ivar_get(s, sym("@__state"));
    let mut x = if is_fix(st) { fix(st) as u64 } else { crate::kernel::rand_u64() } | 1;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    ivar_set(s, sym("@__state"), mkfix((x >> 2) as i64));
    x.wrapping_mul(0x2545F4914F6CDD1D)
}
fn init_random() {
    let r = new_class("Random", rt().c.object);
    set_global_const("Random", r as V);
    defn(r, "initialize", 0, 1, |s, a, _| {
        let seed = a.first().copied().filter(|x| is_fix(*x)).map(fix).unwrap_or_else(|| crate::kernel::rand_u64() as i64 >> 2);
        ivar_set(s, sym("@__seed"), mkfix(seed));
        ivar_set(s, sym("@__state"), mkfix(seed ^ 0x5DEECE66D));
        QNIL
    });
    defn(r, "seed", 0, 0, |s, _, _| ivar_get(s, sym("@__seed")));
    fn rand_with(a: &[V], next: &mut dyn FnMut() -> u64) -> V {
        let f = || 0.0f64;
        let _ = f;
        let unit = |x: u64| (x >> 11) as f64 / (1u64 << 53) as f64;
        match a.first().copied() {
            None | Some(QNIL) => float_new(unit(next())),
            Some(n) if is_fix(n) && fix(n) > 0 => mkfix((next() % fix(n) as u64) as i64),
            Some(n) if is_float(n) => float_new(unit(next()) * float_val(n)),
            Some(rg) if is_range(rg) => {
                let rr = rrange(rg);
                if is_fix(rr.lo) && is_fix(rr.hi) {
                    let hi = fix(rr.hi) - if rr.excl { 1 } else { 0 };
                    let span = (hi - fix(rr.lo) + 1).max(1) as u64;
                    mkfix(fix(rr.lo) + (next() % span) as i64)
                } else {
                    let lo = crate::fmt::num_to_f(rr.lo).unwrap_or(0.0);
                    let hi = crate::fmt::num_to_f(rr.hi).unwrap_or(1.0);
                    float_new(lo + unit(next()) * (hi - lo))
                }
            }
            Some(x) => arg_error(&format!("invalid argument - {}", crate::fmt::inspect_lossy(x))),
        }
    }
    defn(r, "rand", 0, 1, |s, a, _| rand_with(a, &mut || rng_next(s)));
    defn(r, "bytes", 1, 1, |s, a, _| {
        let n = fix(a[0]).max(0) as usize;
        let v: Vec<u8> = (0..n).map(|_| (rng_next(s) >> 32) as u8).collect();
        let v = str_new(v);
        hdr(v).flags |= FL_BINARY;
        v
    });
    defs(r, "rand", 0, 1, |_, a, _| rand_with(a, &mut crate::kernel::rand_u64));
    // random bytes are binary strings (SecureRandom checks `.length` against the request)
    fn urandom_v(_: V, a: &[V], _: V) -> V {
        let s = str_new(urandom(if is_fix(a[0]) { fix(a[0]).max(0) as usize } else { 0 }));
        hdr(s).flags |= FL_BINARY;
        s
    }
    defs(r, "bytes", 1, 1, urandom_v);
    defs(r, "urandom", 1, 1, urandom_v);
    defs(r, "raw_seed", 1, 1, urandom_v);
    defs(r, "new_seed", 0, 0, |_, _, _| {
        let b = urandom(8);
        mkfix((u64::from_le_bytes(b.try_into().unwrap()) >> 2) as i64)
    });
    defs(r, "srand", 0, 1, |_, a, _| send(rt().main_obj, sym("srand"), a, QNIL));
    let d = object_new(r);
    ivar_set(d, sym("@__seed"), mkfix(0));
    ivar_set(d, sym("@__state"), mkfix(0x1234567));
    const_set(r, sym("DEFAULT"), d);
}

fn init_locations() {
    let th = const_lookup(rt().c.object, sym("Thread")).unwrap() as *mut Class;
    let bt = new_module("Thread::Backtrace");
    const_set(th, sym("Backtrace"), bt as V);
    let loc = new_class("Thread::Backtrace::Location", rt().c.object);
    const_set(bt, sym("Location"), loc as V);
    fn parts(s: V) -> (String, i64) {
        let t = String::from_utf8_lossy(&rstr(ivar_get(s, sym("@__loc"))).b).into_owned();
        match t.rsplit_once(':') {
            Some((p, l)) => (p.to_string(), l.parse().unwrap_or(0)),
            None => (t, 0),
        }
    }
    fn label(s: V) -> V {
        let l = ivar_get(s, sym("@__label"));
        if l == QNIL { str_from("<main>") } else { l }
    }
    fn to_s(s: V) -> V {
        let l = label(s);
        let mut b = rstr(ivar_get(s, sym("@__loc"))).b.clone();
        b.extend_from_slice(b":in '");
        b.extend_from_slice(&rstr(l).b);
        b.push(b'\'');
        str_new(b)
    }
    defn(loc, "path", 0, 0, |s, _, _| str_from(&parts(s).0));
    defn(loc, "absolute_path", 0, 0, |s, _, _| {
        let p = parts(s).0;
        match std::fs::canonicalize(&p).or_else(|_| std::path::absolute(&p)) {
            Ok(a) => str_from(&a.display().to_string()),
            Err(_) => str_from(&p),
        }
    });
    defn(loc, "lineno", 0, 0, |s, _, _| mkfix(parts(s).1));
    defn(loc, "label", 0, 0, |s, _, _| label(s));
    // the method's own name: "block in Foo#bar" -> "bar", "Foo.baz" -> "baz"
    defn(loc, "base_label", 0, 0, |s, _, _| {
        let l = String::from_utf8_lossy(&rstr(label(s)).b).into_owned();
        let l = l.rsplit("block in ").next().unwrap_or(&l);
        if l.starts_with('<') || l.contains(' ') {
            return str_from(l);
        }
        let base = match l.split_once('#') {
            Some((_, m)) => m,
            None => match l.split_once('.') {
                Some((c, m)) if c.starts_with(|ch: char| ch.is_ascii_uppercase()) => m,
                _ => l,
            },
        };
        str_from(base)
    });
    defn(loc, "to_s", 0, 0, |s, _, _| to_s(s));
    defn(loc, "inspect", 0, 0, |s, _, _| crate::kernel::new_str_v(crate::fmt::str_inspect(&rstr(to_s(s)).b)));
    // caller(start = 1, length = nil) / caller(range): frames above the method calling it
    fn frames(a: &[V]) -> Result<Vec<usize>, V> {
        let mut addrs = crate::backtrace::capture();
        let (start, len) = match a.first() {
            None => (1, None),
            Some(&r) if is_range(r) => {
                let (lo, hi, excl) = (rrange(r).lo, rrange(r).hi, rrange(r).excl);
                let lo = if lo == QNIL { 0 } else { fix(lo) };
                let len = if hi == QNIL { None } else { Some((fix(hi) - lo + if excl { 0 } else { 1 }).max(0)) };
                (lo, len)
            }
            Some(&st) => {
                if !is_fix(st) {
                    return Err(type_error("no implicit conversion into Integer"));
                }
                (fix(st), a.get(1).filter(|v| **v != QNIL).map(|v| fix(*v)))
            }
        };
        if start < 0 {
            return Err(arg_error(&format!("negative level ({start})")));
        }
        let start = (start as usize).min(addrs.len());
        addrs.drain(..start);
        if let Some(n) = len {
            addrs.truncate(n.max(0) as usize);
        }
        Ok(addrs)
    }
    defn(rt().c.kernel, "caller_locations", 0, 2, |_, a, _| match frames(a) {
        Ok(f) => crate::backtrace::locations(&f),
        Err(e) => e,
    });
    // Thread.each_caller_location(start = 1, length = nil) { |loc| } (the arguments are Ruby 3.4's)
    let th = const_lookup(rt().c.object, sym("Thread")).unwrap() as *mut Class;
    defs(th, "each_caller_location", 0, 2, |_, a, b| {
        let locs = match frames(a) {
            Ok(f) => crate::backtrace::locations(&f),
            Err(e) => return e,
        };
        let locs = crate::gc::RVec::from(rary(locs).v.clone());
        for &l in locs.iter() {
            crate::tri!(call_block(b, &[l]));
        }
        QNIL
    });
    defn(rt().c.kernel, "caller", 0, 2, |_, a, _| match frames(a) {
        Ok(f) => ary_new(crate::backtrace::lines(&f).iter().map(|l| str_from(l)).collect()),
        Err(e) => e,
    });
}

/// Ruby 3.2's Data: the class exists from the start (code reopens it); `Data.define` loads
/// the rest from the embedded kenny/data.rb.
fn init_data() {
    let data = new_class("Data", rt().c.object);
    set_global_const("Data", data as V);
    defs(data, "define", 0, -1, |s, a, b| {
        if crate::compat::require_compiled("kenny/data").is_none() {
            return raise(rt().c.not_implemented_error, "Data.define: kenny/data was not compiled into this binary");
        }
        if pst().pending_is_set() {
            return UNDEF;
        }
        send(s, sym("__kenny_define"), a, b)
    });
}

fn init_monitor() {
    let mon = const_lookup(rt().c.object, sym("Monitor")).unwrap() as *mut Class;
    fn me() -> V {
        send0(const_lookup(rt().c.object, sym("Thread")).unwrap(), "current")
    }
    fn try_enter(s: V) -> V {
        if ivar_get(s, sym("@__owner")) == me() {
            crate::tri!(send0(s, "enter"));
            return QTRUE;
        }
        let m = ivar_get(s, sym("@__mutex"));
        if m != QNIL && truthy(send0(m, "locked?")) {
            return QFALSE;
        }
        crate::tri!(send0(s, "enter"));
        QTRUE
    }
    defn(mon, "try_enter", 0, 0, |s, _, _| try_enter(s));
    defn(mon, "try_mon_enter", 0, 0, |s, _, _| try_enter(s));
    defn(mon, "mon_try_enter", 0, 0, |s, _, _| try_enter(s));
    defn(mon, "mon_locked?", 0, 0, |s, _, _| bool_v(truthy(ivar_get(s, sym("@__owner")))));
    defn(mon, "mon_check_owner", 0, 0, |s, _, _| {
        if ivar_get(s, sym("@__owner")) != me() {
            let te = const_lookup(rt().c.object, sym("ThreadError")).unwrap() as *mut Class;
            return raise(te, "current thread not owner");
        }
        QNIL
    });
    // used by MonitorMixin::ConditionVariable#wait
    defn(mon, "wait_for_cond", 2, 2, |s, a, _| {
        let count = ivar_get(s, sym("@__count"));
        let m = ivar_get(s, sym("@__mutex"));
        ivar_set(s, sym("@__owner"), QNIL);
        let r = send(a[0], sym("wait"), &[m, a[1]], QNIL);
        let saved = std::mem::replace(&mut pst().pending, Throw::None);
        ivar_set(s, sym("@__owner"), me());
        ivar_set(s, sym("@__count"), count);
        pst().pending = saved;
        if r == UNDEF { UNDEF } else { QTRUE }
    });
    defn(mon, "new_cond", 0, 0, |s, _, _| {
        let mm = const_lookup(rt().c.object, sym("MonitorMixin"));
        match mm.and_then(|m| const_get_under(m as *mut Class, sym("ConditionVariable"))) {
            Some(cv) => send1(cv, "new", s),
            None => send0(const_lookup(rt().c.object, sym("ConditionVariable")).unwrap(), "new"),
        }
    });
}

static BINDING: G<*mut Class> = G::new(std::ptr::null_mut());

/// A Binding in Kenny captures `self` and a snapshot of the locals (they live in registers;
/// see docs/LANGUAGE.md).
#[unsafe(no_mangle)]
pub extern "C" fn kn_binding_new(self_: V) -> V {
    let b = object_new(*BINDING.get());
    ivar_set(b, sym("@__self"), self_);
    b
}
/// `binding` with the locals visible where it is called ([name Symbol, value, ...]).
#[unsafe(no_mangle)]
pub extern "C" fn kn_binding_new_l(self_: V, locals: V) -> V {
    // (the compiler makes every receiverless `binding` this call: when self has a `binding`
    // method of its own, such as an attr_reader, that is what it calls)
    let mid = sym("binding");
    let m = find_method(class_of(self_), mid);
    let kernel = unsafe { (*rt().c.kernel).methods.get(&mid).copied() };
    if !m.is_null() && kernel.is_some_and(|k| k as *const Method != m) {
        return send(self_, mid, &[], QNIL);
    }
    let b = kn_binding_new(self_);
    set_binding_locals(b, locals);
    // (where: for Binding#source_location, symbolized when asked)
    if let Some(&pc) = crate::backtrace::capture().first() {
        ivar_set(b, sym("@__pc"), mkfix(pc as i64));
    }
    b
}
fn set_binding_locals(b: V, locals: V) {
    let h = hash_new();
    if is_ary(locals) {
        let items = rary(locals).v.clone();
        for pair in items.chunks(2) {
            if pair.len() == 2 {
                crate::hash::hset(h, pair[0], pair[1]);
            }
        }
    }
    ivar_set(b, sym("@__locals"), h);
}
/// A block literal's proc, with the locals visible where it was written (a snapshot, for
/// Proc#binding: the compiler passes them for blocks in the program's own code and in code
/// compiled at runtime, such as templates).
#[unsafe(no_mangle)]
pub extern "C" fn kn_proc_set_locals(p: V, locals: V) -> V {
    ivar_set(p, sym("@__blocals"), locals);
    p
}
/// A call site's locals for the string `src` it is about to eval.
#[unsafe(no_mangle)]
pub extern "C" fn kn_eval_locals(locals: V, src: V) -> V {
    let p = pst();
    p.eval_locals = locals;
    p.eval_src = src;
    QNIL
}
/// The class body a `Kernel#eval` call site is lexically in, for the string `src` it is about
/// to eval (after kn_eval_locals): `class X` in the string defines it there, and its
/// constants resolve from there, as CRuby's eval inherits the caller's cref.
#[unsafe(no_mangle)]
pub extern "C" fn kn_eval_cref(cref: V, src: V) -> V {
    let p = pst();
    if p.eval_src == src && is_class(cref) && cref != rt().c.object as V {
        p.eval_cref = cref;
    }
    QNIL
}
/// (an eval unit's top scope, on entry) Its cref slot gets the class of the eval that is
/// running, if its call site gave one.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kn_eval_cref_into(slot: *mut [V; 2]) -> V {
    let p = pst();
    let c = std::mem::replace(&mut p.eval_cref_run, QNIL);
    if is_class(c) {
        unsafe { (*slot)[0] = c };
    }
    QNIL
}
/// A Binding's locals as eval takes them ([name Symbol, value, ...], or nil).
pub fn binding_locals(b: V) -> V {
    let h = ivar_get(b, sym("@__locals"));
    if !is_hash(h) {
        return QNIL;
    }
    let mut v = Vec::new();
    for (k, x) in crate::hash::pairs(h) {
        v.push(k);
        v.push(x);
    }
    ary_new(v)
}
fn binding_lvar_name(v: V) -> Result<V, V> {
    if is_sym(v) {
        Ok(v)
    } else if is_str(v) {
        Ok(mksym(sym(&String::from_utf8_lossy(&rstr(v).b))))
    } else {
        let shown = crate::fmt::inspect(v).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        Err(type_error(&format!("{shown} is not a symbol nor a string")))
    }
}
pub fn binding_receiver(b: V) -> Option<V> {
    if is_kind(b, Kind::Object) && real_class(b) == *BINDING.get() { Some(ivar_get(b, sym("@__self"))) } else { None }
}

/// The name given to Binding#implicit_parameter_get / _defined?, which must be `it` or `_1`..`_9`.
fn implicit_param_name(b: V, v: V) -> Result<u32, V> {
    let id = if is_sym(v) {
        sym_id(v)
    } else if is_str(v) {
        sym(&String::from_utf8_lossy(&rstr(v).b))
    } else {
        let shown = crate::fmt::inspect(v).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        return Err(type_error(&format!("{shown} is not a symbol nor a string")));
    };
    let n = sym_name(id);
    if n == b"it" || (n.len() == 2 && n[0] == b'_' && (b'1'..=b'9').contains(&n[1])) {
        Ok(id)
    } else {
        Err(name_error(&format!("'{}' is not an implicit parameter", sym_str(id)), id, b))
    }
}
/// A NameError with its `name` and `receiver`.
fn name_error(msg: &str, name: u32, receiver: V) -> V {
    let e = exc_new(rt().c.name_error, msg);
    ivar_set(e, sym("@name"), mksym(name));
    ivar_set(e, sym("@receiver"), receiver);
    raise_exc(e)
}

fn init_binding() {
    let b = new_class("Binding", rt().c.object);
    set_global_const("Binding", b as V);
    *BINDING.get() = b;
    set_global_const("TOPLEVEL_BINDING", kn_binding_new(rt().main_obj));
    defn(b, "receiver", 0, 0, |s, _, _| ivar_get(s, sym("@__self")));
    defn(b, "eval", 1, 3, |s, a, _| {
        crate::backtrace::with_binding_label(s, || {
            crate::kernel::eval_string_l(a[0], 0, ivar_get(s, sym("@__self")), binding_locals(s), a.get(1).copied().unwrap_or(QNIL), a.get(2).copied().unwrap_or(QNIL))
        })
    });
    // (a snapshot taken where `binding` was called: local_variable_set changes the
    // Binding's copy, which later evals through it see, not the original variable)
    fn lvars(s: V) -> V {
        let h = ivar_get(s, sym("@__locals"));
        if is_hash(h) {
            return h;
        }
        let h = hash_new();
        ivar_set(s, sym("@__locals"), h);
        h
    }
    defn(b, "local_variables", 0, 0, |s, _, _| send0(lvars(s), "keys"));
    defn(b, "local_variable_defined?", 1, 1, |s, a, _| {
        let n = match binding_lvar_name(a[0]) { Ok(n) => n, Err(e) => return e };
        send(lvars(s), sym("key?"), &[n], QNIL)
    });
    defn(b, "local_variable_get", 1, 1, |s, a, _| {
        let n = match binding_lvar_name(a[0]) { Ok(n) => n, Err(e) => return e };
        let h = lvars(s);
        if !truthy(tri!(send(h, sym("key?"), &[n], QNIL))) {
            return name_error(&format!("local variable '{}' is not defined for {}", sym_str(sym_id(n)), String::from_utf8_lossy(&crate::fmt::inspect(s).unwrap_or_default())), sym_id(n), s);
        }
        crate::hash::hget(h, n)
    });
    defn(b, "local_variable_set", 2, 2, |s, a, _| {
        let n = match binding_lvar_name(a[0]) { Ok(n) => n, Err(e) => return e };
        crate::hash::hset(lvars(s), n, a[1]);
        a[1]
    });
    defn(b, "irb", 0, 0, |_, _, _| raise(rt().c.not_implemented_error, "binding.irb is not available in compiled programs"));
    if crate::misc::ruby4() {
        // Ruby 4.0: a block's `it` / `_1`..`_9` seen through its binding. A Kenny binding
        // sees no locals, so it has none of these either.
        defn(b, "implicit_parameters", 0, 0, |_, _, _| ary_new(vec![]));
        defn(b, "implicit_parameter_defined?", 1, 1, |s, a, _| match implicit_param_name(s, a[0]) {
            Ok(_) => QFALSE,
            Err(e) => e,
        });
        defn(b, "implicit_parameter_get", 1, 1, |s, a, _| match implicit_param_name(s, a[0]) {
            Ok(id) => name_error(&format!("implicit parameter '{}' is not defined for {}", sym_str(id), crate::fmt::any_to_s(s)), id, s),
            Err(e) => e,
        });
    }
    defn(rt().c.proc_, "binding", 0, 0, |s, _, _| {
        let b = kn_binding_new(rproc(s).self_);
        let l = ivar_get(s, sym("@__blocals"));
        if l != QNIL {
            set_binding_locals(b, l);
        }
        ivar_set(b, sym("@__proc"), s);
        b
    });
    // [file, line] where the binding was made (a block's: where the block is)
    defn(b, "source_location", 0, 0, |s, _, _| {
        let p = ivar_get(s, sym("@__proc"));
        if p != QNIL {
            return send0(p, "source_location");
        }
        let pc = ivar_get(s, sym("@__pc"));
        if is_fix(pc) {
            if let Some((file, line, _)) = crate::backtrace::symbolize(fix(pc) as usize) {
                return ary_new(vec![crate::kernel::new_str_v(file), mkfix(line)]);
            }
        }
        QNIL
    });
    defn(rt().c.kernel, "binding", 0, 0, |s, _, _| kn_binding_new(s));
}

fn init_objectspace() {
    // Only the cheap parts: Kenny tracks classes anyway, and WeakMap is a plain map here.
    let os = new_module("ObjectSpace");
    set_global_const("ObjectSpace", os as V);
    defs(os, "each_object", 0, 1, |_, a, b| {
        let want = a.first().copied();
        let ok = want.is_some_and(|w| w == rt().c.class as V || w == rt().c.module as V)
            || want.is_some_and(|w| is_class(w) && rclass(w).is_singleton);
        if !ok {
            return raise(rt().c.not_implemented_error, "ObjectSpace.each_object only supports Class/Module (see docs/LANGUAGE.md)");
        }
        let modules_too = want == Some(rt().c.module as V);
        let classes: Vec<V> = crate::gc::all_classes()
            .iter()
            .filter(|c| unsafe { !(***c).is_singleton && (modules_too || !(***c).is_module) && !(***c).name.is_empty() })
            .map(|c| *c as V)
            .collect();
        let classes = crate::gc::RVec::from(classes);
        if !is_proc(b) {
            return crate::misc::enum_for(ary_new(classes.to_vec()), "each", &[]);
        }
        for i in 0..classes.len() {
            crate::tri!(call_block(b, &[classes[i]]));
        }
        mkfix(classes.len() as i64)
    });
    defs(os, "garbage_collect", 0, 1, |_, _, _| {
        crate::gc::collect_now();
        QNIL
    });
    defs(os, "count_objects", 0, 1, |_, _, _| {
        let h = hash_new();
        crate::hash::hset(h, mksym(sym("TOTAL")), mkfix(crate::gc::stats().1 as i64));
        h
    });
    defs(os, "define_finalizer", 1, 2, |_, a, _| ary_new(vec![mkfix(0), a.get(1).copied().unwrap_or(QNIL)]));
    defs(os, "undefine_finalizer", 1, 1, |_, a, _| a[0]);
    for name in ["WeakMap", "WeakKeyMap"] {
        let wm = new_class("", rt().c.object);
        const_set(os, sym(name), wm as V);
        defn(wm, "initialize", 0, 0, |s, _, _| {
            ivar_set(s, sym("@__h"), hash_new());
            QNIL
        });
        defn(wm, "[]", 1, 1, |s, a, _| crate::hash::hget(ivar_get(s, sym("@__h")), a[0]));
        // (the key itself, as CRuby keeps it: a Hash would keep a frozen copy of a String)
        defn(wm, "[]=", 2, 2, |s, a, _| {
            rhash(ivar_get(s, sym("@__h"))).m.insert(HKey(a[0]), a[1]);
            a[1]
        });
        defn(wm, "key?", 1, 1, |s, a, _| bool_v(rhash(ivar_get(s, sym("@__h"))).m.contains_key(&HKey(a[0]))));
        defn(wm, "delete", 1, 1, |s, a, _| rhash(ivar_get(s, sym("@__h"))).m.shift_remove(&HKey(a[0])).unwrap_or(QNIL));
        defn(wm, "getkey", 1, 1, |s, a, _| rhash(ivar_get(s, sym("@__h"))).m.get_key_value(&HKey(a[0])).map(|(k, _)| k.0).unwrap_or(QNIL));
        if name == "WeakKeyMap" {
            // Rails' connection pool clears its WeakKeyMap of leases on disconnect
            defn(wm, "clear", 0, 0, |s, _, _| {
                ivar_set(s, sym("@__h"), hash_new());
                s
            });
            continue;
        }
        defn(wm, "include?", 1, 1, |s, a, _| bool_v(rhash(ivar_get(s, sym("@__h"))).m.contains_key(&HKey(a[0]))));
        defn(wm, "member?", 1, 1, |s, a, _| bool_v(rhash(ivar_get(s, sym("@__h"))).m.contains_key(&HKey(a[0]))));
        defn(wm, "size", 0, 0, |s, _, _| mkfix(rhash(ivar_get(s, sym("@__h"))).m.len() as i64));
        defn(wm, "length", 0, 0, |s, _, _| mkfix(rhash(ivar_get(s, sym("@__h"))).m.len() as i64));
        defn(wm, "keys", 0, 0, |s, _, _| send0(ivar_get(s, sym("@__h")), "keys"));
        defn(wm, "values", 0, 0, |s, _, _| send0(ivar_get(s, sym("@__h")), "values"));
        fn each_via(s: V, b: V, via: &str) -> V {
            send(ivar_get(s, sym("@__h")), sym(via), &[], b);
            s
        }
        defn(wm, "each", 0, 0, |s, _, b| each_via(s, b, "each"));
        defn(wm, "each_pair", 0, 0, |s, _, b| each_via(s, b, "each_pair"));
        defn(wm, "each_key", 0, 0, |s, _, b| each_via(s, b, "each_key"));
        defn(wm, "each_value", 0, 0, |s, _, b| each_via(s, b, "each_value"));
    }
    // Class#subclasses (Ruby 3.1) / #attached_object (3.2)
    defn(rt().c.class, "subclasses", 0, 0, |s, _, _| {
        let v: Vec<V> = crate::gc::all_classes()
            .iter()
            .filter(|c| unsafe {
                let mut sup = (***c).superclass;
                while !sup.is_null() && ((*sup).is_singleton || (*sup).is_module) {
                    sup = (*sup).superclass;
                }
                !(***c).is_singleton && sup == s as *mut Class
            })
            .map(|c| *c as V)
            .collect();
        ary_new(v)
    });
    defn(rt().c.class, "attached_object", 0, 0, |s, _, _| {
        let k = rclass(s);
        if k.is_singleton { k.attached } else { type_error(&format!("'{}' is not a singleton class", class_name(s as *mut Class))) }
    });
}

pub fn init() {
    // ErrorHighlight, which CRuby loads at startup. It needs RubyVM::AbstractSyntaxTree to
    // point at a column, so here `spot` always gives what CRuby gives when it can't: nil.
    // Rails' debug exception page calls it for every backtrace line.
    if const_lookup(rt().c.object, sym("ErrorHighlight")).is_none() {
        let eh = new_module("ErrorHighlight");
        set_global_const("ErrorHighlight", eh as V);
        defs(eh, "spot", 0, -1, |_, _, _| QNIL);
    }
    // An empty RubyVM: RUBY_ENGINE is "ruby", so gems reach for it unguarded (aws-sdk's user
    // agent asks `RubyVM.const_defined?(:YJIT)`). Its CRuby internals (InstructionSequence,
    // AbstractSyntaxTree, YJIT) stay absent, so `defined?(RubyVM::X)` checks still see none.
    if const_lookup(rt().c.object, sym("RubyVM")).is_none() {
        set_global_const("RubyVM", new_module("RubyVM") as V);
    }
    defn(rt().c.kernel, "load", 1, 2, |_, a, _| kernel_load(a));
    if let Some(le) = const_lookup(rt().c.object, sym("LoadError")) {
        defn(le as *mut Class, "path", 0, 0, |s, _, _| ivar_get(s, sym("@path")));
    }
    // $LOAD_PATH / $: and $LOADED_FEATURES / $" (files are resolved at build time; these
    // exist so code that inspects or extends them keeps working)
    let lp = ary_new(INITIAL_LOAD_PATH.get().iter().map(|d| str_from(d)).collect());
    let lf = ary_new(vec![]);
    for (n, v) in [("$LOAD_PATH", lp), ("$:", lp), ("$-I", lp), ("$LOADED_FEATURES", lf), ("$\"", lf)] {
        rt().gvars.insert(sym(n), v);
    }
    // warnings on, not verbose (CRuby's default); `$VERBOSE = nil` silences `warn`
    if rt().gvars.get(&sym("$VERBOSE")).is_none() {
        rt().gvars.insert(sym("$VERBOSE"), QFALSE);
    }
    // $LOAD_PATH.resolve_feature_path(name): [:rb, path] for a compiled-in file, [:so, name]
    // for a feature the runtime provides natively, nil otherwise (Ruby 3.3's erb/util asks
    // it whether the erb/escape accelerator exists)
    defn(singleton_class(lp), "resolve_feature_path", 1, 1, |_, a, _| {
        let name = match crate::fmt::to_s(a[0]) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(_) => return UNDEF,
        };
        let base = name.trim_end_matches(".rb").trim_end_matches(".so").trim_end_matches(".bundle");
        if FEATURES.get().iter().any(|f| f.names.contains(&base)) {
            return ary_new(vec![mksym(sym("so")), str_from(&format!("{base}.so"))]);
        }
        if compiled_entry(base).is_some() {
            return ary_new(vec![mksym(sym("rb")), str_from(&format!("{base}.rb"))]);
        }
        QNIL
    });
    let c = rt().c;
    init_objectspace();
    init_binding();
    init_monitor();
    init_data();
    init_encoding();
    init_random();
    init_locations();
    defn(c.module, "ruby2_keywords", 0, -1, |_, _, _| QNIL);
    defn(c.module, "deprecate_constant", 0, -1, |s, _, _| s);
    defn(c.module, "protected_method_defined?", 1, 2, |_, _, _| QFALSE);
    defn(c.module, "public_instance_method", 1, 1, |s, a, _| send(s, sym("instance_method"), a, QNIL));
    defn(c.module, "singleton_class?", 0, 0, |s, _, _| bool_v(rclass(s).is_singleton));
    defn(c.module, "remove_const", 1, 1, |s, a, _| match crate::kernel::sym_arg(a[0]) {
        Ok(id) => {
            bump_const_serial();
            crate::abi::cfold_invalidate(id);
            rclass(s).consts.remove(&id).unwrap_or(QNIL)
        }
        Err(e) => e,
    });
    defn(c.module, "class_variables", 0, 1, |s, _, _| ary_new(rclass(s).cvars.keys().map(|k| mksym(*k)).collect()));
    // most gems branch on RUBY_ENGINE == "ruby"; Kenny is detectable via KENNY_VERSION
    set_global_const("RUBY_ENGINE", str_from("ruby"));
    set_global_const("RUBY_ENGINE_VERSION", str_from(&crate::misc::ruby_release().version));
    set_global_const("KENNY_VERSION", str_from(env!("CARGO_PKG_VERSION")));
    defn(c.kernel, "ruby2_keywords", 0, -1, |_, _, _| QNIL);
    defn(c.proc_, "ruby2_keywords", 0, 0, |s, _, _| s);
    // bang versions built on the non-bang ones (nil when unchanged, like Ruby)
    for (bang, plain) in [("delete!", "delete"), ("tr!", "tr"), ("tr_s!", "tr"), ("delete_prefix!", "delete_prefix"), ("delete_suffix!", "delete_suffix")] {
        let plain_id = sym(plain);
        let p = proc_new_native(
            Box::new(move |s, a, b| {
                crate::tri!(check_frozen(s));
                let r = crate::tri!(send(s, plain_id, a, b));
                if is_str(r) && rstr(r).b != rstr(s).b {
                    rstr(s).b.set(rstr(r).b.clone());
                    s
                } else {
                    QNIL
                }
            }),
            0,
            -1,
        );
        add_method(c.string, sym(bang), Body::Proc(p));
    }
}

/// Drop a pending exception (used by `defined?(expr)` which never raises).
#[unsafe(no_mangle)]
pub extern "C" fn kn_clear_pending() -> V {
    pst().pending = Throw::None;
    QNIL
}

/// `class << obj` opened inside a module body: constants resolve through that module.
#[unsafe(no_mangle)]
pub extern "C" fn kn_set_lexical_parent(c: V, cref: V) -> V {
    if is_class(c) && is_class(cref) && c != cref {
        let k = rclass(c);
        if k.lexical_parent.is_null() {
            k.lexical_parent = cref as *mut Class;
        }
    }
    c
}

/// `m.module_eval(string)` on an anonymous module: in CRuby the string's constants resolve
/// through the caller's lexical scope too (dry-logic's `Rule::Interface < Module`), which the
/// module's lexical parent stands for here.
#[unsafe(no_mangle)]
pub extern "C" fn kn_eval_scope(m: V, cref: V) -> V {
    if !is_class(m) || !is_class(cref) || m == cref || cref == rt().c.object as V {
        return QNIL;
    }
    let k = rclass(m);
    if !k.name.is_empty() || k.is_singleton || !k.lexical_parent.is_null() {
        return QNIL;
    }
    // (no cycle: the caller's scope isn't inside this module)
    let mut p = cref as *mut Class;
    while !p.is_null() {
        if p == m as *mut Class {
            return QNIL;
        }
        p = unsafe { (*p).lexical_parent };
    }
    k.lexical_parent = cref as *mut Class;
    QNIL
}

// ---------- runtime-provided features (native replacements for C extensions) ----------

struct Feature {
    names: &'static [&'static str],
    init: Option<fn()>,
    loaded: bool,
}
static FEATURES: crate::mt::L<Vec<Feature>> = crate::mt::L::new(Vec::new());

/// Register a feature implemented natively by the runtime: `require "name"` succeeds and
/// runs `init` once (so e.g. `JSON` only exists after `require "json"`, like CRuby).
pub fn provide_feature(names: &'static [&'static str], init: Option<fn()>) {
    FEATURES.get().push(Feature { names, init, loaded: false });
}

/// Kernel#require hook: Some(true/false) if `base` names a runtime-provided feature.
/// How $LOADED_FEATURES lists a library: `name.rb`, or for one CRuby ships as a C extension
/// alone, `name.bundle` (`.so` off macOS).
fn feature_name(key: &str) -> String {
    const EXTS: &[&str] = &["stringio", "strscan", "etc", "io/console", "io/wait", "io/nonblock", "zlib", "fcntl", "pty", "continuation", "cgi/escape"];
    if EXTS.contains(&key) {
        format!("{key}.{}", if cfg!(target_os = "macos") { "bundle" } else { "so" })
    } else {
        format!("{key}.rb")
    }
}

pub fn require_feature(base: &str) -> Option<V> {
    // the lock is held while `init` runs, so a second thread requiring it waits
    let mut fs = FEATURES.get();
    let i = fs.iter().position(|f| f.names.contains(&base))?;
    if fs[i].loaded {
        return Some(QFALSE);
    }
    fs[i].loaded = true;
    if let Some(init) = fs[i].init {
        init();
    }
    drop(fs);
    // listed like a file (CRuby lists the library's path; `json.rb`, `strscan.bundle` ...)
    if let Some(&lf) = rt().gvars.get(&sym("$LOADED_FEATURES")) {
        if is_ary(lf) {
            rary(lf).v.push(str_from(&feature_name(base)));
        }
    }
    Some(QTRUE)
}

// ---------- precompiled files reachable by runtime `require` / autoload ----------

/// key -> (top-level function, loaded flag, content hash of the source it was compiled from)
static FILE_TABLE: G<Option<std::collections::HashMap<String, (CompiledFn, *mut V, u64)>>> = G::new(None);
/// The `-I` directories the program was built with: `$LOAD_PATH` starts with them.
static INITIAL_LOAD_PATH: G<Vec<String>> = G::new(Vec::new());

/// Called by the program's `main` before the runtime starts.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kn_register_load_path(p: *const u8, len: u64) {
    INITIAL_LOAD_PATH.get().push(String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, len as usize) }).into_owned());
}

/// The directories whose compiled-in files are checked against the disk (the compiler's
/// `Options::fresh_dirs`: a test binary's project directories).
static FRESH_DIRS: G<Vec<String>> = G::new(Vec::new());
/// The compiled files under `FRESH_DIRS` whose source on disk is no longer what was compiled
/// (or is gone), by their top-level function: absolute path. Filled on the first `require`.
static CHANGED_FILES: G<Option<std::collections::HashMap<usize, String>>> = G::new(None);

/// Called by the program's `main` before the runtime starts.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kn_register_fresh_dir(p: *const u8, len: u64) {
    let mut d = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, len as usize) }).into_owned();
    if !d.ends_with('/') {
        d.push('/');
    }
    FRESH_DIRS.get().push(d);
}

/// The path of the compiled file with top-level function `f` if its source changed since the
/// build. The first call reads every compiled file of the fresh directories (a few
/// milliseconds for thousands of files); a program without such directories reads nothing.
fn changed_file(f: CompiledFn) -> Option<String> {
    let dirs = FRESH_DIRS.get();
    if dirs.is_empty() {
        return None;
    }
    let changed = CHANGED_FILES.get().get_or_insert_with(|| {
        let mut changed = std::collections::HashMap::new();
        let (Some(table), Some(paths)) = (FILE_TABLE.get().as_ref(), FEATURE_PATHS.get().as_ref()) else { return changed };
        let mut seen = std::collections::HashSet::new();
        for (f, flag, hash) in table.values() {
            let Some(path) = paths.get(&(*flag as usize)).filter(|p| dirs.iter().any(|d| p.starts_with(d.as_str()))) else { continue };
            if !seen.insert(*flag as usize) {
                continue;
            }
            if std::fs::read(path).map_or(true, |src| src_hash(&src) != *hash) {
                changed.insert(*f as usize, path.clone());
            }
        }
        if std::env::var_os("KENNY_VERBOSE").is_some() && !changed.is_empty() {
            let mut names: Vec<&String> = changed.values().collect();
            names.sort();
            eprintln!("kenny: {} of the project's files changed since the build, compiled now when required:", names.len());
            for n in names {
                eprintln!("kenny:   {n}");
            }
        }
        changed
    });
    changed.get(&(f as usize)).cloned()
}

/// Run a compiled file's top level: QTRUE, or UNDEF if it raised. A file that changed since
/// the build (`changed_file`) is compiled from the disk instead, and one that is gone raises
/// LoadError, as requiring it under CRuby would.
fn run_top_level(f: CompiledFn) -> V {
    if let Some(path) = changed_file(f) {
        match (*LOAD_HOOK.get(), std::fs::read(&path)) {
            (Some(hook), Ok(src)) => return hook(&src, &path),
            (_, Err(_)) => {
                let le = const_lookup(rt().c.object, sym("LoadError")).unwrap();
                let e = exc_new(le as *mut Class, &format!("cannot load such file -- {path}"));
                ivar_set(e, sym("@path"), str_from(&path));
                return raise_exc(e);
            }
            // (no runtime compiler in this binary: the compiled code is all there is)
            (None, Ok(_)) => {}
        }
    }
    let r = unsafe { f(rt().main_obj, 0, std::ptr::null(), QNIL) };
    if r == UNDEF { UNDEF } else { QTRUE }
}

/// Each compiled file's absolute path, by its loaded flag: what `$LOADED_FEATURES` lists.
static FEATURE_PATHS: G<Option<std::collections::HashMap<usize, String>>> = G::new(None);

/// Called by the program's `main` before the runtime starts (no Ruby objects involved).
/// Keys: a file's absolute path (with its extension), then its names under the load paths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kn_register_file(key: *const u8, len: u64, f: CompiledFn, flag: *mut V, hash: u64) {
    let k = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(key, len as usize) }).into_owned();
    let paths = FEATURE_PATHS.get().get_or_insert_with(std::collections::HashMap::new);
    if k.starts_with('/') {
        paths.entry(flag as usize).or_insert_with(|| k.clone());
    } else if !feature_name(&k).ends_with(".rb") {
        // (Kenny's Ruby file standing in for a library CRuby has as a C extension: listed as
        // that, `stringio.bundle`)
        paths.insert(flag as usize, feature_name(&k));
    }
    let k = k.strip_suffix(".rb").map(str::to_string).unwrap_or(k);
    FILE_TABLE.get().get_or_insert_with(std::collections::HashMap::new).entry(k).or_insert((f, flag, hash));
}

/// The absolute path `$LOADED_FEATURES` lists for the compiled file with this loaded flag.
fn feature_path(flag: *mut V) -> Option<String> {
    FEATURE_PATHS.get().as_ref()?.get(&(flag as usize)).cloned()
}

/// A compiled file just ran for a `require`: list it in `$LOADED_FEATURES` (by its
/// absolute path, as CRuby does).
pub fn run_feature(f: CompiledFn, flag: *mut V) -> V {
    if listed_by_hand(flag) {
        return QFALSE;
    }
    let r = run_file_once(f, flag);
    if r == QTRUE {
        provide_compiled(flag);
    }
    r
}
fn provide_compiled(flag: *mut V) {
    let Some(feature) = feature_path(flag) else { return };
    if let Some(lf) = rt().gvars.get(&sym("$LOADED_FEATURES")).copied().filter(|lf| is_ary(*lf)) {
        rary(lf).v.push(str_from(&feature));
        note_pushed(&feature);
    }
}

/// `require "name"` (or `require_relative`, with `name` nil) compiled to the file it names,
/// when that file isn't loaded yet or `require` may have been redefined: calls the Ruby
/// definition of `require` if there is one (`KnDirect::require_hook`), else runs the file
/// once and lists it in `$LOADED_FEATURES`.
#[unsafe(no_mangle)]
pub extern "C" fn kn_require_lit(flag: *mut V, f: CompiledFn, self_: V, name: V) -> V {
    if is_sym(name) && crate::core::KN_DIRECT.require_hook.load(std::sync::atomic::Ordering::Relaxed) != 0 {
        let mid = sym("require");
        let m = find_method(class_of(self_), mid);
        if !m.is_null() && !matches!(unsafe { &(*m).body }, Body::Native(..)) {
            return send(self_, mid, &[str_from(&sym_str(sym_id(name)))], QNIL);
        }
    }
    let fl = unsafe { &*(flag as *const std::sync::atomic::AtomicU64) };
    if fl.load(std::sync::atomic::Ordering::Acquire) == 1 {
        return QFALSE;
    }
    run_feature(f, flag)
}

/// `require "name"` of a file that isn't compiled in under that name: looked for along
/// `$LOAD_PATH` as it is now (a directory the program added at runtime, as RSpec and Rails
/// add `lib/`): a compiled-in file there by its absolute path, else (with the runtime
/// compiler) one on disk or in the binary's embedded files.
pub fn require_via_load_path(name: &str) -> Option<V> {
    if name.starts_with('/') || name.starts_with("./") || name.starts_with("../") || name.is_empty() {
        return None;
    }
    let lp = rt().gvars.get(&sym("$LOAD_PATH")).copied().filter(|v| is_ary(*v))?;
    // (rooted: an entry's `to_path` runs Ruby code, and the entries after it are read later)
    let dirs = crate::gc::Rooted::of(rary(lp).v.to_vec());
    let file = if name.ends_with(".rb") { name.to_string() } else { format!("{name}.rb") };
    let jit = LOAD_HOOK.get().is_some();
    for d in dirs {
        let d = if is_str(d) {
            d
        } else if respond_to(d, sym("to_path")) {
            match send(d, sym("to_path"), &[], QNIL) {
                v if is_str(v) => v,
                _ => continue,
            }
        } else {
            continue;
        };
        let dir = String::from_utf8_lossy(&rstr(d).b).into_owned();
        let Ok(dir) = std::path::absolute(&dir) else { continue };
        let cand = dir.join(&file);
        let cand = cand.to_string_lossy();
        if file_entry(&cand).is_some() {
            return require_compiled(&cand);
        }
        if jit && disk_source(&cand, false).is_some() {
            return require_from_disk(&cand);
        }
    }
    None
}

/// Same as `kenny_compiler::src_hash` (FNV-1a 64): the hash recorded for each compiled file.
pub fn src_hash(b: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &x in b {
        h ^= x as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Runtime compiler for source files (installed by the JIT-enabled runtime): runs the file's
/// top level and returns QTRUE, or UNDEF if it raised. Arguments: source, absolute path.
/// `load` uses it for a file that changed since the build or isn't compiled in (Rails code
/// reloading in development), `require` for an absolute path that isn't compiled in.
pub static LOAD_HOOK: G<Option<fn(&[u8], &str) -> V>> = G::new(None);

fn file_entry(name: &str) -> Option<(CompiledFn, *mut V, u64)> {
    let t = FILE_TABLE.get();
    let t = t.as_ref()?;
    if let Some(&e) = t.get(name.trim_end_matches(".rb")) {
        return Some(e);
    }
    let canon = std::fs::canonicalize(name).ok()?;
    t.get(canon.to_string_lossy().trim_end_matches(".rb")).copied()
}

/// The file `name` names (as given, or with `.rb` when `with_rb`): (absolute path, source,
/// served from the binary's embedded image). In the image or on disk (see vfs.rs: in a
/// deployed binary the image wins; in development the app's files come from disk).
fn disk_source(name: &str, with_rb: bool) -> Option<(String, Vec<u8>, bool)> {
    let mut cands = vec![name.to_string()];
    if with_rb && !name.ends_with(".rb") {
        cands.insert(0, format!("{name}.rb"));
    }
    for c in cands {
        if let Some((k, e)) = crate::vfs::find_with_path(c.as_bytes()).filter(|(_, e)| !e.dir) {
            return Some((String::from_utf8_lossy(&k).into_owned(), crate::vfs::contents(e).to_vec(), true));
        }
        let d = crate::vfs::disk(c.as_bytes()).into_owned();
        let p = std::path::Path::new(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&d));
        if p.is_file() {
            let abs = std::fs::canonicalize(p).ok()?;
            let src = std::fs::read(&abs).ok()?;
            return Some((abs.to_string_lossy().into_owned(), src, false));
        }
    }
    None
}

/// Files `require`d from disk through the runtime compiler (absolute paths).
/// (real path, the path listed in $LOADED_FEATURES)
static DISK_REQUIRED: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// Files being `require`d from disk right now (a circular require of one returns false).
static DISK_LOADING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// `require "/abs/path"` of a file that isn't compiled in but exists (e.g. a file added to a
/// Rails app while it runs in development): compile it at runtime, once.
pub fn require_from_disk(name: &str) -> Option<V> {
    let hook = (*LOAD_HOOK.get())?;
    if !(name.starts_with('/') || name.starts_with("./") || name.starts_with("../")) {
        return None;
    }
    let (abs, src, _) = disk_source(name, true)?;
    if FILE_TABLE.get().as_ref().is_some_and(|t| t.contains_key(abs.trim_end_matches(".rb"))) {
        return require_compiled(&abs);
    }
    // $LOADED_FEATURES lists the expanded path, not the real one (CRuby's; /var, not /private/var)
    let mut feature = std::path::absolute(name).map(|p| p.display().to_string()).unwrap_or_else(|_| abs.clone());
    if abs.ends_with(".rb") && !feature.ends_with(".rb") {
        feature.push_str(".rb");
    }
    if DISK_LOADING.lock().unwrap_or_else(|e| e.into_inner()).contains(&abs) {
        return Some(QFALSE);
    }
    {
        let lf = rt().gvars.get(&sym("$LOADED_FEATURES")).copied().filter(|lf| is_ary(*lf));
        let mut d = DISK_REQUIRED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = d.iter().position(|(a, _)| *a == abs) {
            // still loaded, unless the program took it out of $LOADED_FEATURES since
            // (Zeitwerk's reload)
            if !lf.is_some_and(|lf| !lf_contains(lf, &d[i].1)) {
                return Some(QFALSE);
            }
            d.remove(i);
        }
        d.push((abs.clone(), feature.clone()));
    }
    DISK_LOADING.lock().unwrap_or_else(|e| e.into_inner()).push(abs.clone());
    let r = hook(&src, &abs);
    {
        let mut l = DISK_LOADING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = l.iter().rposition(|x| *x == abs) {
            l.remove(i);
        }
    }
    // (listed once it has run, as in CRuby)
    if r == UNDEF {
        DISK_REQUIRED.lock().unwrap_or_else(|e| e.into_inner()).retain(|(a, _)| *a != abs);
    } else if let Some(&lf) = rt().gvars.get(&sym("$LOADED_FEATURES")) {
        if is_ary(lf) {
            rary(lf).v.push(str_from(&feature));
        }
    }
    Some(r)
}

/// Run a precompiled file for `require name`: Some(true) loaded now, Some(false) already loaded,
/// Some(UNDEF) raised, None if it isn't in the binary.
/// `load(path)`: run a compiled-in file again (unlike require, every time).
pub fn load_compiled(name: &str) -> Option<V> {
    let (f, flag, _) = file_entry(name)?;
    unsafe {
        (*(flag as *const std::sync::atomic::AtomicU64)).store(1, std::sync::atomic::Ordering::Release);
        let r = f(rt().main_obj, 0, std::ptr::null(), QNIL);
        if r == UNDEF {
            return Some(UNDEF);
        }
    }
    Some(QTRUE)
}

fn kernel_load(a: &[V]) -> V {
    let path = if is_str(a[0]) { a[0] } else { crate::tri!(send0(a[0], "to_path")) };
    if !is_str(path) {
        return type_error("no implicit conversion into String");
    }
    let name = String::from_utf8_lossy(&rstr(path).b).into_owned();
    // a file that changed on disk since the build, or isn't compiled in: compile it now
    if let Some(hook) = *LOAD_HOOK.get() {
        if let Some((abs, src, embedded)) = disk_source(&name, false) {
            let entry = file_entry(&abs);
            // an embedded file that is compiled in: its compiled code is the same source
            if !(embedded && entry.is_some()) && entry.is_none_or(|e| e.2 != src_hash(&src)) {
                if let Some((_, flag, _)) = entry {
                    unsafe { (*(flag as *const std::sync::atomic::AtomicU64)).store(1, std::sync::atomic::Ordering::Release) };
                }
                return hook(&src, &abs);
            }
        }
    }
    match load_compiled(&name) {
        Some(r) => r,
        // a relative name is also looked for under the $LOAD_PATH directories (railties
        // loads "rails/tasks/framework.rake" so), as in CRuby
        None if !name.starts_with('/') && !name.starts_with("./") && !name.starts_with("../") && (*LOAD_HOOK.get()).is_some() => {
            let lp = rt().gvars.get(&sym("$LOAD_PATH")).copied().filter(|v| is_ary(*v)).map(|v| rary(v).v.clone()).unwrap_or_default();
            for d in lp.into_iter().filter(|d| is_str(*d)) {
                let full = format!("{}/{name}", String::from_utf8_lossy(&rstr(d).b));
                if let Some((abs, src, _)) = disk_source(&full, false) {
                    return ((*LOAD_HOOK.get()).unwrap())(&src, &abs);
                }
            }
            let le = const_lookup(rt().c.object, sym("LoadError")).unwrap();
            let e = exc_new(le as *mut Class, &format!("cannot load such file -- {name}"));
            ivar_set(e, sym("@path"), str_from(&name));
            raise_exc(e)
        }
        None => {
            let le = const_lookup(rt().c.object, sym("LoadError")).unwrap();
            let e = exc_new(le as *mut Class, &format!("cannot load such file -- {name}"));
            ivar_set(e, sym("@path"), str_from(&name));
            raise_exc(e)
        }
    }
}

/// The compiled file `require name` would run, and its loaded flag.
pub fn compiled_entry(name: &str) -> Option<(CompiledFn, *mut V)> {
    let key = name.trim_end_matches(".rb");
    FILE_TABLE.get().as_ref()?.get(key).map(|e| (e.0, e.1))
}

/// A compiled file that hasn't run, whose path the program put in `$LOADED_FEATURES` itself
/// (a stand-in loaded in its place; rails_helper's skipped capybara files): loaded, as in
/// CRuby. The entries seen so far are kept in a set, so this is cheap for the thousands of
/// files a Rails app requires.
fn listed_by_hand(flag: *mut V) -> bool {
    let fl = unsafe { &*(flag as *const std::sync::atomic::AtomicU64) };
    if fl.load(std::sync::atomic::Ordering::Acquire) != 0 {
        return false;
    }
    let Some(feature) = feature_path(flag) else { return false };
    let Some(lf) = rt().gvars.get(&sym("$LOADED_FEATURES")).copied().filter(|lf| is_ary(*lf)) else { return false };
    let mut g = LF_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let (arr, seen, set) = g.get_or_insert_with(|| (0, 0, std::collections::HashSet::new()));
    let v = &rary(lf).v;
    if *arr != lf as usize || v.len() < *seen {
        (*arr, *seen) = (lf as usize, 0);
        set.clear();
    }
    for x in v.iter().skip(*seen) {
        if is_str(*x) {
            set.insert(rstr(*x).b.to_vec());
        }
    }
    *seen = v.len();
    if !set.contains(feature.as_bytes()) {
        return false;
    }
    drop(g);
    // (the set may still hold an entry deleted since; and one this runtime added is a file
    // that ran and was unloaded)
    let by_hand = lf_contains(lf, &feature) && !PUSHED_FEATURES.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.contains(&feature));
    // (the flag stays: taken out of $LOADED_FEATURES again, the file loads)
    by_hand
}
/// `listed_by_hand`'s view of `$LOADED_FEATURES`: (the Array, entries seen, their strings)
static LF_SEEN: std::sync::Mutex<Option<(usize, usize, std::collections::HashSet<Vec<u8>>)>> = std::sync::Mutex::new(None);

/// Whether `$LOADED_FEATURES` lists `feature`.
fn lf_contains(lf: V, feature: &str) -> bool {
    rary(lf).v.iter().any(|x| is_str(*x) && rstr(*x).b[..] == *feature.as_bytes())
}

/// Features this runtime added to `$LOADED_FEATURES` (by a `require` that went through it). If
/// one is gone from there later, a program unloaded it (Zeitwerk's reload deletes the file's
/// path and requires it again), and the next `require` runs the file again, as in CRuby
/// (also those a literal `require` in compiled code ran: kn_require_lit)
static PUSHED_FEATURES: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);

fn note_pushed(feature: &str) {
    PUSHED_FEATURES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(feature.to_string());
}

/// Whether `feature` was added to `$LOADED_FEATURES` by this runtime and removed since.
fn was_unloaded(lf: Option<V>, feature: &str) -> bool {
    let Some(lf) = lf else { return false };
    let pushed = PUSHED_FEATURES.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.contains(feature));
    pushed && !lf_contains(lf, feature)
}

pub fn require_compiled(name: &str) -> Option<V> {
    let key = name.trim_end_matches(".rb");
    let (f, flag, _) = match FILE_TABLE.get().as_ref()?.get(key) {
        Some(e) => *e,
        // (an absolute path through a symlink, or not canonical)
        None if key.starts_with('/') => file_entry(name)?,
        None => return None,
    };
    let feature = feature_path(flag).unwrap_or_else(|| feature_name(key));
    let lf = rt().gvars.get(&sym("$LOADED_FEATURES")).copied().filter(|lf| is_ary(*lf));
    let fl = unsafe { &*(flag as *const std::sync::atomic::AtomicU64) };
    if fl.load(std::sync::atomic::Ordering::Acquire) == 1 && was_unloaded(lf, &feature) {
        let _ = fl.compare_exchange(1, 0, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire);
    }
    if listed_by_hand(flag) {
        return Some(QFALSE);
    }
    // listed once the file has run, as in CRuby (Zeitwerk's require hook reads
    // `$LOADED_FEATURES.last`); a circular require sees the file's loading flag instead
    let r = run_file_once(f, flag);
    if r == QTRUE {
        if let Some(lf) = rt().gvars.get(&sym("$LOADED_FEATURES")).copied().filter(|lf| is_ary(*lf)) {
            rary(lf).v.push(str_from(&feature));
            note_pushed(&feature);
        }
    }
    Some(r)
}

/// Run a compiled file unless it already ran: QTRUE if it ran now, QFALSE if it had (or is
/// being loaded by this same thread: a circular require), UNDEF if it raised. If another
/// thread is loading it right now, wait for that to finish first (CRuby's require lock).
/// `flag`: 0 = not loaded, 1 = loaded, otherwise the token of the loading thread.
pub fn run_file_once(f: CompiledFn, flag: *mut V) -> V {
    use std::sync::atomic::{AtomicU64, Ordering};
    let fl = unsafe { &*(flag as *const AtomicU64) };
    let me = crate::thread::current_token();
    loop {
        match fl.compare_exchange(0, me, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                let r = run_top_level(f);
                // as in CRuby, a file that raised isn't loaded: requiring it again runs it again
                // (and raises again: `rescue LoadError` around an optional dependency works twice)
                fl.store(if r == UNDEF { 0 } else { 1 }, Ordering::Release);
                return if r == UNDEF { UNDEF } else { QTRUE };
            }
            Err(1) => return QFALSE,
            Err(t) if t == me => return QFALSE,
            Err(_) => {
                if crate::thread::wait_a_moment() {
                    return UNDEF;
                }
            }
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn kn_require_file(flag: *mut V, f: CompiledFn) -> V {
    run_file_once(f, flag)
}
