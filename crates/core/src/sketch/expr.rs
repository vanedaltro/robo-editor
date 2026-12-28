//! Compiles expressions: types, conversions, calls, and how objects begin and end.

use super::ast::*;
use super::code::*;
use super::r#gen::{Auto, Drop, Func, DEEPEST, Gen, MOST_LOOKS, Sym};
use super::lex::Pos;
use super::native::Native;
use super::types::*;
use super::{NOT_HERE, R, fail, quiet};
use std::rc::Rc;

/// Where something is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Of a variable whose declaration was wrong.
    Nowhere,
    Reg(Reg),
    Global(u32),
    Frame(u32),
    /// Behind the address in a register.
    Ptr(Reg, i32),
}

impl Place {
    pub fn plus(self, off: u32) -> Place {
        match self {
            Place::Global(a) => Place::Global(a + off),
            Place::Frame(a) => Place::Frame(a + off),
            Place::Ptr(r, a) => Place::Ptr(r, a.wrapping_add(off as i32)),
            p => p,
        }
    }
}

#[derive(Clone, Debug)]
pub enum K {
    Void,
    Const(u64),
    Reg(Reg),
    /// Something that has a place and can be assigned to.
    At(Place),
    /// An object that ends with the statement.
    Temp(Place),
    Funcs(Vec<usize>),
    /// Functions of the object at a place. The last is whether the class of the object
    /// decides which one, as opposed to `Base::name()`.
    Method(Place, Ty, Vec<usize>, bool),
}

#[derive(Clone, Debug)]
pub struct Val {
    pub ty: Ty,
    pub k: K,
}

impl Val {
    pub fn place(&self) -> Option<Place> {
        match self.k {
            K::At(p) | K::Temp(p) => Some(p),
            _ => None,
        }
    }
}

pub enum Arg<'a> {
    E(&'a Expr),
    V(Val),
}

/// The values in braces, or the arguments of a constructor.
#[derive(Clone, Copy)]
pub enum Items<'a> {
    Named(&'a [(Option<Name>, Expr)]),
    Plain(&'a [Expr]),
}

impl<'a> Items<'a> {
    fn len(self) -> usize {
        match self {
            Items::Named(l) => l.len(),
            Items::Plain(l) => l.len(),
        }
    }
    fn get(self, i: usize) -> Option<(Option<&'a Name>, &'a Expr)> {
        match self {
            Items::Named(l) => l.get(i).map(|(n, e)| (n.as_ref(), e)),
            Items::Plain(l) => l.get(i).map(|e| (None, e)),
        }
    }
    fn args(self) -> Vec<Arg<'a>> {
        (0..self.len()).filter_map(|i| self.get(i)).map(|(_, e)| Arg::E(e)).collect()
    }
}

enum Target {
    Id(usize),
    Ptr(Reg),
}

/// Where a function returns an object to, if the caller knows a good place.
type Dest = Option<(u32, Place)>;

/// Functions of the ESP32 that sketches call and nobody simulates.
const MISSING: &[(&str, &str)] = &[
    ("timerBegin", "Hardware timers are not simulated. Compare micros() in loop() instead, or use a task."),
    ("timerAttachInterrupt", "Hardware timers are not simulated."),
    ("touchAttachInterrupt", "Interrupts of touch pins are not simulated."),
    ("esp_deep_sleep_start", "Sleep modes are not simulated."),
    ("esp_light_sleep_start", "Sleep modes are not simulated."),
    ("esp_sleep_enable_timer_wakeup", "Sleep modes are not simulated."),
];

/// Whether an expression assigns something, and whether it calls something that may.
fn changes(e: &Expr) -> (bool, bool) {
    let both = |list: &[&Expr]| list.iter().map(|e| changes(e)).fold((false, false), |a, b| (a.0 | b.0, a.1 | b.1));
    let all = |list: &[Expr]| list.iter().map(changes).fold((false, false), |a, b| (a.0 | b.0, a.1 | b.1));
    match &e.k {
        Ex::Assign(..) | Ex::Step { .. } => (true, true),
        Ex::Call(f, a) => (changes(f).0 | all(a).0, true),
        Ex::Make(_, a) | Ex::New(_, _, a) => (all(a).0, true),
        Ex::Unary(_, a) | Ex::Member(a, ..) | Ex::Cast(_, a, _) | Ex::Delete(a) => changes(a),
        Ex::Binary(_, a, b) | Ex::Comma(a, b) | Ex::Index(a, b) => both(&[a, b]),
        Ex::Cond(a, b, c) => both(&[a, b, c]),
        Ex::List(items) => items.iter().map(|i| changes(&i.1)).fold((false, false), |a, b| (a.0 | b.0, a.1 | b.1)),
        _ => (false, false),
    }
}

/// How many letters differ, up to three.
fn distance(a: &str, b: &str) -> usize {
    if a.eq_ignore_ascii_case(b) {
        return 1;
    }
    if a.len().abs_diff(b.len()) > 2 || a.len() > 60 {
        return 9;
    }
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut last = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let cost = last + (x != y) as usize;
            last = row[j + 1];
            row[j + 1] = cost.min(last + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// What happens with an object by itself.
#[derive(Clone, Copy, Debug)]
pub struct Traits {
    /// When it begins, and when it ends.
    makes: bool,
    ends: bool,
    /// A copy is only one of its bytes, for a new object and for one that is there.
    copies: bool,
    assigns: bool,
}

impl Gen {
    // ---- Names ----

    pub fn signature(&self, id: usize) -> String {
        let f = &self.funcs[id];
        let params: Vec<String> = f.params.iter().map(|p| self.t.name(*p)).chain(f.variadic.then(|| "...".into())).collect();
        let class = f.class.map_or(String::new(), |c| format!("{}::", self.t.classes[c as usize].name));
        let ret = if f.role == Role::Plain { self.t.name(f.ret) + " " } else { String::new() };
        let tilde = if f.role == Role::Destructor { "~" } else { "" };
        format!("{ret}{class}{tilde}{}({})", f.name, params.join(", "))
    }

    fn bases(&self, class: u32) -> impl Iterator<Item = u32> + '_ {
        std::iter::successors(Some(class), |c| self.classes[*c as usize].base)
    }

    /// Whether code of the current function may use something hidden in a class.
    fn may_use(&self, class: u32) -> bool {
        let Some(me) = self.f.class else { return false };
        // A class inside another one sees everything of that.
        self.t.derives(me, class) || self.t.classes[me as usize].name.starts_with(&format!("{}::", self.t.classes[class as usize].name))
    }
    fn check_hidden(&self, class: u32, hidden: bool, name: &str, at: Pos) -> R<()> {
        if hidden && !self.may_use(class) {
            return fail(at, format!("'{}::{name}' is private within this context", self.t.classes[class as usize].name));
        }
        Ok(())
    }

    /// Functions of a class by name. A class of the library adds to those of its base, as
    /// `using Print::write` does there; others hide them.
    fn methods(&self, class: u32, name: &str) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        for c in self.bases(class) {
            if let Some(list) = self.classes[c as usize].funcs.get(name) {
                for f in list {
                    let same = |o: &usize| self.funcs[*o].params == self.funcs[*f].params && self.funcs[*o].steady == self.funcs[*f].steady;
                    if !out.iter().any(same) {
                        out.push(*f);
                    }
                }
                if !self.classes[c as usize].library {
                    break;
                }
            }
        }
        out
    }

    /// A member of the object at `place`, whose type says whether it is constant.
    fn member(&mut self, place: Option<Place>, class: u32, constant: bool, name: &Name, at: Pos) -> R<Option<Val>> {
        for c in self.bases(class).collect::<Vec<_>>() {
            if let Some(f) = self.classes[c as usize].fields.iter().find(|f| f.name == *name) {
                let (ty, off, hidden) = (f.ty, f.off, f.hidden);
                self.check_hidden(c, hidden, name, at)?;
                let Some(place) = place else { return fail(at, format!("invalid use of member '{}::{name}' in static member function", self.t.classes[c as usize].name)) };
                if place == Place::Nowhere {
                    return quiet(at);
                }
                if self.t.is_ref(ty) {
                    let r = self.reg()?;
                    self.load(place.plus(off), Ty::UINT, r);
                    return Ok(Some(Val { ty: self.t.target(ty), k: K::At(Place::Ptr(r, 0)) }));
                }
                return Ok(Some(Val { ty: if constant { ty.steady() } else { ty }, k: K::At(place.plus(off)) }));
            }
            if let Some(s) = self.classes[c as usize].statics.get(name).cloned() {
                return self.symbol(&s, name, at).map(Some);
            }
        }
        let set = self.methods(class, name);
        if set.is_empty() {
            return Ok(None);
        }
        let t = self.t.of(Kind::Class(class));
        let ty = if constant { t.steady() } else { t };
        Ok(Some(Val { ty: Ty::VOID, k: K::Method(place.unwrap_or(Place::Nowhere), ty, set, true) }))
    }

    fn symbol(&mut self, s: &Sym, name: &str, at: Pos) -> R<Val> {
        let late = |line: u32| {
            fail(at, format!("'{name}' was not declared in this scope. It is defined further down, on line {}. Move it up, or declare it first.", line + 1))
        };
        Ok(match s {
            Sym::Const(t, v) => Val { ty: *t, k: K::Const(*v) },
            Sym::Funcs(list) => {
                let seen: Vec<usize> = list.iter().copied().filter(|f| self.funcs[*f].order <= self.f.order).collect();
                if seen.is_empty() {
                    let f = &self.funcs[list[0]];
                    return late(f.at.line);
                }
                Val { ty: Ty::VOID, k: K::Funcs(seen) }
            }
            Sym::Var(g) => {
                if g.order > self.f.order {
                    return late(g.place.line);
                }
                if let Some(v) = g.value {
                    return Ok(Val { ty: g.ty, k: K::Const(v) });
                }
                if self.t.is_ref(g.ty) {
                    let r = self.reg()?;
                    self.emit(Op::Get { c: Cell::U32, d: r, at: g.at });
                    return Ok(Val { ty: self.t.target(g.ty), k: K::At(Place::Ptr(r, 0)) });
                }
                Val { ty: g.ty, k: K::At(Place::Global(g.at)) }
            }
            Sym::Broken => return quiet(at),
        })
    }

    /// The object whose function this is.
    fn this_place(&self) -> Option<(Place, Ty)> {
        self.f.this.map(|(r, t)| (Place::Ptr(r, 0), t))
    }

    fn lookup(&mut self, name: &Name, at: Pos) -> R<Option<Val>> {
        if let Some(v) = self.f.vars.iter().rev().find(|v| v.name == *name) {
            return match (v.place, v.value) {
                (Place::Nowhere, _) => quiet(at),
                (_, Some(c)) => Ok(Some(Val { ty: v.ty.plain(), k: K::Const(c) })),
                (p, _) => Ok(Some(Val { ty: v.ty, k: K::At(p) })),
            };
        }
        if let Some(c) = self.f.class {
            let this = self.this_place();
            let constant = this.is_some_and(|t| t.1.is_const());
            if let Some(v) = self.member(this.map(|t| t.0), c, constant, name, at)? {
                return Ok(Some(v));
            }
            // Constants of the classes around this one.
            let mut scope: &str = &self.t.classes[c as usize].name.clone();
            while let Some(i) = scope.rfind("::") {
                scope = &scope[..i];
                if let Some(o) = self.types.get(scope).and_then(|t| self.t.class(*t))
                    && let Some(s) = self.classes[o as usize].statics.get(name).cloned()
                {
                    return self.symbol(&s, name, at).map(Some);
                }
            }
        }
        match self.globals.get(name).cloned() {
            Some(s) => self.symbol(&s, name, at).map(Some),
            None => Ok(None),
        }
    }

    /// `A::b`, and the function it names is called as written.
    fn qualified(&mut self, path: &[Name], at: Pos) -> R<Val> {
        let full = path.join("::");
        if let Some(s) = self.globals.get(&*full).cloned() {
            return self.symbol(&s, &full, at);
        }
        let (name, owner) = match path.split_last() {
            Some((n, o)) => (n.clone(), o.join("::")),
            None => return quiet(at),
        };
        let mut found = self.types.get(&*owner).copied();
        // An enum or class inside the class that this function belongs to.
        if let (None, Some(c)) = (found, self.f.class) {
            for c in self.bases(c).collect::<Vec<_>>() {
                let inner = format!("{}::{owner}", self.t.classes[c as usize].name);
                found = found.or(self.types.get(&*inner).copied());
            }
        }
        let Some(t) = found else { return fail(at, format!("'{owner}' has not been declared")) };
        if let Kind::Enum(e) = self.t.kind(t) {
            let inner = format!("{}::{name}", self.t.enums[*e as usize].name);
            return match self.globals.get(&*inner).cloned() {
                Some(s) => self.symbol(&s, &inner, at),
                None => fail(at, format!("'{name}' is not a member of '{owner}'")),
            };
        }
        let Some(c) = self.t.class(t) else { return fail(at, format!("'{owner}' is not a class or enum")) };
        let this = self.this_place().filter(|_| self.f.class.is_some_and(|me| self.t.derives(me, c)));
        match self.member(this.map(|t| t.0), c, this.is_some_and(|t| t.1.is_const()), &name, at)? {
            Some(Val { ty, k: K::Method(p, t, set, _) }) => Ok(Val { ty, k: K::Method(p, t, set, false) }),
            Some(v) => Ok(v),
            None => fail(at, format!("'{name}' is not a member of '{owner}'")),
        }
    }

    fn unknown<T>(&self, name: &str, at: Pos) -> R<T> {
        if let Some((_, why)) = MISSING.iter().find(|m| m.0 == name) {
            return fail(at, format!("{name}() is not available in the browser demo. {why}"));
        }
        if self.around.iter().any(|n| **n == *name) {
            return fail(at, format!("Lambdas that use the variables around them, such as '{name}', are not available in the browser demo. Make it global or static."));
        }
        // Looking for a similar name is slow, and nobody reads that many mistakes.
        if self.fails.len() >= 50 {
            return fail(at, format!("'{name}' was not declared in this scope."));
        }
        let members = self.f.class.into_iter().flat_map(|c| self.classes[c as usize].fields.iter().map(|f| &f.name).chain(self.classes[c as usize].funcs.keys()));
        let names = self.f.vars.iter().map(|v| &v.name).chain(members).chain(self.globals.keys());
        let most = if name.len() < 4 { 1 } else { 2 };
        // The same one each time, although a map has no order.
        let near = names.filter(|n| !n.contains("::") && n.len() > 1).map(|n| (distance(name, n), n)).filter(|d| d.0 <= most).min();
        let hint = match near {
            Some((_, n)) => format!(" Did you mean '{n}'?"),
            None if !self.arduino => " Perhaps #include <Arduino.h> is missing at the top.".into(),
            None => String::new(),
        };
        fail(at, format!("'{name}' was not declared in this scope.{hint}"))
    }

    // ---- Registers and memory ----

    /// Puts a constant in a register.
    pub fn number(&mut self, v: u64, d: Reg) {
        match i32::try_from(v as i64) {
            Ok(v) => self.emit(Op::Int { d, v }),
            Err(_) => {
                let ix = self.wide.iter().position(|w| *w == v).unwrap_or_else(|| {
                    self.wide.push(v);
                    self.wide.len() - 1
                });
                self.emit(Op::Wide { d, ix: ix as u32 })
            }
        };
    }
    fn load(&mut self, place: Place, ty: Ty, d: Reg) {
        let c = self.t.cell(ty);
        match place {
            Place::Reg(a) => self.emit(Op::Move { d, a }),
            Place::Global(at) => self.emit(Op::Get { c, d, at }),
            Place::Frame(off) => self.emit(Op::GetF { c, d, off }),
            Place::Ptr(p, off) => self.emit(Op::Load { c, d, p, off }),
            Place::Nowhere => 0,
        };
    }
    pub fn store(&mut self, place: Place, ty: Ty, a: Reg) {
        let c = self.t.cell(ty);
        match place {
            Place::Reg(d) => if a != d { self.emit(Op::Move { d, a }) } else { 0 },
            Place::Global(at) => self.emit(Op::Put { c, a, at }),
            Place::Frame(off) => self.emit(Op::PutF { c, a, off }),
            Place::Ptr(p, off) => self.emit(Op::Store { c, a, p, off }),
            Place::Nowhere => 0,
        };
    }
    /// A register with the address of a place.
    pub fn address(&mut self, place: Place, hint: Option<Reg>) -> Reg {
        if let Place::Ptr(r, 0) = place {
            return r;
        }
        let d = hint.or_else(|| self.reg().ok()).unwrap_or(0);
        match place {
            Place::Global(a) => self.number(u64::from(a), d),
            Place::Frame(off) => drop(self.emit(Op::Local { d, off })),
            Place::Ptr(a, v) => drop(self.emit(Op::AddI { d, a, v })),
            Place::Reg(_) => {
                // The search for such variables has overlooked one.
                let at = self.f.pos;
                self.fails.push(super::Fail { at, message: format!("The address of a local variable cannot be used like this in the browser demo. {NOT_HERE}") });
            }
            Place::Nowhere => {}
        }
        d
    }
    /// A register that holds a scalar. `hint` is where the caller would like it.
    pub fn value(&mut self, v: &Val, hint: Option<Reg>) -> R<Reg> {
        Ok(match &v.k {
            K::Reg(r) | K::At(Place::Reg(r)) => *r,
            K::Const(c) => {
                let d = match hint {
                    Some(d) => d,
                    None => self.reg()?,
                };
                self.number(*c, d);
                d
            }
            K::At(p) | K::Temp(p) => {
                let d = match hint {
                    Some(d) => d,
                    None => self.reg()?,
                };
                self.load(*p, v.ty, d);
                d
            }
            _ => return fail(self.f.pos, "void value not ignored as it ought to be"),
        })
    }
    /// The same, always in the given register.
    fn value_in(&mut self, v: &Val, d: Reg) -> R<()> {
        let r = self.value(v, Some(d))?;
        if r != d {
            self.emit(Op::Move { d, a: r });
        }
        Ok(())
    }
    /// Stores a scalar. Constants for global variables need no code before the start.
    fn put(&mut self, place: Place, ty: Ty, v: &Val) -> R<()> {
        if let (K::Const(c), Place::Global(at), true) = (&v.k, place, self.f.early && self.f.maybe == 0) {
            let cell = self.t.cell(ty);
            self.poke(at, cell, *c);
            return Ok(());
        }
        let hint = if let Place::Reg(r) = place { Some(r) } else { None };
        let r = self.value(v, hint)?;
        self.store(place, ty, r);
        Ok(())
    }
    /// The register for a result, after those above `next` have served.
    fn out(&mut self, next: u32, hint: Option<Reg>) -> R<Reg> {
        self.f.next = next;
        match hint {
            Some(r) => Ok(r),
            None => self.reg(),
        }
    }

    // ---- Conversions ----

    /// The type a value has when it is used: arrays and functions become pointers.
    pub fn decayed(&mut self, v: &Val, at: Pos) -> R<Ty> {
        match &v.k {
            K::Funcs(set) => {
                let f = &self.funcs[set[0]];
                let (ret, params) = (f.ret, f.params.clone());
                let f = self.t.of(Kind::Func(ret, params));
                return Ok(self.t.ptr(f));
            }
            K::Method(..) => return fail(at, "This names a function without calling it. Parentheses () are missing."),
            _ => {}
        }
        Ok(match self.t.array(v.ty) {
            Some((e, _)) => self.t.ptr(e),
            None => v.ty,
        })
    }
    pub fn simple(&mut self, v: Val, at: Pos) -> R<Val> {
        let ty = self.decayed(&v, at)?;
        if let K::Funcs(set) = &v.k {
            if set.len() > 1 {
                return fail(at, "This name stands for several functions, and it is not clear which one is meant.");
            }
            return self.function_pointer(set[0], at);
        }
        if let (Some(_), Some(p)) = (self.t.array(v.ty), v.place()) {
            let k = match p {
                Place::Global(a) => K::Const(u64::from(a)),
                Place::Nowhere => return quiet(at),
                p => K::Reg(self.address(p, None)),
            };
            return Ok(Val { ty, k });
        }
        Ok(v)
    }
    fn function_pointer(&mut self, id: usize, at: Pos) -> R<Val> {
        let f = &self.funcs[id];
        if f.native.is_some() {
            return fail(at, format!("A pointer to '{}' is not available in the browser demo. Write a function that calls it.", f.name));
        }
        let (ret, params) = (f.ret, f.params.clone());
        self.want(id);
        self.wanted.push((id, at));
        let f = self.t.of(Kind::Func(ret, params));
        Ok(Val { ty: self.t.ptr(f), k: K::Const(u64::from(FUNCTIONS) + id as u64) })
    }

    /// The steps between two kinds of number.
    fn steps(&self, from: Ty, to: Ty) -> [Option<Conv>; 2] {
        let under = |t: Ty| if let Kind::Enum(e) = self.t.kind(t) { self.t.enums[*e as usize].under } else { t.plain() };
        let (a, b) = (under(from), under(to));
        if a == b {
            return [None; 2];
        }
        let small = |t: Ty| match t {
            Ty::CHAR | Ty::UCHAR => Some(Conv::U8),
            Ty::SCHAR => Some(Conv::S8),
            Ty::SHORT => Some(Conv::S16),
            Ty::USHORT => Some(Conv::U16),
            _ => None,
        };
        let (x, y) = (self.t.num(a), self.t.num(b));
        match (x, y) {
            (Num::F32, _) if b == Ty::BOOL => [Some(Conv::IsF), None],
            (Num::F64, _) if b == Ty::BOOL => [Some(Conv::IsD), None],
            _ if b == Ty::BOOL => [Some(Conv::Is), None],
            (Num::F32, Num::F64) => [Some(Conv::FtoD), None],
            (Num::F64, Num::F32) => [Some(Conv::DtoF), None],
            (Num::F32, Num::S32) => [Some(Conv::FtoS), small(b)],
            (Num::F32, Num::U32) => [Some(Conv::FtoU), None],
            (Num::F32, Num::S64) => [Some(Conv::FtoL), None],
            (Num::F32, Num::U64) => [Some(Conv::FtoUL), None],
            (Num::F64, Num::S32) => [Some(Conv::DtoS), small(b)],
            (Num::F64, Num::U32) => [Some(Conv::DtoU), None],
            (Num::F64, Num::S64) => [Some(Conv::DtoL), None],
            (Num::F64, Num::U64) => [Some(Conv::DtoUL), None],
            (Num::U64, Num::F32) => [Some(Conv::UtoF), None],
            (_, Num::F32) => [Some(Conv::StoF), None],
            (Num::U64, Num::F64) => [Some(Conv::UtoD), None],
            (_, Num::F64) => [Some(Conv::StoD), None],
            (_, Num::S64 | Num::U64) => [None; 2],
            (_, Num::U32) => [if a == Ty::BOOL || matches!(small(a), Some(Conv::U8 | Conv::U16)) || x == Num::U32 { None } else { Some(Conv::U32) }, None],
            (_, Num::S32) => match small(b) {
                Some(c) => [if a == Ty::BOOL { None } else { Some(c) }, None],
                None => [if x == Num::S32 { None } else { Some(Conv::S32) }, None],
            },
        }
    }
    /// A number as another type, whatever gets lost.
    fn cast_number(&mut self, v: Val, to: Ty, hint: Option<Reg>) -> R<Val> {
        let steps = self.steps(v.ty, to);
        let mut k = v.k;
        for c in steps.into_iter().flatten() {
            k = match k {
                K::Const(x) => K::Const(conv(c, x)),
                k => {
                    let next = self.f.next;
                    let a = self.value(&Val { ty: v.ty, k }, None)?;
                    // Its register is free after this, unless it was there before.
                    let d = self.out(next, hint)?;
                    self.emit(Op::Conv(c, d, a));
                    K::Reg(d)
                }
            };
        }
        if let K::At(p) = k
            && v.ty.plain() != to.plain()
        {
            // The place has the size of the old type.
            let r = self.value(&Val { ty: v.ty, k: K::At(p) }, hint)?;
            k = K::Reg(r);
        }
        Ok(Val { ty: to.plain(), k })
    }

    /// How well a value fits a type without a cast: 0 is exactly, more is worse.
    fn fit(&mut self, v: &Val, to: Ty) -> Option<u8> {
        if let Kind::Ref(t) = self.t.kind(to) {
            let t = *t;
            let same = v.ty.plain() == t.plain() || matches!((self.t.class(v.ty), self.t.class(t)), (Some(a), Some(b)) if self.t.derives(a, b));
            if !t.is_const() {
                return (same && matches!(v.k, K::At(_)) && !v.ty.is_const()).then_some(0);
            }
            return if same { Some((matches!(v.k, K::At(_)) && !v.ty.is_const()) as u8) } else { self.fit(v, t.plain()) };
        }
        if let Some(c) = self.t.class(to) {
            if let Some(from) = self.t.class(v.ty) {
                return self.t.derives(from, c).then_some((from != c) as u8 * 3);
            }
            let makers = self.classes[c as usize].makers.clone();
            let ok = |g: &mut Self, m: &usize| {
                let f = &g.funcs[*m];
                let (first, rest) = (f.params.first().copied(), f.defaults.iter().skip(1).all(Option::is_some));
                !f.explicit && rest && first.is_some_and(|p| g.t.class(g.t.target(p)).is_none() && g.fit(v, p).is_some())
            };
            return makers.iter().any(|m| ok(self, m)).then_some(6);
        }
        if let Some(c) = self.t.class(v.ty) {
            // `if (Serial)`
            let set = self.methods(c, "operator cast");
            return set.iter().any(|f| self.funcs[*f].ret.plain() == to.plain() || self.t.is_number(to) && self.t.is_number(self.funcs[*f].ret)).then_some(6);
        }
        let mut function = None;
        let from = match &v.k {
            K::Funcs(set) => {
                for f in set.clone() {
                    let f = &self.funcs[f];
                    let (ret, params) = (f.ret, f.params.clone());
                    let t = self.t.of(Kind::Func(ret, params));
                    let p = self.t.ptr(t);
                    if p == to.plain() {
                        return Some(0);
                    }
                    function = Some(p);
                }
                function?
            }
            K::Method(..) | K::Void => return None,
            _ => self.decayed(v, Pos::default()).ok()?,
        };
        let (from, to) = (from.plain(), to.plain());
        if from == to {
            return Some(0);
        }
        let literal = matches!(&v.k, K::Const(0)) && self.t.is_whole(from);
        if self.t.is_number(to) || to == Ty::BOOL {
            if self.t.pointee(from).is_some() || from == Ty::NULL {
                return (to == Ty::BOOL).then_some(4);
            }
            if matches!(self.t.kind(to), Kind::Enum(_)) || !self.t.is_number(from) {
                return None;
            }
            let promoted = self.promoted(from);
            return Some(if promoted == to || from == Ty::FLOAT && to == Ty::DOUBLE { 2 } else { 3 });
        }
        if let Some(b) = self.t.pointee(to) {
            if from == Ty::NULL || literal {
                return Some(3);
            }
            let a = self.t.pointee(from)?;
            // Texts in the source are constant, but old code passes them as `char *`.
            let text = matches!(&v.k, K::At(Place::Global(p)) if self.texts.values().any(|t| t == p));
            if a.is_const() && !b.is_const() && !(text && b == Ty::CHAR) {
                return None;
            }
            if a.plain() == b.plain() {
                return Some(1);
            }
            let up = matches!((self.t.class(a), self.t.class(b)), (Some(a), Some(b)) if self.t.derives(a, b));
            return (up || b.plain() == Ty::VOID && !matches!(self.t.kind(a), Kind::Func(..))).then_some(3);
        }
        None
    }

    fn describe(&mut self, v: &Val) -> String {
        match &v.k {
            K::Funcs(set) => self.signature(set[0]),
            K::Method(_, _, set, _) => self.signature(set[0]),
            _ => {
                let t = self.t.array(v.ty).map(|a| a.0);
                let t = t.map(|e| self.t.ptr(e)).unwrap_or(v.ty.plain());
                self.t.name(t)
            }
        }
    }

    /// Converts a value to a scalar type as C++ does by itself.
    pub fn convert(&mut self, v: Val, to: Ty, hint: Option<Reg>, why: &str, at: Pos) -> R<Val> {
        if self.fit(&v, to).is_none() {
            let (from, to_name) = (self.describe(&v), self.t.name(to.plain()));
            let invalid = self.t.pointee(to).is_some() && !matches!(self.t.kind(v.ty), Kind::Class(_)) || matches!(self.t.kind(to), Kind::Enum(_));
            let hint = match (self.t.class(v.ty), self.t.pointee(to)) {
                (Some(c), Some(p)) if p.plain() == Ty::CHAR && &*self.t.classes[c as usize].name == "String" => " Use .c_str().",
                (Some(c), None) if self.t.is_number(to) && &*self.t.classes[c as usize].name == "String" => " Use .toInt() or .toFloat().",
                _ => "",
            };
            return fail(at, if from == "void" {
                "void value not ignored as it ought to be".to_string()
            } else if invalid {
                format!("invalid conversion from '{from}' to '{to_name}' in {why}.{hint}")
            } else {
                format!("cannot convert '{from}' to '{to_name}' in {why}.{hint}")
            });
        }
        if let Some(c) = self.t.class(v.ty) {
            let set = self.methods(c, "operator cast");
            let exact = set.iter().find(|f| self.funcs[**f].ret.plain() == to.plain());
            let id = *exact.or(set.first()).unwrap_or(&0);
            let place = v.place().unwrap_or(Place::Nowhere);
            let got = self.call_id(id, Some((place, v.ty, true)), Vec::new(), None, at)?;
            return self.cast_number(got, to, hint);
        }
        if let K::Funcs(set) = &v.k {
            for f in set.clone() {
                let single = Val { ty: Ty::VOID, k: K::Funcs(vec![f]) };
                if self.fit(&single, to) == Some(0) {
                    return self.function_pointer(f, at);
                }
            }
        }
        let v = self.simple(v, at)?;
        if self.t.pointee(to).is_some() {
            return Ok(Val { ty: to.plain(), ..v });
        }
        self.cast_number(v, to, hint)
    }
    /// The same for an expression that has not been compiled yet.
    pub fn convert_expr(&mut self, e: &Expr, to: Ty, hint: Option<Reg>, why: &str) -> R<Val> {
        if let Ex::List(items) = &e.k {
            return match &items[..] {
                [] => Ok(Val { ty: to.plain(), k: K::Const(0) }),
                [(None, e)] if !matches!(e.k, Ex::List(_)) => self.convert_expr(e, to, hint, why),
                _ => fail(e.at, format!("scalar object of type '{}' requires one element in initializer", self.t.name(to))),
            };
        }
        let v = self.expr_to(e, hint, None)?;
        self.f.pos = e.at;
        self.convert(v, to, hint, why, e.at)
    }

    /// True or false, for a condition. The register may hold any number.
    pub fn truth(&mut self, v: &Val, at: Pos) -> R<Val> {
        self.convert(v.clone(), Ty::BOOL, None, "condition", at)
    }

    /// Jumps if a value is true or not.
    pub fn jump(&mut self, v: &Val, on: bool) -> R<Vec<usize>> {
        let at = self.f.pos;
        let direct = self.t.is_whole(v.ty) || self.t.pointee(v.ty).is_some() || self.t.loose_enum(v.ty);
        let v = if direct { v.clone() } else { self.truth(v, at)? };
        if let K::Const(c) = v.k {
            return Ok(if (c != 0) == on { vec![self.emit(Op::Jump { to: 0 })] } else { Vec::new() });
        }
        let a = self.value(&v, None)?;
        Ok(vec![self.emit(if on { Op::IfTrue { a, to: 0 } } else { Op::IfFalse { a, to: 0 } })])
    }

    /// Jumps if an expression is true or not, without making a number of it first.
    pub fn jump_if(&mut self, e: &Expr, on: bool) -> R<Vec<usize>> {
        self.f.pos = e.at;
        let next = self.f.next;
        let r = match &e.k {
            Ex::Unary('!', a) => return self.jump_if(a, !on),
            Ex::Binary(op @ (Bin::AndAnd | Bin::OrOr), a, b) => {
                // The result that is certain after the first half.
                let short = *op == Bin::OrOr;
                let mut first = self.jump_if(a, short)?;
                self.f.maybe += 1;
                let second = self.jump_if(b, on);
                self.f.maybe -= 1;
                let mut second = second?;
                if on == short {
                    first.append(&mut second);
                    return Ok(first);
                }
                self.land(&first);
                return Ok(second);
            }
            Ex::Binary(op, a, b) if op.compares() => {
                let (x, y) = self.operands(a, b)?;
                self.f.pos = e.at;
                self.compare_jump(*op, x, y, on, e.at)?
            }
            _ => {
                let v = self.expr(e)?;
                self.f.pos = e.at;
                self.jump(&v, on)?
            }
        };
        self.f.next = next;
        Ok(r)
    }
    fn compare_jump(&mut self, op: Bin, x: Val, y: Val, on: bool, at: Pos) -> R<Vec<usize>> {
        let whole = |g: &Self, v: &Val| g.t.is_whole(v.ty) || g.t.loose_enum(v.ty);
        if !whole(self, &x) || !whole(self, &y) || matches!((&x.k, &y.k), (K::Const(_), K::Const(_))) {
            let v = self.binary(op, x, y, None, None, at)?;
            return self.jump(&v, on);
        }
        let t = self.common(x.ty, y.ty);
        let (x, y) = (self.cast_number(x, t, None)?, self.cast_number(y, t, None)?);
        // The opposite for a jump on false.
        let op = if on {
            op
        } else {
            match op {
                Bin::Eq => Bin::Ne,
                Bin::Ne => Bin::Eq,
                Bin::Lt => Bin::Ge,
                Bin::Ge => Bin::Lt,
                Bin::Gt => Bin::Le,
                _ => Bin::Gt,
            }
        };
        if self.t.num(t) == Num::U64 && !matches!(op, Bin::Eq | Bin::Ne) {
            let v = self.binary(op, x, y, None, None, at)?;
            return self.jump(&v, true);
        }
        let small = if let K::Const(c) = y.k { i32::try_from(c as i64).ok() } else { None };
        let a = self.value(&x, None)?;
        let jump = match (op, small) {
            (Bin::Eq, Some(v)) => Op::IfEqI { a, v, to: 0 },
            (Bin::Ne, Some(v)) => Op::IfNeI { a, v, to: 0 },
            (Bin::Lt, Some(v)) => Op::IfLtI { a, v, to: 0 },
            (Bin::Ge, Some(v)) => Op::IfGeI { a, v, to: 0 },
            (Bin::Gt, Some(v)) if v < i32::MAX => Op::IfGeI { a, v: v + 1, to: 0 },
            (Bin::Le, Some(v)) if v < i32::MAX => Op::IfLtI { a, v: v + 1, to: 0 },
            _ => {
                let b = self.value(&y, None)?;
                match op {
                    Bin::Eq => Op::IfEq { a, b, to: 0 },
                    Bin::Ne => Op::IfNe { a, b, to: 0 },
                    Bin::Lt => Op::IfLt { a, b, to: 0 },
                    Bin::Le => Op::IfLe { a, b, to: 0 },
                    Bin::Gt => Op::IfLt { a: b, b: a, to: 0 },
                    _ => Op::IfLe { a: b, b: a, to: 0 },
                }
            }
        };
        Ok(vec![self.emit(jump)])
    }

    // ---- Arithmetic ----

    fn promoted(&self, t: Ty) -> Ty {
        let t = if let Kind::Enum(e) = self.t.kind(t) { self.t.enums[*e as usize].under } else { t.plain() };
        match t {
            Ty::BOOL | Ty::CHAR | Ty::SCHAR | Ty::UCHAR | Ty::SHORT | Ty::USHORT => Ty::INT,
            t => t,
        }
    }
    /// The type two numbers are calculated in.
    fn common(&self, a: Ty, b: Ty) -> Ty {
        let (a, b) = (self.promoted(a), self.promoted(b));
        for t in [Ty::DOUBLE, Ty::FLOAT, Ty::ULLONG, Ty::LLONG, Ty::ULONG] {
            if a == t || b == t {
                return t;
            }
        }
        match (a, b) {
            _ if a == b => a,
            // Both have 32 bits, so the one without a sign wins.
            (Ty::LONG, Ty::UINT) | (Ty::UINT, Ty::LONG) => Ty::ULONG,
            (Ty::LONG, _) | (_, Ty::LONG) => Ty::LONG,
            _ => Ty::UINT,
        }
    }

    /// Both sides of an operator. The first keeps its value if the second changes it.
    fn operands(&mut self, a: &Expr, b: &Expr) -> R<(Val, Val)> {
        let mut x = self.expr(a)?;
        if let K::At(p) = x.k
            && self.t.is_scalar(x.ty) && x.ty != Ty::VOID
        {
            let (assigns, calls) = changes(b);
            if assigns || calls && !matches!(p, Place::Reg(_)) {
                let r = self.reg()?;
                self.value_in(&x, r)?;
                x.k = K::Reg(r);
            }
        }
        let y = self.expr(b)?;
        Ok((x, y))
    }

    fn wrong_operands<T>(&mut self, op: &str, a: &Val, b: &Val, at: Pos) -> R<T> {
        let (x, y) = (self.describe(a), self.describe(b));
        if self.t.pointee(a.ty).or(self.t.array(a.ty).map(|a| a.0)).is_some_and(|t| t.plain() == Ty::CHAR) && op == "+" {
            return fail(at, format!("invalid operands of types '{x}' and '{y}' to binary 'operator+'. Make one of them a String: String(\"...\")."));
        }
        fail(at, format!("no match for 'operator{op}' (operand types are '{x}' and '{y}')"))
    }

    /// The type of number that Serial and other objects turn into where one is needed.
    fn number_inside(&mut self, v: &Val) -> Option<Ty> {
        let c = self.t.class(v.ty)?;
        self.methods(c, "operator cast").iter().map(|f| self.funcs[*f].ret.plain()).find(|t| self.t.is_number(*t) || *t == Ty::BOOL)
    }

    fn binary(&mut self, op: Bin, a: Val, b: Val, hint: Option<Reg>, dest: Dest, at: Pos) -> R<Val> {
        if self.t.class(a.ty).is_some() || self.t.class(b.ty).is_some() {
            let name = format!("operator{}", op.sign());
            let mut set = self.t.class(a.ty).map_or(Vec::new(), |c| self.methods(c, &name));
            if !set.is_empty() && (self.pick(&set, Some(a.ty), std::slice::from_ref(&b)).is_ok()) {
                let place = a.place().unwrap_or(Place::Nowhere);
                return self.call_set(&set, Some((place, a.ty, true)), vec![Arg::V(b)], dest, at, &name);
            }
            set.clear();
            if let Some(Sym::Funcs(list)) = self.globals.get(&*name) {
                set.clone_from(list);
            }
            let both = [a.clone(), b.clone()];
            if !set.is_empty() && self.pick(&set, None, &both).is_ok() {
                return self.call_set(&set, None, vec![Arg::V(a), Arg::V(b)], dest, at, &name);
            }
            let (x, y) = (self.number_inside(&a), self.number_inside(&b));
            let plain = |g: &Self, v: &Val, n: Option<Ty>| n.is_some() || g.t.class(v.ty).is_none();
            if (x.is_some() || y.is_some()) && plain(self, &a, x) && plain(self, &b, y) {
                let a = if let Some(t) = x { self.convert(a, t, None, "expression", at)? } else { a };
                let b = if let Some(t) = y { self.convert(b, t, None, "expression", at)? } else { b };
                return self.binary(op, a, b, hint, dest, at);
            }
            return self.wrong_operands(op.sign(), &a, &b, at);
        }
        let next = self.f.next;
        let (a, b) = (self.simple(a, at)?, self.simple(b, at)?);
        if matches!(a.k, K::Void) || matches!(b.k, K::Void) {
            return fail(at, "void value not ignored as it ought to be");
        }
        let (pa, pb) = (self.t.pointee(a.ty), self.t.pointee(b.ty));
        let null = |g: &Self, v: &Val| v.ty == Ty::NULL || matches!(v.k, K::Const(0)) && g.t.is_whole(v.ty);
        if pa.is_some() || pb.is_some() || a.ty == Ty::NULL || b.ty == Ty::NULL {
            let element = |g: &mut Self, t: Ty| {
                g.complete(t, at)?;
                Ok(g.t.size(t))
            };
            return match (op, pa, pb) {
                (Bin::Add | Bin::Sub, Some(t), None) if self.t.is_whole(b.ty) || self.t.loose_enum(b.ty) => {
                    let size = element(self, t)?;
                    self.move_pointer(a, b, size, op == Bin::Sub, hint, next)
                }
                (Bin::Add, None, Some(t)) if self.t.is_whole(a.ty) => {
                    let size = element(self, t)?;
                    self.move_pointer(b, a, size, false, hint, next)
                }
                (Bin::Sub, Some(t), Some(u)) if t.plain() == u.plain() => {
                    let size = element(self, t)?;
                    let v = self.calc(Calc::SubS, Ty::INT, a, b, hint, next)?;
                    let size = Val { ty: Ty::INT, k: K::Const(u64::from(size)) };
                    self.calc(Calc::DivS, Ty::INT, v, size, hint, next)
                }
                (op, ..) if op.compares() => {
                    let fits = pa == pb || null(self, &a) || null(self, &b) || match (pa, pb) {
                        (Some(t), Some(u)) => t.plain() == u.plain() || t.plain() == Ty::VOID || u.plain() == Ty::VOID || self.fit(&a, b.ty).is_some() || self.fit(&b, a.ty).is_some(),
                        _ => false,
                    };
                    if !fits {
                        let (x, y) = (self.describe(&a), self.describe(&b));
                        return fail(at, format!("comparison between pointer and integer ('{x}' and '{y}')"));
                    }
                    let (a, b) = (Val { ty: Ty::UINT, ..a }, Val { ty: Ty::UINT, ..b });
                    self.binary(op, a, b, hint, None, at)
                }
                _ => self.wrong_operands(op.sign(), &a, &b, at),
            };
        }
        if !self.t.is_number(a.ty) || !self.t.is_number(b.ty) {
            let same = a.ty.plain() == b.ty.plain() && matches!(self.t.kind(a.ty), Kind::Enum(_));
            if !(same && op.compares()) {
                return self.wrong_operands(op.sign(), &a, &b, at);
            }
        }
        let shift = matches!(op, Bin::Shl | Bin::Shr);
        let t = if shift { self.promoted(a.ty) } else { self.common(a.ty, b.ty) };
        let n = self.t.num(t);
        if matches!(n, Num::F32 | Num::F64) && matches!(op, Bin::Rem | Bin::And | Bin::Or | Bin::Xor) || shift && (self.t.is_float(a.ty) || self.t.is_float(b.ty)) {
            let (x, y) = (self.describe(&a), self.describe(&b));
            let hint = if op == Bin::Rem { " Use fmod()." } else { "" };
            return fail(at, format!("invalid operands of types '{x}' and '{y}' to binary 'operator{}'.{hint}", op.sign()));
        }
        let a = self.cast_number(a, t, None)?;
        let b = if shift { let p = self.promoted(b.ty); self.cast_number(b, p, None)? } else { self.cast_number(b, t, None)? };
        // Greater is less with the sides swapped.
        let (op, a, b) = match op {
            Bin::Gt => (Bin::Lt, b, a),
            Bin::Ge => (Bin::Le, b, a),
            _ => (op, a, b),
        };
        use Calc::*;
        let [s, u, l, ul, f, d] = match op {
            Bin::Add => [AddS, AddU, AddL, AddL, AddF, AddD],
            Bin::Sub => [SubS, SubU, SubL, SubL, SubF, SubD],
            Bin::Mul => [MulS, MulU, MulL, MulL, MulF, MulD],
            Bin::Div => [DivS, DivU, DivL, DivU, DivF, DivD],
            Bin::Rem => [Rem, RemU, Rem, RemU, Rem, Rem],
            Bin::And | Bin::AndAnd => [And; 6],
            Bin::Or | Bin::OrOr => [Or; 6],
            Bin::Xor => [Xor; 6],
            Bin::Shl => [ShlS, ShlU, ShlL, ShlL, ShlL, ShlL],
            Bin::Shr => [ShrS, ShrU, ShrL, ShrUL, ShrL, ShrL],
            Bin::Eq => [Eq, Eq, Eq, Eq, EqF, EqD],
            Bin::Ne => [Ne, Ne, Ne, Ne, NeF, NeD],
            Bin::Lt | Bin::Gt => [Lt, Lt, Lt, LtU, LtF, LtD],
            Bin::Le | Bin::Ge => [Le, Le, Le, LeU, LeF, LeD],
        };
        let c = match n {
            Num::S32 => s,
            Num::U32 => u,
            Num::S64 => l,
            Num::U64 => ul,
            Num::F32 => f,
            Num::F64 => d,
        };
        self.calc(c, if op.compares() { Ty::BOOL } else { t }, a, b, hint, next)
    }

    /// One operation on two numbers of the same kind.
    fn calc(&mut self, op: Calc, ty: Ty, a: Val, b: Val, hint: Option<Reg>, next: u32) -> R<Val> {
        let divides = matches!(op, Calc::DivS | Calc::DivL | Calc::DivU | Calc::Rem | Calc::RemU);
        if let (K::Const(x), K::Const(y)) = (&a.k, &b.k)
            && !(divides && *y == 0)
        {
            return Ok(Val { ty, k: K::Const(calc(op, *x, *y)) });
        }
        let added = match (op, &b.k) {
            (Calc::AddS, K::Const(c)) => Some(*c as i32),
            (Calc::SubS, K::Const(c)) => Some((*c as i32).wrapping_neg()),
            _ => None,
        };
        let x = self.value(&a, None)?;
        if let Some(v) = added {
            let d = self.out(next, hint)?;
            self.emit(Op::AddI { d, a: x, v });
            return Ok(Val { ty, k: K::Reg(d) });
        }
        let y = self.value(&b, None)?;
        if divides && !matches!(b.k, K::Const(c) if c != 0) {
            self.emit(Op::Divisor { a: y });
        }
        let d = self.out(next, hint)?;
        self.emit(Op::Calc(op, d, x, y));
        Ok(Val { ty, k: K::Reg(d) })
    }

    fn move_pointer(&mut self, p: Val, by: Val, size: u32, back: bool, hint: Option<Reg>, next: u32) -> R<Val> {
        let ty = p.ty.plain();
        if let K::Const(c) = by.k {
            let c = (c as i32).wrapping_mul(size as i32);
            let c = if back { c.wrapping_neg() } else { c };
            if let K::Const(a) = p.k {
                return Ok(Val { ty, k: K::Const(u64::from((a as u32).wrapping_add(c as u32))) });
            }
            let a = self.value(&p, None)?;
            let d = self.out(next, hint)?;
            self.emit(Op::AddI { d, a, v: c });
            return Ok(Val { ty, k: K::Reg(d) });
        }
        let a = self.value(&p, None)?;
        let mut i = self.value(&by, None)?;
        if back {
            let (zero, d) = (self.reg()?, self.reg()?);
            self.number(0, zero);
            self.emit(Op::Calc(Calc::SubL, d, zero, i));
            i = d;
        }
        let d = self.out(next, hint)?;
        self.emit(Op::Shift { d, p: a, i, size });
        Ok(Val { ty, k: K::Reg(d) })
    }

    // ---- Expressions ----

    pub fn expr(&mut self, e: &Expr) -> R<Val> {
        self.expr_to(e, None, None)
    }

    /// `hint` is a good register for a scalar, `dest` a good place for an object. Neither
    /// has to be used, and nothing is written there before all of `e` is known.
    fn expr_to(&mut self, e: &Expr, hint: Option<Reg>, dest: Dest) -> R<Val> {
        if self.deep > DEEPEST {
            return fail(e.at, "This is nested too deeply, or needs itself.");
        }
        self.deep += 1;
        let r = self.expr_at(e, hint, dest);
        self.deep -= 1;
        r
    }
    fn expr_at(&mut self, e: &Expr, hint: Option<Reg>, dest: Dest) -> R<Val> {
        self.f.pos = e.at;
        let at = e.at;
        self.looked += 1;
        if self.looked > MOST_LOOKS {
            return if self.looked == MOST_LOOKS + 1 { fail(at, format!("This sketch is too large for the browser demo. {NOT_HERE}")) } else { quiet(at) };
        }
        Ok(match &e.k {
            Ex::Num(t, v) => Val { ty: *t, k: K::Const(*v) },
            Ex::Text(t) => {
                let p = self.text(t, at)?;
                let ty = self.t.of(Kind::Array(Ty::CHAR.steady(), t.len() as u32 + 1));
                Val { ty, k: K::At(Place::Global(p)) }
            }
            Ex::This => {
                let Some((r, t)) = self.f.this else { return fail(at, "invalid use of 'this' outside of a function of a class") };
                Val { ty: self.t.ptr(t), k: K::Reg(r) }
            }
            Ex::Name(name) => match self.lookup(name, at)? {
                Some(v) => v,
                None if matches!(&**name, "__func__" | "__FUNCTION__" | "__PRETTY_FUNCTION__") => {
                    let name: Rc<[u8]> = self.f.name.as_ref().map_or("", |n| n.rsplit("::").next().unwrap_or("")).as_bytes().into();
                    let p = self.text(&name, at)?;
                    let ty = self.t.of(Kind::Array(Ty::CHAR.steady(), name.len() as u32 + 1));
                    Val { ty, k: K::At(Place::Global(p)) }
                }
                None => return self.unknown(name, at),
            },
            Ex::Scoped(path) => self.qualified(path, at)?,
            Ex::Unary(op, a) => self.unary(*op, a, hint, dest, at)?,
            Ex::Step { up, after, e: a } => self.step(*up, *after, a, at)?,
            Ex::Binary(op @ (Bin::AndAnd | Bin::OrOr), a, b) => {
                let next = self.f.next;
                // Two constants stay one, for `#define DEBUG (A && B)`.
                let x = self.expr(a)?;
                if let K::Const(c) = x.k
                    && let c = self.truth(&Val { ty: x.ty, k: K::Const(c) }, a.at)?
                    && let K::Const(c) = c.k
                {
                    if (c != 0) == (*op == Bin::OrOr) {
                        self.dry(|g| g.expr(b))?;
                        return Ok(Val { ty: Ty::BOOL, k: K::Const(c) });
                    }
                    let y = self.expr(b)?;
                    return self.convert(y, Ty::BOOL, hint, "condition", b.at);
                }
                let x = self.truth(&x, a.at)?;
                let short = *op == Bin::OrOr;
                let mut jumps = self.jump(&x, short)?;
                self.f.next = next;
                self.f.maybe += 1;
                let rest = self.jump_if(b, short);
                self.f.maybe -= 1;
                jumps.extend(rest?);
                let d = self.out(next, hint)?;
                self.emit(Op::Int { d, v: !short as i32 });
                let over = self.emit(Op::Jump { to: 0 });
                self.land(&jumps);
                self.emit(Op::Int { d, v: short as i32 });
                self.land(&[over]);
                Val { ty: Ty::BOOL, k: K::Reg(d) }
            }
            Ex::Binary(op, a, b) => {
                let (x, y) = self.operands(a, b)?;
                self.f.pos = at;
                self.binary(*op, x, y, hint, dest, at)?
            }
            Ex::Assign(None, a, b) => self.assign(a, b, at)?,
            Ex::Assign(Some(op), a, b) => self.assign_op(*op, a, b, at)?,
            Ex::Cond(c, a, b) => self.choice(c, a, b, hint, dest, at)?,
            Ex::Comma(a, b) => {
                let next = self.f.next;
                self.expr(a)?;
                self.f.next = next;
                self.expr_to(b, hint, dest)?
            }
            Ex::Call(f, args) => self.call(f, args, dest, at)?,
            Ex::Index(a, i) => self.index(a, i, at)?,
            Ex::Member(a, name, arrow) => {
                let (place, ty) = self.object(a, name, *arrow, at)?;
                let c = self.t.class(ty).unwrap_or(0);
                match self.member(Some(place), c, ty.is_const(), name, at)? {
                    Some(v) => v,
                    None => return self.no_member(c, name, at),
                }
            }
            Ex::Cast(t, a, any) => {
                let to = self.ty(t)?;
                self.cast(to, a, *any, hint, at)?
            }
            Ex::Make(t, args) => {
                let ty = self.ty(t)?;
                self.complete(ty, at)?;
                match (self.t.class(ty), &args[..]) {
                    (Some(c), _) => {
                        self.solid(c, at)?;
                        let own = dest.filter(|d| d.0 == c);
                        let place = match own {
                            Some(d) => d.1,
                            None => Place::Frame(self.memory(self.t.size(ty), self.t.align(ty), at)?),
                        };
                        self.start_args(ty.plain(), place, args, at)?;
                        if own.is_none() {
                            self.born(ty.plain(), place)?;
                        }
                        Val { ty, k: K::Temp(place) }
                    }
                    (None, []) => Val { ty, k: if ty == Ty::VOID { K::Void } else { K::Const(0) } },
                    (None, [a]) => self.cast(ty, a, true, hint, at)?,
                    _ => return fail(at, format!("'{}' takes one value here", self.t.name(ty))),
                }
            }
            Ex::List(_) => return fail(at, "A list in braces cannot be used here."),
            Ex::SizeType(t) => {
                let t = self.ty(t)?;
                self.complete(t, at)?;
                Val { ty: Ty::UINT, k: K::Const(u64::from(self.t.size(t))) }
            }
            Ex::SizeOf(a) => {
                let v = self.dry(|g| g.expr(a))?;
                Val { ty: Ty::UINT, k: K::Const(u64::from(self.t.size(v.ty))) }
            }
            Ex::New(t, n, args) => self.new_object(t, n.as_deref(), args, at)?,
            Ex::Delete(a) => self.delete(a, at)?,
            Ex::Lambda(f) => {
                let id = self.lambda(f)?;
                Val { ty: Ty::VOID, k: K::Funcs(vec![id]) }
            }
        })
    }

    fn unary(&mut self, op: char, a: &Expr, hint: Option<Reg>, dest: Dest, at: Pos) -> R<Val> {
        if op == '&' {
            return self.address_of(a, at);
        }
        let next = self.f.next;
        let mut v = self.expr(a)?;
        self.f.pos = at;
        if let Some(c) = self.t.class(v.ty) {
            let name = format!("operator{op}");
            let set = self.methods(c, &name);
            let place = v.place().unwrap_or(Place::Nowhere);
            if !set.is_empty() {
                return self.call_set(&set, Some((place, v.ty, true)), Vec::new(), dest, at, &name);
            }
            if let Some(Sym::Funcs(list)) = self.globals.get(&*name).cloned()
                && self.pick(&list, None, std::slice::from_ref(&v)).is_ok()
            {
                return self.call_set(&list, None, vec![Arg::V(v)], dest, at, &name);
            }
            if matches!(op, '~' | '-' | '+')
                && let Some(t) = self.number_inside(&v)
            {
                v = self.convert(v, t, None, "expression", at)?;
            } else if op != '!' {
                let what = self.describe(&v);
                return fail(at, format!("no match for 'operator{op}' (operand type is '{what}')"));
            }
        }
        if op == '*' {
            if matches!(v.k, K::Funcs(_)) {
                return Ok(v);
            }
            let v = self.simple(v, at)?;
            let Some(t) = self.t.pointee(v.ty) else {
                let what = self.describe(&v);
                return fail(at, format!("invalid type argument of unary '*' (have '{what}')"));
            };
            if t.plain() == Ty::VOID {
                return fail(at, "'void*' is not a pointer-to-object type. Cast it to another pointer first.");
            }
            self.complete(t, at)?;
            if let Kind::Func(..) = self.t.kind(t) {
                return Ok(v);
            }
            if let K::Const(a) = v.k
                && a >= u64::from(LOWEST) && (a as usize + self.t.size(t) as usize) < self.image.len()
            {
                return Ok(Val { ty: t, k: K::At(Place::Global(a as u32)) });
            }
            // A copy, because the pointer may change before this is used: `*p++ = 1`.
            let r = match v.k {
                K::At(Place::Reg(_)) => {
                    let r = self.reg()?;
                    self.value_in(&v, r)?;
                    r
                }
                _ => self.value(&v, None)?,
            };
            return Ok(Val { ty: t, k: K::At(Place::Ptr(r, 0)) });
        }
        if op == '!' {
            let v = self.convert(v, Ty::BOOL, None, "argument of '!'", at)?;
            if let K::Const(c) = v.k {
                return Ok(Val { ty: Ty::BOOL, k: K::Const((c == 0) as u64) });
            }
            let r = self.value(&v, None)?;
            let d = self.out(next, hint)?;
            self.emit(Op::Conv(Conv::Not, d, r));
            return Ok(Val { ty: Ty::BOOL, k: K::Reg(d) });
        }
        if !self.t.is_number(v.ty) || matches!(v.k, K::Funcs(_) | K::Method(..)) || op == '~' && self.t.is_float(v.ty) {
            let what = self.describe(&v);
            return fail(at, format!("wrong type argument to unary '{op}' (have '{what}')"));
        }
        let t = self.promoted(v.ty);
        let v = self.cast_number(v, t, None)?;
        let zero = Val { ty: t, k: K::Const(0) };
        let c = match (op, self.t.num(t)) {
            ('+', _) => return Ok(v),
            ('-', Num::F32) => Conv::MinusF,
            ('-', Num::F64) => Conv::MinusD,
            ('-', _) => return self.binary(Bin::Sub, zero, v, hint, None, at),
            (_, Num::U32) => {
                let all = Val { ty: t, k: K::Const(u64::from(u32::MAX)) };
                return self.calc(Calc::Xor, t, v, all, hint, next);
            }
            _ => Conv::Inverse,
        };
        if let K::Const(x) = v.k {
            return Ok(Val { ty: t, k: K::Const(conv(c, x)) });
        }
        let r = self.value(&v, None)?;
        let d = self.out(next, hint)?;
        self.emit(Op::Conv(c, d, r));
        Ok(Val { ty: t, k: K::Reg(d) })
    }

    fn address_of(&mut self, a: &Expr, at: Pos) -> R<Val> {
        // Where a constant is, not its value.
        if let Ex::Name(n) = &a.k {
            let local = self.f.vars.iter().rev().find(|v| v.name == *n).map(|v| (v.place, v.ty));
            let found = local.or_else(|| match self.globals.get(n) {
                Some(Sym::Var(g)) if g.value.is_some() => Some((Place::Global(g.at), g.ty)),
                _ => None,
            });
            if let Some((p, ty)) = found
                && p != Place::Nowhere && !self.t.is_ref(ty)
            {
                let ty = self.t.ptr(ty);
                return Ok(Val { ty, k: if let Place::Global(a) = p { K::Const(u64::from(a)) } else { K::Reg(self.address(p, None)) } });
            }
        }
        // The end of an array has an address too, so this checks no bounds.
        if let Ex::Index(list, i) = &a.k {
            let list = self.expr(list)?;
            if self.t.class(list.ty).is_none() {
                let i = self.expr(i)?;
                self.f.pos = at;
                return self.binary(Bin::Add, list, i, None, None, at);
            }
        }
        let v = match &a.k {
            Ex::Index(..) => self.dry(|g| g.expr(a)).and_then(|_| self.expr(a))?,
            _ => self.expr(a)?,
        };
        self.f.pos = at;
        match v.k {
            K::At(p) => {
                let ty = self.t.ptr(v.ty);
                Ok(Val { ty, k: if let Place::Global(a) = p { K::Const(u64::from(a)) } else { K::Reg(self.address(p, None)) } })
            }
            K::Funcs(_) => Ok(v),
            K::Method(..) => fail(at, format!("Pointers to functions of a class are not available in the browser demo. {NOT_HERE}")),
            _ => fail(at, "lvalue required as unary '&' operand"),
        }
    }

    pub fn step(&mut self, up: bool, after: bool, a: &Expr, at: Pos) -> R<Val> {
        let v = self.expr(a)?;
        self.f.pos = at;
        let sign = if up { "++" } else { "--" };
        if let Some(c) = self.t.class(v.ty) {
            let name = format!("operator{sign}");
            let set = self.methods(c, &name);
            let place = v.place().unwrap_or(Place::Nowhere);
            let extra = if after { vec![Arg::V(Val { ty: Ty::INT, k: K::Const(0) })] } else { Vec::new() };
            return self.call_set(&set, Some((place, v.ty, true)), extra, None, at, &name);
        }
        let place = self.target(&v, a, if up { "increment" } else { "decrement" }, at)?;
        let ty = v.ty.plain();
        if ty == Ty::BOOL || !self.t.is_number(ty) && self.t.pointee(ty).is_none() || matches!(self.t.kind(ty), Kind::Enum(_)) {
            return fail(at, format!("no match for 'operator{sign}' (operand type is '{}')", self.t.name(ty)));
        }
        let hint = if let Place::Reg(r) = place { Some(r) } else { None };
        let old = self.reg()?;
        if after || hint.is_none() {
            self.value_in(&v, old)?;
        }
        let now = Val { ty, k: if hint.is_some() { K::At(place) } else { K::Reg(old) } };
        let one = Val { ty: Ty::INT, k: K::Const(1) };
        let sum = self.binary(if up { Bin::Add } else { Bin::Sub }, now, one, hint, None, at)?;
        let sum = self.cast_number(sum, ty, hint)?;
        self.put(place, ty, &sum)?;
        Ok(if after { Val { ty, k: K::Reg(old) } } else { Val { ty, k: K::At(place) } })
    }

    /// The place that an assignment writes to.
    fn target(&mut self, v: &Val, e: &Expr, what: &str, at: Pos) -> R<Place> {
        let name = match &e.k {
            Ex::Name(n) => format!("variable '{n}'"),
            Ex::Member(_, n, _) => format!("member '{n}'"),
            _ => "location".into(),
        };
        // A constant that the compiler replaced by its value.
        let constant = match &e.k {
            Ex::Name(n) => self.f.vars.iter().rev().find(|x| x.name == *n).map_or_else(|| matches!(self.globals.get(n), Some(Sym::Var(_))), |x| x.value.is_some()),
            _ => false,
        };
        match v.k {
            K::At(p) if !v.ty.is_const() => {
                if self.t.array(v.ty).is_some() {
                    return fail(at, "invalid array assignment. Copy the elements one by one, or use memcpy().");
                }
                Ok(p)
            }
            K::At(_) => fail(at, format!("{what} of read-only {name}")),
            K::Const(_) if constant => fail(at, format!("{what} of read-only {name}")),
            _ => fail(at, format!("lvalue required as {}", if what == "assignment" { "left operand of assignment".into() } else { format!("{what} operand") })),
        }
    }

    fn assign(&mut self, a: &Expr, b: &Expr, at: Pos) -> R<Val> {
        // As C++17 has it, the right side comes first where that makes a difference.
        let plain = matches!(a.k, Ex::Name(_)) || matches!(b.k, Ex::List(_)) || !changes(a).1 && !changes(b).0;
        let first = if plain {
            None
        } else {
            let v = self.expr(b)?;
            if matches!(v.k, K::At(_)) && self.t.is_scalar(v.ty) {
                let r = self.reg()?;
                self.value_in(&v, r)?;
                Some(Val { ty: v.ty, k: K::Reg(r) })
            } else {
                Some(v)
            }
        };
        let v = self.expr(a)?;
        self.f.pos = at;
        if let Some(c) = self.t.class(v.ty) {
            let place = match v.k {
                K::At(p) | K::Temp(p) => p,
                _ => return quiet(at),
            };
            if v.ty.is_const() {
                return self.target(&v, a, "assignment", at).map(|_| v);
            }
            let set = self.methods(c, "operator=");
            let source = match first {
                Some(s) => s,
                None if matches!(b.k, Ex::List(_)) => {
                    let ty = v.ty.plain();
                    let p = Place::Frame(self.memory(self.t.size(ty), self.t.align(ty), at)?);
                    self.start_with(ty, p, b)?;
                    self.born(ty, p)?;
                    Val { ty, k: K::Temp(p) }
                }
                None => self.expr(b)?,
            };
            self.f.pos = at;
            let fits = !set.is_empty() && self.pick(&set, Some(v.ty), std::slice::from_ref(&source)).is_ok();
            if fits {
                return self.call_set(&set, Some((place, v.ty, true)), vec![Arg::V(source)], None, at, "operator=");
            }
            let t = self.t.of(Kind::Ref(v.ty.steady()));
            if self.fit(&source, t).is_none() {
                return self.wrong_operands("=", &v, &source, at);
            }
            let from = self.bind_value(t, source, at)?;
            self.assign_object(v.ty.plain(), place, from, at)?;
            return Ok(v);
        }
        let place = self.target(&v, a, "assignment", at)?;
        let hint = if let Place::Reg(r) = place { Some(r) } else { None };
        let ty = v.ty.plain();
        let got = match first {
            Some(s) => self.convert(s, ty, hint, "assignment", at)?,
            None => self.convert_expr(b, ty, hint, "assignment")?,
        };
        self.f.pos = at;
        let r = self.value(&got, hint)?;
        self.store(place, ty, r);
        // Usually nobody needs this, and reading it again costs only them.
        Ok(Val { ty, k: if matches!(place, Place::Reg(_)) || self.t.size(ty) < 4 { K::At(place) } else { K::At(place) } })
    }

    fn assign_op(&mut self, op: Bin, a: &Expr, b: &Expr, at: Pos) -> R<Val> {
        let v = self.expr(a)?;
        if let Some(c) = self.t.class(v.ty) {
            let place = v.place().unwrap_or(Place::Nowhere);
            let name = format!("operator{}=", op.sign());
            let set = self.methods(c, &name);
            if v.ty.is_const() {
                return self.target(&v, a, "assignment", at).map(|_| v);
            }
            let source = self.expr(b)?;
            self.f.pos = at;
            if set.is_empty() || self.pick(&set, Some(v.ty), std::slice::from_ref(&source)).is_err() {
                return self.wrong_operands(&name["operator".len()..], &v, &source, at);
            }
            return self.call_set(&set, Some((place, v.ty, true)), vec![Arg::V(source)], None, at, &name);
        }
        let place = self.target(&v, a, "assignment", at)?;
        let ty = v.ty.plain();
        let source = self.expr(b)?;
        self.f.pos = at;
        let hint = if let Place::Reg(r) = place { Some(r) } else { None };
        // Only if the calculation is done in the type of the variable.
        let same = self.t.is_number(source.ty) && self.t.is_number(ty) && self.common(ty, source.ty) == ty;
        let sum = self.binary(op, Val { ty, k: K::At(place) }, source, hint.filter(|_| same), None, at)?;
        if self.t.pointee(sum.ty) != self.t.pointee(ty) || matches!(self.t.kind(ty), Kind::Enum(_)) {
            let (x, y) = (self.t.name(sum.ty), self.t.name(ty));
            return fail(at, format!("invalid conversion from '{x}' to '{y}' in assignment"));
        }
        let sum = self.cast_number(sum, ty, hint)?;
        let r = self.value(&sum, hint)?;
        self.store(place, ty, r);
        Ok(Val { ty, k: K::At(place) })
    }

    /// What one side of `?:` is, without any code for it.
    fn side(&mut self, e: &Expr) -> R<Val> {
        let key = (std::ptr::from_ref(e), e.at);
        if let Some(v) = self.sides.get(&key) {
            return Ok(v.clone());
        }
        let v = self.dry(|g| g.expr(e))?;
        self.sides.insert(key, v.clone());
        Ok(v)
    }
    fn choice(&mut self, c: &Expr, a: &Expr, b: &Expr, hint: Option<Reg>, dest: Dest, at: Pos) -> R<Val> {
        let (x, y) = (self.side(a)?, self.side(b)?);
        // A known condition, as in macros, leaves one side.
        let known = self.dry(|g| {
            let v = g.expr(c)?;
            g.truth(&v, c.at)
        })?;
        let (kx, ky) = (self.t.class(x.ty), self.t.class(y.ty));
        let lvalues = matches!((&x.k, &y.k), (K::At(_), K::At(_))) && x.ty == y.ty;
        let void = matches!((&x.k, &y.k), (K::Void, _) | (_, K::Void));
        let ty = if void {
            Ty::VOID
        } else if kx.is_some() || ky.is_some() {
            // `ok ? "yes" : String(x)` is a String.
            let t = if kx.is_some() { x.ty.plain() } else { y.ty.plain() };
            let other = if kx.is_some() { &y } else { &x };
            if self.fit(other, t).is_none() {
                let (p, q) = (self.describe(&x), self.describe(&y));
                return fail(at, format!("operands to '?:' have different types '{p}' and '{q}'"));
            }
            t
        } else {
            let (p, q) = (self.decayed(&x, a.at)?.plain(), self.decayed(&y, b.at)?.plain());
            if p == q {
                p
            } else if self.t.is_number(p) && self.t.is_number(q) {
                self.common(p, q)
            } else if self.t.pointee(p).is_some() && self.fit(&y, p).is_some() {
                p
            } else if self.t.pointee(q).is_some() && self.fit(&x, q).is_some() {
                q
            } else {
                let (p, q) = (self.describe(&x), self.describe(&y));
                return fail(at, format!("operands to '?:' have different types '{p}' and '{q}'"));
            }
        };
        if let K::Const(v) = known.k {
            let v = self.expr_to(if v != 0 { a } else { b }, hint, dest)?;
            if ty == Ty::VOID || self.t.class(ty).is_some() && self.t.class(v.ty).is_some() {
                return Ok(v);
            }
            if self.t.class(ty).is_none() {
                return self.convert(v, ty, hint, "'?:'", at);
            }
        }
        let next = self.f.next;
        let class = self.t.class(ty);
        let place = match class {
            Some(k) => Some(match dest {
                Some((d, p)) if d == k => p,
                _ => Place::Frame(self.memory(self.t.size(ty), self.t.align(ty), at)?),
            }),
            None => None,
        };
        // Both sides are in memory: the result is one of the two.
        let either = lvalues && class.is_none() && !matches!((&x.k, &y.k), (K::At(Place::Reg(_)), _) | (_, K::At(Place::Reg(_)))) && self.t.array(x.ty).is_none();
        let r = if ty == Ty::VOID || class.is_some() { 0 } else { self.reg()? };
        let no = self.jump_if(c, false)?;
        self.f.maybe += 1;
        let mut ends = Vec::new();
        for (i, side) in [a, b].into_iter().enumerate() {
            let inner = self.f.next;
            let result = (|| {
                if let Some(p) = place {
                    self.start_with(ty, p, side)?;
                } else if ty == Ty::VOID {
                    self.expr(side)?;
                } else if either {
                    let v = self.expr(side)?;
                    let a = self.address(v.place().unwrap_or(Place::Nowhere), Some(r));
                    if a != r {
                        self.emit(Op::Move { d: r, a });
                    }
                } else {
                    let v = self.expr_to(side, Some(r), None)?;
                    let v = self.convert(v, ty, Some(r), "'?:'", side.at)?;
                    self.value_in(&v, r)?;
                }
                Ok(())
            })();
            if result.is_err() {
                self.f.maybe -= 1;
                result?;
            }
            self.f.next = inner;
            if i == 0 {
                ends.push(self.emit(Op::Jump { to: 0 }));
                self.land(&no);
            }
        }
        self.f.maybe -= 1;
        self.land(&ends);
        self.f.pos = at;
        Ok(match place {
            Some(p) => {
                if dest.is_none_or(|d| d.1 != p) {
                    self.born(ty, p)?;
                }
                Val { ty, k: K::Temp(p) }
            }
            None if ty == Ty::VOID => Val { ty, k: K::Void },
            None => {
                self.f.next = next.max(u32::from(r) + 1);
                if either { Val { ty: x.ty, k: K::At(Place::Ptr(r, 0)) } } else { Val { ty, k: K::Reg(r) } }
            }
        })
    }

    fn index(&mut self, a: &Expr, i: &Expr, at: Pos) -> R<Val> {
        let list = self.expr(a)?;
        // `1[list]`, which nobody writes, is the same.
        if self.t.is_whole(list.ty) && !matches!(i.k, Ex::Num(..)) {
            let other = self.dry(|g| g.expr(i))?;
            if self.t.array(other.ty).is_some() || self.t.pointee(other.ty).is_some() {
                return self.index(i, a, at);
            }
        }
        if let Some(c) = self.t.class(list.ty) {
            let set = self.methods(c, "operator[]");
            let place = list.place().unwrap_or(Place::Nowhere);
            if set.is_empty() {
                let what = self.describe(&list);
                return fail(at, format!("no match for 'operator[]' (operand types are '{what}' and an index)"));
            }
            return self.call_set(&set, Some((place, list.ty, true)), vec![Arg::E(i)], None, at, "operator[]");
        }
        let array = self.t.array(list.ty);
        let Some(item) = array.map(|a| a.0).or_else(|| self.t.pointee(list.ty)) else {
            let what = self.describe(&list);
            return fail(at, format!("invalid types '{what}[int]' for array subscript"));
        };
        if item.plain() == Ty::VOID {
            return fail(at, "'void*' is not a pointer-to-object type");
        }
        self.complete(item, at)?;
        // The pointer is read before the index changes it.
        let list = match (array, &list.k) {
            (None, K::At(_)) if changes(i).1 => {
                let r = self.reg()?;
                self.value_in(&list, r)?;
                Val { ty: list.ty, k: K::Reg(r) }
            }
            _ => list,
        };
        let v = self.expr(i)?;
        self.f.pos = at;
        let v = self.simple(v, at)?;
        if !self.t.is_whole(v.ty) && !self.t.loose_enum(v.ty) {
            let what = self.describe(&v);
            return fail(i.at, format!("array subscript is not an integer, but '{what}'"));
        }
        let size = self.t.size(item);
        let (Some((_, n)), Some(place)) = (array, list.place()) else {
            let p = self.move_pointer(list, v, size, false, None, self.f.next)?;
            let r = self.value(&p, None)?;
            return Ok(Val { ty: item, k: K::At(Place::Ptr(r, 0)) });
        };
        if place == Place::Nowhere {
            return quiet(at);
        }
        if let K::Const(c) = v.k {
            if c < u64::from(n) {
                return Ok(Val { ty: item, k: K::At(place.plus(c as u32 * size)) });
            }
        }
        let r = self.value(&v, None)?;
        let p = self.address(place, None);
        let d = self.reg()?;
        match (u16::try_from(size), u16::try_from(n)) {
            (Ok(size), Ok(n)) => drop(self.emit(Op::Elem { d, p, i: r, size, n })),
            _ => {
                self.emit(Op::Bound { i: r, n });
                self.emit(Op::Shift { d, p, i: r, size });
            }
        }
        Ok(Val { ty: item, k: K::At(Place::Ptr(d, 0)) })
    }

    /// The object in front of `.name` or `->name`.
    fn object(&mut self, a: &Expr, name: &Name, arrow: bool, at: Pos) -> R<(Place, Ty)> {
        let v = self.expr(a)?;
        self.f.pos = at;
        if let K::Funcs(_) | K::Method(..) | K::Void = v.k {
            let what = self.describe(&v);
            return fail(at, format!("request for member '{name}' in something of type '{what}', which is not a class. Parentheses () may be missing."));
        }
        let what = self.t.name(v.ty);
        if arrow {
            let v = self.simple(v, at)?;
            let Some(t) = self.t.pointee(v.ty) else {
                let hint = if self.t.class(v.ty).is_some() { " (maybe you meant to use '.'?)" } else { "" };
                return fail(at, format!("base operand of '->' has non-pointer type '{what}'{hint}"));
            };
            self.complete(t, at)?;
            if self.t.class(t).is_none() {
                return fail(at, format!("request for member '{name}' in something of type '{}', which is not a class", self.t.name(t)));
            }
            if let K::Const(a) = v.k
                && a >= u64::from(LOWEST)
            {
                return Ok((Place::Global(a as u32), t));
            }
            let r = self.value(&v, None)?;
            return Ok((Place::Ptr(r, 0), t));
        }
        if self.t.class(v.ty).is_none() {
            let hint = if self.t.pointee(v.ty).is_some_and(|t| self.t.class(t).is_some()) { "of pointer type" } else { "which is of non-class type" };
            let more = if hint == "of pointer type" { " (maybe you meant to use '->'?)" } else { "" };
            return fail(at, format!("request for member '{name}' in a value {hint} '{what}'{more}"));
        }
        match v.place() {
            Some(Place::Nowhere) | None => quiet(at),
            Some(p) => Ok((p, v.ty)),
        }
    }
    fn no_member<T>(&self, class: u32, name: &str, at: Pos) -> R<T> {
        let all = self.bases(class).flat_map(|c| {
            let c = &self.classes[c as usize];
            c.fields.iter().filter(|f| !f.hidden).map(|f| &f.name).chain(c.funcs.keys())
        });
        let near = all.map(|n| (distance(name, n), n)).filter(|d| d.0 <= 2).min();
        let hint = near.map_or(String::new(), |n| format!(" Did you mean '{}'?", n.1));
        let more = if self.classes[class as usize].library && near.is_none() { " In the browser demo, some functions of the libraries are missing." } else { "" };
        fail(at, format!("'class {}' has no member named '{name}'.{hint}{more}", self.t.classes[class as usize].name))
    }

    fn cast(&mut self, to: Ty, a: &Expr, any: bool, hint: Option<Reg>, at: Pos) -> R<Val> {
        if to.plain() == Ty::VOID {
            self.expr(a)?;
            return Ok(Val { ty: Ty::VOID, k: K::Void });
        }
        if self.t.is_ref(to) {
            let v = self.expr(a)?;
            let K::At(p) = v.k else { return fail(at, "invalid cast of a value to a reference") };
            return Ok(Val { ty: self.t.target(to), k: K::At(p) });
        }
        if let Some(c) = self.t.class(to) {
            let v = self.expr(a)?;
            if self.t.class(v.ty).is_some_and(|k| self.t.derives(k, c)) {
                return Ok(Val { ty: to, ..v });
            }
            let p = Place::Frame(self.memory(self.t.size(to), self.t.align(to), at)?);
            let makers = self.classes[c as usize].makers.clone();
            let name = self.t.classes[c as usize].name.clone();
            self.call_set(&makers, Some((p, to.plain(), false)), vec![Arg::V(v)], None, at, &name)?;
            self.born(to.plain(), p)?;
            return Ok(Val { ty: to, k: K::Temp(p) });
        }
        if let Ex::List(_) = a.k {
            return self.convert_expr(a, to, hint, "conversion");
        }
        let v = self.expr_to(a, hint, None)?;
        self.f.pos = at;
        if self.t.class(v.ty).is_some() {
            return self.convert(v, to, hint, "cast", at);
        }
        let v = if let (K::Funcs(_), true) = (&v.k, self.t.pointee(to).is_some()) {
            if self.fit(&v, to).is_some() {
                return self.convert(v, to, hint, "cast", at);
            }
            self.simple(v, at)?
        } else {
            self.simple(v, at)?
        };
        let from_ptr = self.t.pointee(v.ty).is_some() || v.ty == Ty::NULL;
        let to_ptr = self.t.pointee(to).is_some();
        let number = |g: &Self, t: Ty| g.t.is_number(t) || matches!(g.t.kind(t), Kind::Enum(_));
        let ok = match (from_ptr, to_ptr) {
            (true, true) => any || self.fit(&v, to).is_some() || self.t.pointee(v.ty).is_some_and(|t| t.plain() == Ty::VOID) || {
                let (x, y) = (self.t.pointee(v.ty).and_then(|t| self.t.class(t)), self.t.pointee(to).and_then(|t| self.t.class(t)));
                matches!((x, y), (Some(x), Some(y)) if self.t.derives(y, x))
            },
            (true, false) => to == Ty::BOOL || any && (self.t.is_whole(to)),
            (false, true) => any && self.t.is_whole(v.ty) || matches!(v.k, K::Const(0)),
            (false, false) => number(self, v.ty) && number(self, to),
        };
        if !ok || matches!(v.k, K::Void) {
            let (x, y) = (self.describe(&v), self.t.name(to));
            return fail(at, format!("invalid cast from type '{x}' to type '{y}'"));
        }
        if to_ptr {
            let v = if from_ptr { v } else { self.cast_number(v, Ty::UINT, hint)? };
            let r = if let K::Const(_) = v.k { v.k } else { K::Reg(self.value(&v, hint)?) };
            return Ok(Val { ty: to.plain(), k: r });
        }
        let v = if from_ptr { Val { ty: Ty::UINT, ..v } } else { v };
        self.cast_number(v, to, hint)
    }

    // ---- Calls ----

    /// Chooses among functions with the same name.
    fn pick(&mut self, set: &[usize], object: Option<Ty>, args: &[Val]) -> Result<usize, bool> {
        let mut fits: Vec<(usize, Vec<u8>)> = Vec::new();
        for id in set {
            let f = self.funcs[*id].clone();
            let least = f.defaults.iter().take_while(|d| d.is_none()).count();
            if args.len() < least || args.len() > f.params.len() && !f.variadic {
                continue;
            }
            let mut how = Vec::new();
            if let Some(o) = object
                && !f.fixed && f.role == Role::Plain
            {
                if o.is_const() && !f.steady {
                    continue;
                }
                how.push((f.steady && !o.is_const()) as u8);
            }
            let all = args.iter().enumerate().all(|(i, a)| match f.params.get(i) {
                Some(p) => self.fit(a, *p).map(|n| how.push(n)).is_some(),
                None => true,
            });
            if all {
                fits.push((*id, how));
            }
        }
        let better = |a: &[u8], b: &[u8]| a.iter().zip(b).all(|(x, y)| x <= y) && a.iter().zip(b).any(|(x, y)| x < y);
        let best: Vec<usize> = fits.iter().filter(|a| fits.iter().all(|b| a.0 == b.0 || better(&a.1, &b.1))).map(|a| a.0).collect();
        match (&best[..], &fits[..]) {
            ([one], _) => Ok(*one),
            (_, []) => Err(false),
            _ => Err(true),
        }
    }

    fn call_set(&mut self, set: &[usize], this: Option<(Place, Ty, bool)>, args: Vec<Arg>, dest: Dest, at: Pos, name: &str) -> R<Val> {
        if let [one] = set {
            return self.call_id(*one, this, args, dest, at);
        }
        let mut vals = Vec::new();
        let later: Vec<(bool, bool)> = args.iter().map(|a| if let Arg::E(e) = a { changes(e) } else { (false, false) }).collect();
        for (i, a) in args.into_iter().enumerate() {
            vals.push(match a {
                Arg::V(v) => v,
                Arg::E(e) => {
                    let mut v = self.expr(e)?;
                    let changed = later[i + 1..].iter().any(|c| c.0 || c.1 && !matches!(v.k, K::At(Place::Reg(_))));
                    if changed && matches!(v.k, K::At(_)) && self.t.is_scalar(v.ty) && !self.takers.contains(name) {
                        let r = self.reg()?;
                        self.value_in(&v, r)?;
                        v.k = K::Reg(r);
                    }
                    v
                }
            });
        }
        self.f.pos = at;
        match self.pick(set, this.map(|t| t.1), &vals) {
            Ok(id) => self.call_id(id, this, vals.into_iter().map(Arg::V).collect(), dest, at),
            Err(ambiguous) => {
                let list: Vec<String> = vals.iter().map(|v| self.describe(v)).collect();
                let call = format!("{name}({})", list.join(", "));
                if ambiguous {
                    return fail(at, format!("call of overloaded '{call}' is ambiguous. Convert the argument to the type you want, such as (int)x."));
                }
                let own: Vec<String> = set.iter().take(4).map(|f| self.signature(*f)).collect();
                fail(at, format!("no matching function for call to '{call}'. There is: {}{}", own.join("; "), if set.len() > 4 { "; ..." } else { "" }))
            }
        }
    }

    /// Calls a function of an object by name, for code the compiler adds.
    pub fn call_method(&mut self, v: &Val, name: &str, args: Vec<Arg>, at: Pos) -> R<Val> {
        let Some(c) = self.t.class(v.ty) else { return quiet(at) };
        let set = self.methods(c, name);
        if set.is_empty() {
            return self.no_member(c, name, at);
        }
        self.call_set(&set, Some((v.place().unwrap_or(Place::Nowhere), v.ty, true)), args, None, at, name)
    }

    fn call_id(&mut self, id: usize, this: Option<(Place, Ty, bool)>, args: Vec<Arg>, dest: Dest, at: Pos) -> R<Val> {
        let f = self.funcs[id].clone();
        if f.deleted {
            return fail(at, format!("use of deleted function '{}'", self.signature(id)));
        }
        if let Some(c) = f.class {
            self.check_hidden(c, f.hidden, &f.name, at)?;
        }
        let this = match (this, f.fixed || f.class.is_none()) {
            (_, true) => None,
            (Some((Place::Nowhere, ..)) | None, _) => return fail(at, format!("cannot call member function '{}' without object", self.signature(id))),
            (Some(t), _) => {
                if t.1.is_const() && !f.steady && f.role == Role::Plain {
                    return fail(at, format!("passing '{}' as 'this' argument discards qualifiers: '{}' may change the object, and this one is constant", self.t.name(t.1), self.signature(id)));
                }
                Some(t)
            }
        };
        let least = f.defaults.iter().take_while(|d| d.is_none()).count();
        if args.len() < least || args.len() > f.params.len() && !f.variadic {
            let few = if args.len() < least { "few" } else { "many" };
            return fail(at, format!("too {few} arguments to function '{}'. It takes {}, but {} given.", self.signature(id),
                if least == f.params.len() { least.to_string() } else { format!("{least} to {}", f.params.len()) }, match args.len() { 1 => "1 is".into(), n => format!("{n} are") }));
        }
        if f.native.is_none() && f.auto.is_none() {
            // Whether it has a body is known at the end.
            self.wanted.push((id, at));
        }
        self.emit_call(Target::Id(id), &f, this, args, dest, at)
    }

    fn emit_call(&mut self, target: Target, f: &Func, this: Option<(Place, Ty, bool)>, args: Vec<Arg>, dest: Dest, at: Pos) -> R<Val> {
        let extra = args.len().saturating_sub(f.params.len());
        let ret = self.t.class(f.ret);
        let (to, me) = (ret.is_some() as u32, this.is_some() as u32);
        let slots = to + me + f.params.len() as u32 + extra as u32;
        let first = self.regs(slots.max(1))?;
        let top = self.f.next;
        let mut result = Place::Nowhere;
        if let Some(c) = ret {
            result = match dest {
                Some((d, p)) if d == c => p,
                _ => Place::Frame(self.memory(self.t.size(f.ret), self.t.align(f.ret), at)?),
            };
        }
        if let Some((place, ..)) = this {
            self.address_in(place, first + to as Reg);
        }
        let mut reals = Vec::new();
        let count = args.len();
        for (i, a) in args.into_iter().enumerate() {
            let slot = first + (to + me) as Reg + i as Reg;
            let place = match &a {
                Arg::E(e) => e.at,
                Arg::V(_) => at,
            };
            match f.params.get(i) {
                Some(p) => {
                    let why = format!("argument {} of '{}'", i + 1, f.name);
                    self.argument(*p, a, slot, &why, place)?;
                }
                None => {
                    let v = match a {
                        Arg::E(e) => self.expr(e)?,
                        Arg::V(v) => v,
                    };
                    if self.t.class(v.ty).is_some() {
                        let what = self.describe(&v);
                        let hint = if what == "String" { " Use .c_str()." } else { "" };
                        return fail(place, format!("cannot pass object of class '{what}' through '...'.{hint}"));
                    }
                    let v = self.simple(v, place)?;
                    if matches!(v.k, K::Void) {
                        return fail(place, "invalid use of void expression");
                    }
                    let t = if self.t.is_float(v.ty) { Ty::DOUBLE } else if self.t.is_number(v.ty) { self.promoted(v.ty) } else { v.ty.plain() };
                    let v = if self.t.is_number(t) { self.cast_number(v, t, Some(slot))? } else { v };
                    self.value_in(&v, slot)?;
                    reals.push(self.t.is_float(t));
                }
            }
            self.f.next = top;
            self.f.pos = at;
        }
        for i in count..f.params.len() {
            let slot = first + (to + me) as Reg + i as Reg;
            let Some(Some(e)) = f.defaults.get(i).cloned() else { return quiet(at) };
            // It sees what the function sees, and none of the caller's variables.
            let vars = std::mem::take(&mut self.f.vars);
            let class = std::mem::replace(&mut self.f.class, f.class);
            let own = self.f.this.take();
            let order = std::mem::replace(&mut self.f.order, u32::MAX);
            // One that calls its own function has no end, and a call takes much of the stack.
            self.deep += DEEPEST / 10;
            let r = self.argument(f.params[i], Arg::E(&e), slot, "default argument", at);
            self.deep -= DEEPEST / 10;
            (self.f.vars, self.f.class, self.f.this, self.f.order) = (vars, class, own, order);
            r?;
            self.f.next = top;
            self.f.pos = at;
        }
        if ret.is_some() {
            self.address_in(result, first);
        }
        match target {
            Target::Ptr(p) => drop(self.emit(Op::CallPtr { p, at: first })),
            Target::Id(id) => match (f.native, f.slot, this) {
                (Some(n), ..) => {
                    let x = if f.variadic {
                        self.extras.push(reals);
                        self.extras.len() as u32 - 1
                    } else {
                        0
                    };
                    self.emit(Op::Native { n, at: first, x });
                }
                (None, Some(slot), Some((_, _, true))) => {
                    let off = f.class.and_then(|c| self.classes[c as usize].tag).unwrap_or(0) as u16;
                    self.emit(Op::CallVirtual { this: first + to as Reg, at: first, slot, off });
                    // Which of them is only known later.
                    let tables: Vec<usize> = self.classes.iter().filter_map(|c| c.table.get(slot as usize).copied()).filter(|g| self.funcs[*g].name == f.name || f.role == Role::Destructor).collect();
                    for t in tables {
                        if self.funcs[t].body.is_some() {
                            self.want(t);
                        }
                    }
                }
                _ => {
                    self.want(id);
                    self.emit(Op::Call { f: id as u32, at: first });
                }
            },
        }
        self.f.next = u32::from(first) + 1;
        if let Some(c) = ret {
            self.f.next = u32::from(first);
            if dest.is_none_or(|d| d.1 != result || d.0 != c) {
                self.born(f.ret.plain(), result)?;
            }
            return Ok(Val { ty: f.ret, k: K::Temp(result) });
        }
        Ok(if f.ret.plain() == Ty::VOID {
            Val { ty: Ty::VOID, k: K::Void }
        } else if self.t.is_ref(f.ret) {
            Val { ty: self.t.target(f.ret), k: K::At(Place::Ptr(first, 0)) }
        } else {
            Val { ty: f.ret.plain(), k: K::Reg(first) }
        })
    }
    fn address_in(&mut self, place: Place, d: Reg) {
        let a = self.address(place, Some(d));
        if a != d {
            self.emit(Op::Move { d, a });
        }
    }

    /// Puts an argument where the callee expects it.
    fn argument(&mut self, p: Ty, a: Arg, slot: Reg, why: &str, at: Pos) -> R<()> {
        if self.t.is_ref(p) {
            let place = match a {
                Arg::E(e) => self.bind(p, e)?,
                Arg::V(v) => self.bind_value(p, v, at)?,
            };
            self.address_in(place, slot);
        } else if self.t.class(p).is_some() {
            let p = p.plain();
            let place = Place::Frame(self.memory(self.t.size(p), self.t.align(p), at)?);
            match a {
                Arg::E(e) => self.start_with(p, place, e)?,
                Arg::V(v) => self.start_with_value(p, place, v, at)?,
            }
            self.born(p, place)?;
            self.address_in(place, slot);
        } else {
            let v = match a {
                Arg::E(e) => self.convert_expr(e, p, Some(slot), why)?,
                Arg::V(v) => self.convert(v, p, Some(slot), why, at)?,
            };
            self.value_in(&v, slot)?;
        }
        Ok(())
    }

    fn call(&mut self, f: &Expr, args: &[Expr], dest: Dest, at: Pos) -> R<Val> {
        let list = || args.iter().map(Arg::E).collect::<Vec<_>>();
        let (callee, name) = match &f.k {
            Ex::Name(n) => match self.lookup(n, f.at)? {
                Some(v) => (v, n.clone()),
                None => {
                    if &**n == "printf" && let Some(Sym::Var(g)) = self.globals.get("Serial").cloned() {
                        return self.printf(Val { ty: g.ty, k: K::At(Place::Global(g.at)) }, args, at);
                    }
                    return match self.builtin(n, args, at)? {
                        Some(v) => Ok(v),
                        None => self.unknown(n, f.at),
                    };
                }
            },
            Ex::Member(o, n, arrow) => {
                let (place, ty) = self.object(o, n, *arrow, f.at)?;
                let c = self.t.class(ty).unwrap_or(0);
                match self.member(Some(place), c, ty.is_const(), n, f.at)? {
                    Some(Val { k: K::Method(p, t, set, _), .. }) if &**n == "printf" && self.funcs[set[0]].variadic && self.classes[c as usize].library => {
                        return self.printf(Val { ty: t, k: K::At(p) }, args, at);
                    }
                    Some(v) => (v, n.clone()),
                    None => return self.no_member(c, n, f.at),
                }
            }
            _ => (self.expr(f)?, "function".into()),
        };
        self.f.pos = at;
        match callee.k {
            K::Funcs(set) => self.call_set(&set, None, list(), dest, at, &name),
            K::Method(place, ty, set, virt) => self.call_set(&set, Some((place, ty, virt)), list(), dest, at, &name),
            _ => {
                if self.t.class(callee.ty).is_some() {
                    let c = self.t.class(callee.ty).unwrap_or(0);
                    let set = self.methods(c, "operator()");
                    if !set.is_empty() {
                        return self.call_set(&set, Some((callee.place().unwrap_or(Place::Nowhere), callee.ty, true)), list(), dest, at, "operator()");
                    }
                }
                let sig = self.t.pointee(callee.ty).map(|t| self.t.kind(t).clone());
                let Some(Kind::Func(ret, params)) = sig else {
                    let what = self.describe(&callee);
                    return fail(at, format!("'{name}' cannot be used as a function, because it has type '{what}'"));
                };
                if params.len() != args.len() {
                    let few = if args.len() < params.len() { "few" } else { "many" };
                    return fail(at, format!("too {few} arguments to function '{name}'. It takes {}, but {} given.", params.len(), match args.len() { 1 => "1 is".into(), n => format!("{n} are") }));
                }
                let p = self.reg()?;
                self.value_in(&callee, p)?;
                let f = Func {
                    name, class: None, role: Role::Plain, ret, defaults: vec![None; params.len()], params, body: None, auto: None, native: None, fixed: true, steady: false,
                    explicit: false, variadic: false, deleted: false, hidden: false, pure: false, slot: None, order: 0, at, queued: false,
                };
                self.emit_call(Target::Ptr(p), &f, None, list(), dest, at)
            }
        }
    }

    /// `x.printf(...)` prints a String that has been put together first.
    fn printf(&mut self, object: Val, args: &[Expr], at: Pos) -> R<Val> {
        let Some(Sym::Funcs(set)) = self.globals.get("solderFormat").cloned() else { return self.unknown("printf", at) };
        if args.is_empty() {
            return fail(at, "too few arguments to function 'printf'. It needs a format.");
        }
        let text = self.call_set(&set, None, args.iter().map(Arg::E).collect(), None, at, "printf")?;
        self.call_method(&object, "print", vec![Arg::V(text)], at)
    }

    /// Functions that take any kind of number.
    fn builtin(&mut self, name: &str, args: &[Expr], at: Pos) -> R<Option<Val>> {
        let single = name.strip_suffix('f').and_then(|n| Math::ALL.iter().find(|m| m.0 == n)).filter(|_| !Math::ALL.iter().any(|m| m.0 == name));
        let math = single.or_else(|| Math::ALL.iter().find(|m| m.0 == name));
        let count = match (name, math) {
            ("min" | "max" | "swap", _) => 2,
            ("abs", _) => 1,
            (_, Some(m)) => 1 + m.1.pair() as usize,
            _ => return Ok(None),
        };
        if args.len() != count {
            let few = if args.len() < count { "few" } else { "many" };
            return fail(at, format!("too {few} arguments to function '{name}'. It takes {count}, but {} given.", match args.len() { 1 => "1 is".into(), n => format!("{n} are") }));
        }
        if name == "swap" {
            return self.swap(&args[0], &args[1], at).map(Some);
        }
        let next = self.f.next;
        let mut vals = Vec::new();
        for (i, a) in args.iter().enumerate() {
            let v = self.expr(a)?;
            let v = self.simple(v, a.at)?;
            if !self.t.is_number(v.ty) || matches!(v.k, K::Void | K::Funcs(_) | K::Method(..)) {
                let what = self.describe(&v);
                return fail(a.at, format!("no matching function for call to '{name}': argument {} is '{what}' and not a number", i + 1));
            }
            // A second one may change the first.
            let r = matches!(v.k, K::At(_)) && args.len() > i + 1 && changes(&args[i + 1]).1;
            vals.push(if r {
                let r = self.reg()?;
                self.value_in(&v, r)?;
                Val { ty: v.ty, k: K::Reg(r) }
            } else {
                v
            });
        }
        self.f.pos = at;
        if let Some((_, m)) = math {
            let float = single.is_some() || vals.iter().all(|v| v.ty.plain() == Ty::FLOAT);
            let t = if float { Ty::FLOAT } else { Ty::DOUBLE };
            let mut regs = [0; 2];
            let mut known = [None; 2];
            for (i, v) in vals.into_iter().enumerate() {
                let v = self.cast_number(v, t, None)?;
                if let K::Const(c) = v.k {
                    known[i] = Some(if float { f64::from(f32::from_bits(c as u32)) } else { f64::from_bits(c) });
                }
                regs[i] = self.value(&v, None)?;
            }
            if let (Some(a), true) = (known[0], known[1].is_some() || count == 1) {
                let v = m.of(a, known[1].unwrap_or(0.));
                self.f.next = next;
                return Ok(Some(Val { ty: t, k: K::Const(if float { u64::from((v as f32).to_bits()) } else { v.to_bits() }) }));
            }
            if count == 1 {
                regs[1] = regs[0];
            }
            let d = self.out(next, None)?;
            self.emit(if float { Op::MathF(*m, d, regs[0], regs[1]) } else { Op::MathD(*m, d, regs[0], regs[1]) });
            return Ok(Some(Val { ty: t, k: K::Reg(d) }));
        }
        // min, max and abs: a comparison that keeps one of two.
        let second = match vals.pop() {
            Some(v) if count == 2 => v,
            v => {
                let v = v.unwrap_or(Val { ty: Ty::INT, k: K::Const(0) });
                let t = self.promoted(v.ty);
                if self.t.is_float(t) {
                    let r = self.value(&v, None)?;
                    let d = self.out(next, None)?;
                    self.emit(if t == Ty::FLOAT { Op::MathF(Math::Fabs, d, r, r) } else { Op::MathD(Math::Fabs, d, r, r) });
                    return Ok(Some(Val { ty: t, k: K::Reg(d) }));
                }
                let r = self.reg()?;
                let v = self.cast_number(v, t, Some(r))?;
                self.value_in(&v, r)?;
                let v = Val { ty: t, k: K::Reg(r) };
                vals.push(v.clone());
                self.binary(Bin::Sub, Val { ty: t, k: K::Const(0) }, v, None, None, at)?
            }
        };
        let first = vals.pop().unwrap_or(Val { ty: Ty::INT, k: K::Const(0) });
        let t = if first.ty.plain() == second.ty.plain() { first.ty.plain() } else { self.common(first.ty, second.ty) };
        let (a, b) = (self.cast_number(first, t, None)?, self.cast_number(second, t, None)?);
        if let (K::Const(_), K::Const(_)) = (&a.k, &b.k) {
            let less = self.binary(Bin::Lt, b.clone(), a.clone(), None, None, at)?;
            let less = matches!(less.k, K::Const(1));
            return Ok(Some(if less == (name == "min") { b } else { a }));
        }
        let d = self.reg()?;
        self.value_in(&a, d)?;
        let r = self.value(&b, None)?;
        let (x, y) = (Val { ty: t, k: K::Reg(d) }, Val { ty: t, k: K::Reg(r) });
        let keep = if name == "min" { self.compare_jump(Bin::Lt, y, x, false, at)? } else { self.compare_jump(Bin::Lt, x, y, false, at)? };
        self.emit(Op::Move { d, a: r });
        self.land(&keep);
        let end = self.out(next, None)?;
        if end != d {
            self.emit(Op::Move { d: end, a: d });
        }
        Ok(Some(Val { ty: t, k: K::Reg(end) }))
    }

    fn swap(&mut self, a: &Expr, b: &Expr, at: Pos) -> R<Val> {
        let (x, y) = (self.expr(a)?, self.expr(b)?);
        let (p, q) = (self.target(&x, a, "assignment", at)?, self.target(&y, b, "assignment", at)?);
        if x.ty.plain() != y.ty.plain() {
            let (x, y) = (self.t.name(x.ty), self.t.name(y.ty));
            return fail(at, format!("no matching function for call to 'swap({x}&, {y}&)'"));
        }
        let ty = x.ty.plain();
        if self.t.is_scalar(ty) {
            let (r, s) = (self.reg()?, self.reg()?);
            self.value_in(&x, r)?;
            self.value_in(&y, s)?;
            self.store(p, ty, s);
            self.store(q, ty, r);
        } else {
            let t = Place::Frame(self.memory(self.t.size(ty), self.t.align(ty), at)?);
            self.copy_object(ty, t, p, at)?;
            self.born(ty, t)?;
            self.assign_object(ty, p, q, at)?;
            self.assign_object(ty, q, t, at)?;
        }
        Ok(Val { ty: Ty::VOID, k: K::Void })
    }

    // ---- References ----

    pub fn bind(&mut self, ty: Ty, e: &Expr) -> R<Place> {
        if let Ex::List(_) = e.k {
            let t = self.t.target(ty).plain();
            let place = Place::Frame(self.memory(self.t.size(t), self.t.align(t), e.at)?);
            self.start_with(t, place, e)?;
            self.born(t, place)?;
            return Ok(place);
        }
        let v = self.expr(e)?;
        self.f.pos = e.at;
        self.bind_value(ty, v, e.at)
    }
    fn bind_value(&mut self, ty: Ty, v: Val, at: Pos) -> R<Place> {
        let t = self.t.target(ty);
        let same = v.ty.plain() == t.plain() || matches!((self.t.class(v.ty), self.t.class(t)), (Some(a), Some(b)) if self.t.derives(a, b));
        if let (true, Some(p)) = (same, v.place()) {
            if p == Place::Nowhere {
                return quiet(at);
            }
            if v.ty.is_const() && !t.is_const() {
                return fail(at, format!("binding reference of type '{}' to '{}' discards qualifiers", self.t.name(ty), self.t.name(v.ty)));
            }
            if (t.is_const() || matches!(v.k, K::At(_))) && !(t.is_const() && matches!(p, Place::Reg(_))) {
                return Ok(p);
            }
        }
        if !t.is_const() {
            let what = self.describe(&v);
            return fail(at, format!("cannot bind non-const lvalue reference of type '{}' to a value of type '{what}'. It needs a variable of exactly that type.", self.t.name(ty)));
        }
        let t = t.plain();
        let place = Place::Frame(self.memory(self.t.size(t), self.t.align(t), at)?);
        self.start_with_value(t, place, v, at)?;
        self.born(t, place)?;
        Ok(place)
    }

    // ---- How objects begin ----

    fn makes(&self, ty: Ty) -> bool {
        if let Some((e, _)) = self.t.array(ty) {
            return self.makes(e);
        }
        self.t.class(ty).is_some_and(|c| self.class_makes(c))
    }
    fn class_makes(&self, c: u32) -> bool {
        self.traits(c).makes
    }
    /// Looked up once for each class. Going through all the fields each time could take
    /// forever, as each class may have several of the one before.
    pub fn traits(&self, c: u32) -> Traits {
        let k = &self.classes[c as usize];
        if let Some(t) = k.traits.get() {
            return t;
        }
        let base = k.base.map(|b| self.traits(b));
        let simple = |assign: bool| {
            self.copier(c, assign).is_none() && k.tag.is_none() && k.fields.iter().all(|f| self.simple_copy(f.ty, assign))
                && base.is_none_or(|b| if assign { b.assigns } else { b.copies })
        };
        let t = Traits {
            makes: !k.makers.is_empty() || k.tag.is_some() || k.fields.iter().any(|f| !matches!(self.field_init(f), Init::None) || self.makes(f.ty)) || base.is_some_and(|b| b.makes),
            ends: k.ender.is_some() || k.fields.iter().any(|f| self.needs_end(f.ty)) || base.is_some_and(|b| b.ends),
            copies: simple(false),
            assigns: simple(true),
        };
        if self.t.classes[c as usize].complete {
            k.traits.set(Some(t));
        }
        t
    }
    fn field_init<'a>(&self, f: &'a super::r#gen::Field) -> &'a Init {
        match &f.from.0.members[f.from.1].1 {
            MemberX::Field(v) => &v.init,
            _ => &Init::None,
        }
    }
    /// Whether an object does something when it ends.
    pub fn needs_end(&self, ty: Ty) -> bool {
        if let Some((e, _)) = self.t.array(ty) {
            return self.needs_end(e);
        }
        self.t.class(ty).is_some_and(|c| self.class_ends(c))
    }
    fn class_ends(&self, c: u32) -> bool {
        self.traits(c).ends
    }
    /// Whether a copy is only a copy of its bytes.
    fn simple_copy(&self, ty: Ty, assign: bool) -> bool {
        if let Some((e, _)) = self.t.array(ty) {
            return self.simple_copy(e, assign);
        }
        let Some(c) = self.t.class(ty) else { return true };
        let t = self.traits(c);
        if assign { t.assigns } else { t.copies }
    }
    /// The constructor or operator that the class itself has for a copy.
    fn copier(&self, c: u32, assign: bool) -> Option<usize> {
        let k = &self.classes[c as usize];
        let list = if assign { k.funcs.get("operator=").map_or(&[][..], |l| l) } else { &k.makers[..] };
        list.iter().copied().find(|f| {
            let p = &self.funcs[*f].params;
            p.len() == 1 && self.t.class(self.t.target(p[0])) == Some(c)
        })
    }

    /// A function that the compiler writes for a class.
    fn auto(&mut self, c: u32, a: Auto) -> usize {
        if let Some(f) = self.classes[c as usize].own[a as usize] {
            return f;
        }
        let t = self.t.of(Kind::Class(c));
        let params = if matches!(a, Auto::Copy | Auto::Assign) { vec![self.t.of(Kind::Ref(t.steady()))] } else { Vec::new() };
        let f = self.add(Func {
            name: self.t.classes[c as usize].name.clone(), class: Some(c), role: Role::Constructor, ret: Ty::VOID, defaults: vec![None; params.len()], params, body: None, auto: Some(a),
            native: None, fixed: false, steady: false, explicit: false, variadic: false, deleted: false, hidden: false, pure: false, slot: None, order: 0,
            at: self.f.pos, queued: false,
        });
        self.classes[c as usize].own[a as usize] = Some(f);
        f
    }

    fn zero(&mut self, place: Place, size: u32) {
        match place {
            // That is zero from the start, and not initialised twice.
            Place::Global(_) | Place::Nowhere => {}
            Place::Reg(d) => drop(self.emit(Op::Int { d, v: 0 })),
            _ => {
                let next = self.f.next;
                let p = self.address(place, None);
                self.emit(Op::Zero { p, n: size });
                self.f.next = next;
            }
        }
    }

    pub fn initialize(&mut self, ty: Ty, place: Place, init: &Init, at: Pos) -> R<()> {
        match init {
            Init::None => {
                if ty.is_const() && !self.makes(ty) {
                    return fail(at, "uninitialized const: a constant needs a value");
                }
                // On the chip this would be whatever was there before.
                self.zero(place, self.t.size(ty));
                self.start_default(ty, place, at)
            }
            Init::Value(e) => self.start_with(ty, place, e),
            Init::Args(a) => self.start_args(ty, place, a, at),
        }
    }

    /// An object without a value given for it.
    fn start_default(&mut self, ty: Ty, place: Place, at: Pos) -> R<()> {
        if let Some((e, n)) = self.t.array(ty) {
            if self.makes(e) {
                self.for_each(place, e, n, |g, p| g.start_default(e, p, at))?;
            }
            return Ok(());
        }
        let Some(c) = self.t.class(ty) else { return Ok(()) };
        let next = self.f.next;
        let makers = self.classes[c as usize].makers.clone();
        if !makers.is_empty() {
            let name = self.t.classes[c as usize].name.clone();
            self.call_set(&makers, Some((place, ty.plain(), false)), Vec::new(), None, at, &name)?;
        } else if self.makes(ty) {
            let f = self.auto(c, Auto::Make);
            self.call_id(f, Some((place, ty.plain(), false)), Vec::new(), None, at)?;
        }
        self.f.next = next;
        Ok(())
    }

    /// Does the same for each element of an array.
    fn for_each(&mut self, place: Place, e: Ty, n: u32, mut f: impl FnMut(&mut Self, Place) -> R<()>) -> R<()> {
        let size = self.t.size(e);
        if n <= 3 {
            return (0..n).try_for_each(|i| f(self, place.plus(i * size)));
        }
        let next = self.f.next;
        let (p, end, step) = (self.reg()?, self.reg()?, self.reg()?);
        self.address_in(place, p);
        self.number(u64::from(size * n), step);
        self.emit(Op::Calc(Calc::AddU, end, p, step));
        self.number(u64::from(size), step);
        let top = self.here();
        f(self, Place::Ptr(p, 0))?;
        self.emit(Op::Calc(Calc::AddU, p, p, step));
        self.emit(Op::IfLt { a: p, b: end, to: top });
        self.f.next = next;
        Ok(())
    }

    /// From the last to the first, as objects end.
    fn for_each_back(&mut self, place: Place, e: Ty, n: u32, mut f: impl FnMut(&mut Self, Place) -> R<()>) -> R<()> {
        let size = self.t.size(e);
        if n <= 3 {
            return (0..n).rev().try_for_each(|i| f(self, place.plus(i * size)));
        }
        let next = self.f.next;
        let (first, p, step) = (self.reg()?, self.reg()?, self.reg()?);
        self.address_in(place, first);
        self.number(u64::from(size * n), step);
        self.emit(Op::Calc(Calc::AddU, p, first, step));
        self.number(u64::from(size.wrapping_neg()), step);
        let top = self.here();
        self.emit(Op::Calc(Calc::AddU, p, p, step));
        f(self, Place::Ptr(p, 0))?;
        self.emit(Op::IfLt { a: first, b: p, to: top });
        self.f.next = next;
        Ok(())
    }

    /// `T x = e`
    pub fn start_with(&mut self, ty: Ty, place: Place, e: &Expr) -> R<()> {
        let at = e.at;
        let next = self.f.next;
        if let Ex::List(items) = &e.k
            && !self.t.is_scalar(ty)
        {
            self.start_list(ty, place, Items::Named(items), at)?;
        } else if let Some((item, n)) = self.t.array(ty) {
            let Ex::Text(text) = &e.k else { return fail(at, "array must be initialized with a brace-enclosed initializer") };
            if self.t.size(item) != 1 {
                return fail(at, format!("array of '{}' cannot be initialized from a text", self.t.name(item)));
            }
            let count = text.len() as u32 + 1;
            if count > n {
                return fail(at, format!("initializer-string for '{}' is too long. It needs {count} characters with the zero at its end.", self.t.name(ty)));
            }
            let from = self.text(text, at)?;
            if let (Place::Global(to), true) = (place, self.f.early && self.f.maybe == 0) {
                self.image[to as usize..to as usize + text.len()].copy_from_slice(text);
            } else {
                self.zero(place, n);
                let r = self.reg()?;
                self.number(u64::from(from), r);
                let to = self.address(place, None);
                self.emit(Op::Copy { to, from: r, n: count });
            }
        } else if let Some(c) = self.t.class(ty) {
            let v = self.expr_to(e, None, Some((c, place)))?;
            self.f.pos = at;
            if !(matches!(v.k, K::Temp(p) if p == place) && self.t.class(v.ty) == Some(c)) {
                self.start_with_value(ty, place, v, at)?;
            }
        } else {
            let hint = if let Place::Reg(r) = place { Some(r) } else { None };
            let v = self.convert_expr(e, ty, hint, "initialization")?;
            self.put(place, ty, &v)?;
        }
        self.f.next = next;
        Ok(())
    }
    /// The same from a value that is there already.
    pub fn start_with_value(&mut self, ty: Ty, place: Place, v: Val, at: Pos) -> R<()> {
        let Some(c) = self.t.class(ty) else {
            let hint = if let Place::Reg(r) = place { Some(r) } else { None };
            let v = self.convert(v, ty, hint, "initialization", at)?;
            return self.put(place, ty, &v);
        };
        if self.t.class(v.ty).is_some_and(|k| self.t.derives(k, c)) {
            let Some(from) = v.place() else { return quiet(at) };
            return self.copy_object(ty.plain(), place, from, at);
        }
        let makers: Vec<usize> = self.classes[c as usize].makers.iter().copied().filter(|m| !self.funcs[*m].explicit).collect();
        if self.fit(&v, ty.plain()).is_none() {
            let (x, y) = (self.describe(&v), self.t.name(ty.plain()));
            let hint = if self.classes[c as usize].makers.len() > makers.len() { format!(" Write {y}(...) around it.") } else { String::new() };
            return fail(at, if x == "void" { "void value not ignored as it ought to be".into() } else { format!("conversion from '{x}' to non-scalar type '{y}' requested.{hint}") });
        }
        let name = self.t.classes[c as usize].name.clone();
        self.call_set(&makers, Some((place, ty.plain(), false)), vec![Arg::V(v)], None, at, &name).map(|_| ())
    }
    /// `T x(a, b)`
    fn start_args(&mut self, ty: Ty, place: Place, args: &[Expr], at: Pos) -> R<()> {
        let Some(c) = self.t.class(ty) else {
            return match args {
                [] => {
                    self.zero(place, self.t.size(ty));
                    Ok(())
                }
                [a] => self.start_with(ty, place, a),
                _ => fail(at, format!("'{}' takes one value here", self.t.name(ty))),
            };
        };
        let next = self.f.next;
        if let [Expr { k: Ex::List(_), .. }] = args {
            return self.start_with(ty, place, &args[0]);
        }
        let makers = self.classes[c as usize].makers.clone();
        if args.is_empty() {
            self.zero(place, self.t.size(ty));
            return self.start_default(ty, place, at);
        }
        if let [a] = args {
            let v = self.expr_to(a, None, Some((c, place)))?;
            self.f.pos = at;
            if matches!(v.k, K::Temp(p) if p == place) && self.t.class(v.ty) == Some(c) {
                return Ok(());
            }
            if self.t.class(v.ty).is_some_and(|k| self.t.derives(k, c)) {
                return self.start_with_value(ty, place, v, at);
            }
            if !makers.is_empty() {
                let name = self.t.classes[c as usize].name.clone();
                self.call_set(&makers, Some((place, ty.plain(), false)), vec![Arg::V(v)], None, at, &name)?;
                self.f.next = next;
                return Ok(());
            }
        }
        self.start_list(ty, place, Items::Plain(args), at)?;
        self.f.next = next;
        Ok(())
    }

    fn start_list(&mut self, ty: Ty, place: Place, items: Items, at: Pos) -> R<()> {
        if let Some(c) = self.t.class(ty) {
            let makers = self.classes[c as usize].makers.clone();
            if !makers.is_empty() {
                if let (1, Some((None, e))) = (items.len(), items.get(0)) {
                    // Another object of this class, or what a constructor takes.
                    let same = !matches!(e.k, Ex::List(_)) && { let t = self.dry(|g| g.expr(e))?.ty; self.t.class(t) == Some(c) };
                    if same {
                        return self.start_with(ty, place, e);
                    }
                }
                let name = self.t.classes[c as usize].name.clone();
                return self.call_set(&makers, Some((place, ty.plain(), false)), items.args(), None, at, &name).map(|_| ());
            }
            if self.classes[c as usize].base.is_some() || self.classes[c as usize].tag.is_some() {
                if items.len() == 0 {
                    self.zero(place, self.t.size(ty));
                    return self.start_default(ty, place, at);
                }
                return fail(at, format!("'{}' needs a constructor for these values, because it has a base class or virtual functions", self.t.name(ty)));
            }
        }
        self.zero(place, self.t.size(ty));
        let mut i = 0;
        // A text in braces is the same as without.
        if let (Some((e, _)), Some((None, t @ Expr { k: Ex::Text(_), .. })), 1) = (self.t.array(ty), items.get(0), items.len())
            && self.t.size(e) == 1
        {
            return self.start_with(ty, place, t);
        }
        self.fill_inside(ty, place, items, &mut i)?;
        match items.get(i) {
            Some((_, e)) => fail(e.at, format!("too many initializers for '{}'", self.t.name(ty))),
            None => Ok(()),
        }
    }

    /// Fills one element from a list, which takes one or, without inner braces, more of its values.
    pub fn fill(&mut self, ty: Ty, place: Place, items: Items, i: &mut usize) -> R<()> {
        let Some((_, e)) = items.get(*i) else { return Ok(()) };
        let text = matches!(e.k, Ex::Text(_)) && self.t.array(ty).is_some_and(|a| self.t.size(a.0) == 1 && self.t.array(a.0).is_none());
        let open = !matches!(e.k, Ex::List(_)) && !text;
        let whole = match self.t.class(ty) {
            _ if !open => true,
            None => self.t.array(ty).is_none(),
            Some(c) => {
                let v = self.dry(|g| g.expr(e))?;
                !self.classes[c as usize].makers.is_empty() || self.t.class(v.ty) == Some(c)
            }
        };
        if whole {
            *i += 1;
            return self.start_with(ty, place, e);
        }
        self.fill_inside(ty, place, items, i)
    }
    fn fill_inside(&mut self, ty: Ty, place: Place, items: Items, i: &mut usize) -> R<()> {
        if let Some((e, n)) = self.t.array(ty) {
            let size = self.t.size(e);
            for k in 0..n {
                if *i >= items.len() {
                    if self.makes(e) {
                        self.for_each(place.plus(k * size), e, n - k, |g, p| g.start_default(e, p, g.f.pos))?;
                    }
                    break;
                }
                if items.get(*i).is_some_and(|x| x.0.is_some()) {
                    return fail(self.f.pos, "name used in a GNU-style designated initializer for an array");
                }
                self.fill(e, place.plus(k * size), items, i)?;
            }
            return Ok(());
        }
        let Some(c) = self.t.class(ty) else { return Ok(()) };
        let fields = self.classes[c as usize].fields.clone();
        let whole_union = self.classes[c as usize].union;
        let mut inline: Option<Rc<ClassX>> = None;
        for (k, f) in fields.iter().enumerate() {
            let p = place.plus(f.off);
            // One value is enough for a union.
            if whole_union && k > 0 && !items.get(*i).is_some_and(|x| x.0 == Some(&f.name)) || inline.as_ref().is_some_and(|u| Rc::ptr_eq(u, &f.from.0)) {
                continue;
            }
            let given = match items.get(*i) {
                Some((Some(name), e)) => {
                    if !fields[k..].iter().any(|f| f.name == *name) {
                        return fail(e.at, format!("'{}' has no field '{name}' here. Fields must be named in the order of their declaration.", self.t.name(ty)));
                    }
                    *name == f.name
                }
                Some(_) => true,
                None => false,
            };
            if given {
                if f.from.0.union && !whole_union {
                    inline = Some(f.from.0.clone());
                }
                if self.t.is_ref(f.ty) {
                    let Some((_, e)) = items.get(*i) else { continue };
                    *i += 1;
                    let from = self.bind(f.ty, e)?;
                    let r = self.address(from, None);
                    self.store(p, Ty::UINT, r);
                } else {
                    self.fill(f.ty, p, items, i)?;
                }
            } else {
                self.start_field(f, p)?;
            }
        }
        Ok(())
    }
    /// A field as its declaration says.
    fn start_field(&mut self, f: &super::r#gen::Field, place: Place) -> R<()> {
        let from = f.from.clone();
        let MemberX::Field(v) = &from.0.members[from.1].1 else { return Ok(()) };
        let vars = std::mem::take(&mut self.f.vars);
        let next = self.f.next;
        let r = match &v.init {
            Init::None => self.start_default(f.ty, place, v.at),
            Init::Value(e) if self.t.is_ref(f.ty) => {
                let p = self.bind(f.ty, e)?;
                let r = self.address(p, None);
                self.store(place, Ty::UINT, r);
                Ok(())
            }
            init => self.initialize(f.ty, place, init, v.at),
        };
        self.f.vars = vars;
        self.f.next = next;
        r
    }

    /// The start of a constructor: the base, the fields, and which class this is.
    pub fn make_members(&mut self, c: u32, starts: &[Start], at: Pos) -> R<()> {
        let this = self.this_place().map_or(Place::Nowhere, |t| t.0);
        let own = self.t.classes[c as usize].name.clone();
        let short = own.rsplit("::").next().unwrap_or(&own);
        if let [s] = starts
            && *s.name == *short
        {
            let makers = self.classes[c as usize].makers.clone();
            let t = self.t.of(Kind::Class(c));
            self.call_set(&makers, Some((this, t, false)), s.args.iter().map(Arg::E).collect(), None, s.at, &own)?;
            return self.end_temps(0);
        }
        let base = self.classes[c as usize].base;
        let base_name = base.map(|b| self.t.classes[b as usize].name.clone());
        for s in starts {
            let field = self.classes[c as usize].fields.iter().any(|f| f.name == s.name);
            if !field && base_name.as_ref() != Some(&s.name) {
                return fail(s.at, format!("class '{own}' does not have any field named '{}'", s.name));
            }
        }
        if let Some(b) = base {
            let t = self.t.of(Kind::Class(b));
            match starts.iter().find(|s| Some(&s.name) == base_name.as_ref()) {
                Some(s) => self.start_args(t, this, &s.args, s.at)?,
                None => self.start_default(t, this, at)?,
            }
            self.end_temps(0)?;
        }
        if let (Some(off), Place::Ptr(p, _)) = (self.classes[c as usize].tag, this) {
            let r = self.reg()?;
            self.number(u64::from(c) + 1, r);
            self.emit(Op::Store { c: Cell::U32, a: r, p, off: off as i32 });
            for f in self.classes[c as usize].table.clone() {
                if self.funcs[f].body.is_some() {
                    self.want(f);
                }
            }
        }
        for f in self.classes[c as usize].fields.clone() {
            let place = this.plus(f.off);
            let next = self.f.next;
            match starts.iter().find(|s| s.name == f.name) {
                Some(s) if self.t.is_ref(f.ty) => {
                    let [e] = &s.args[..] else { return fail(s.at, format!("'{}' is a reference and needs one variable", s.name)) };
                    let p = self.bind(f.ty, e)?;
                    let r = self.address(p, None);
                    self.store(place, Ty::UINT, r);
                }
                Some(s) => self.start_args(f.ty, place, &s.args, s.at)?,
                None if self.t.is_ref(f.ty) && matches!(self.field_init(&f), Init::None) => {
                    return fail(at, format!("uninitialized reference member in 'class {own}': '{}'", f.name));
                }
                None if self.t.array(f.ty).is_some() && !matches!(self.field_init(&f), Init::None) => {
                    self.start_field(&f, place)?;
                }
                None => self.start_field(&f, place)?,
            }
            self.end_temps(0)?;
            self.f.next = next;
        }
        Ok(())
    }
    pub fn end_members(&mut self, c: u32) -> R<()> {
        let this = self.this_place().map_or(Place::Nowhere, |t| t.0);
        for f in self.classes[c as usize].fields.clone().iter().rev() {
            if self.needs_end(f.ty) {
                self.drop_value(&Drop { place: this.plus(f.off), ty: f.ty, flag: None })?;
            }
        }
        if let Some(b) = self.classes[c as usize].base
            && self.class_ends(b)
        {
            let t = self.t.of(Kind::Class(b));
            self.drop_value(&Drop { place: this, ty: t, flag: None })?;
        }
        Ok(())
    }

    pub fn write_auto(&mut self, a: Auto, c: u32, from: Option<Reg>) -> R<()> {
        let at = self.f.pos;
        match a {
            Auto::Make => return self.make_members(c, &[], at),
            Auto::End => return self.end_members(c),
            _ => {}
        }
        let this = self.this_place().map_or(Place::Nowhere, |t| t.0);
        let from = Place::Ptr(from.unwrap_or(0), 0);
        let mut parts: Vec<(Ty, u32)> = Vec::new();
        if let Some(b) = self.classes[c as usize].base {
            parts.push((self.t.of(Kind::Class(b)), 0));
        }
        parts.extend(self.classes[c as usize].fields.iter().map(|f| (f.ty, f.off)));
        for (ty, off) in parts {
            let ty = if self.t.is_ref(ty) { Ty::UINT } else { ty.plain() };
            if a == Auto::Copy { self.copy_object(ty, this.plus(off), from.plus(off), at)? } else { self.assign_object(ty, this.plus(off), from.plus(off), at)? }
        }
        // The other object may be of a derived class. This one is what it was made as.
        if let (Some(off), Auto::Copy) = (self.classes[c as usize].tag, a) {
            let r = self.reg()?;
            self.number(u64::from(c) + 1, r);
            self.store(this.plus(off), Ty::UINT, r);
        }
        Ok(())
    }

    fn copy_bytes(&mut self, ty: Ty, to: Place, from: Place) -> R<()> {
        let next = self.f.next;
        if self.t.is_scalar(ty) {
            let r = self.reg()?;
            self.load(from, ty, r);
            self.store(to, ty, r);
        } else {
            let (a, b) = (self.address(to, None), self.address(from, None));
            self.emit(Op::Copy { to: a, from: b, n: self.t.size(ty) });
        }
        self.f.next = next;
        Ok(())
    }
    /// A new object like another one.
    fn copy_object(&mut self, ty: Ty, to: Place, from: Place, at: Pos) -> R<()> {
        self.duplicate(ty, to, from, false, at)
    }
    /// An object becomes like another one.
    fn assign_object(&mut self, ty: Ty, to: Place, from: Place, at: Pos) -> R<()> {
        self.duplicate(ty, to, from, true, at)
    }
    fn duplicate(&mut self, ty: Ty, to: Place, from: Place, assign: bool, at: Pos) -> R<()> {
        if self.simple_copy(ty, assign) {
            if let Some(c) = self.t.class(ty)
                && assign && self.classes[c as usize].fields.iter().any(|f| f.ty.is_const())
            {
                return fail(at, format!("'{}' cannot be assigned to, because it has a constant field", self.t.name(ty)));
            }
            return self.copy_bytes(ty, to, from);
        }
        if let Some((e, n)) = self.t.array(ty) {
            let next = self.f.next;
            let (a, b, size, left) = (self.reg()?, self.reg()?, self.reg()?, self.reg()?);
            self.address_in(to, a);
            self.address_in(from, b);
            self.number(u64::from(self.t.size(e)), size);
            self.number(u64::from(n), left);
            let top = self.here();
            self.duplicate(e, Place::Ptr(a, 0), Place::Ptr(b, 0), assign, at)?;
            self.emit(Op::Calc(Calc::AddU, a, a, size));
            self.emit(Op::Calc(Calc::AddU, b, b, size));
            self.emit(Op::AddI { d: left, a: left, v: -1 });
            self.emit(Op::IfTrue { a: left, to: top });
            self.f.next = next;
            return Ok(());
        }
        let c = self.t.class(ty).unwrap_or(0);
        let f = match self.copier(c, assign) {
            Some(f) => f,
            None => self.auto(c, if assign { Auto::Assign } else { Auto::Copy }),
        };
        let next = self.f.next;
        let v = Val { ty: ty.steady(), k: K::At(from) };
        self.call_id(f, Some((to, ty, false)), vec![Arg::V(v)], None, at)?;
        self.f.next = next;
        Ok(())
    }

    // ---- How objects end ----

    /// Notes that an object without a name exists now and ends with the statement.
    fn born(&mut self, ty: Ty, place: Place) -> R<()> {
        if !self.needs_end(ty) {
            return Ok(());
        }
        let mut flag = None;
        if self.f.maybe > 0 {
            let off = self.memory(1, 1, self.f.pos)?;
            self.f.flags.push(off);
            let next = self.f.next;
            let r = self.reg()?;
            self.emit(Op::Int { d: r, v: 1 });
            self.emit(Op::PutF { c: Cell::U8, a: r, off });
            self.f.next = next;
            flag = Some(off);
        }
        self.f.temps.push(Drop { place, ty, flag });
        Ok(())
    }
    pub fn end_temps(&mut self, from: usize) -> R<()> {
        let list = self.f.temps.split_off(from.min(self.f.temps.len()));
        for d in list.iter().rev() {
            self.drop_value(d)?;
        }
        Ok(())
    }
    pub fn drop_value(&mut self, d: &Drop) -> R<()> {
        let next = self.f.next;
        let mut skip = None;
        if let Some(off) = d.flag {
            let r = self.reg()?;
            self.emit(Op::GetF { c: Cell::U8, d: r, off });
            skip = Some(self.emit(Op::IfFalse { a: r, to: 0 }));
            // In a loop it may not exist the next time.
            self.emit(Op::Int { d: r, v: 0 });
            self.emit(Op::PutF { c: Cell::U8, a: r, off });
        }
        if let Some((e, n)) = self.t.array(d.ty) {
            self.for_each_back(d.place, e, n, |g, p| g.drop_value(&Drop { place: p, ty: e, flag: None }))?;
        } else if let Some(c) = self.t.class(d.ty) {
            let f = match self.classes[c as usize].ender {
                Some(f) => f,
                None => self.auto(c, Auto::End),
            };
            // A private destructor would stop the compiler here; none of the sketches need that.
            let f_hidden = std::mem::replace(&mut self.funcs[f].hidden, false);
            let r = self.call_id(f, Some((d.place, d.ty.plain(), false)), Vec::new(), None, self.f.pos);
            self.funcs[f].hidden = f_hidden;
            r?;
        }
        if let Some(j) = skip {
            self.land(&[j]);
        }
        self.f.next = next;
        Ok(())
    }

    // ---- new and delete ----

    fn new_object(&mut self, t: &TypeX, n: Option<&Expr>, args: &[Expr], at: Pos) -> R<Val> {
        let ty = self.ty(t)?;
        self.complete(ty, at)?;
        if let Some(c) = self.t.class(ty) {
            self.solid(c, at)?;
        }
        let size = self.t.size(ty);
        let ends = self.needs_end(ty);
        let result = self.reg()?;
        let count = self.reg()?;
        let next = self.f.next;
        match n {
            Some(n) => {
                let v = self.convert_expr(n, Ty::INT, Some(count), "array size")?;
                self.value_in(&v, count)?;
            }
            None => self.number(1, count),
        }
        // [count, size, whether delete must know the count] -> address
        let first = self.regs(3)?;
        self.emit(Op::Move { d: first, a: count });
        self.number(u64::from(size), first + 1);
        self.number(ends as u64, first + 2);
        self.emit(Op::Native { n: Native::create, at: first, x: 0 });
        self.emit(Op::Move { d: result, a: first });
        self.f.next = next;
        let place = Place::Ptr(result, 0);
        if n.is_none() {
            // It comes as zeros.
            if args.is_empty() { self.start_default(ty, place, at)? } else { self.start_args(ty, place, args, at)? }
        } else if self.makes(ty) || !args.is_empty() {
            if !args.is_empty() {
                return fail(at, "Values for the elements of a new array are not available in the browser demo. Assign them one by one.");
            }
            let (p, step) = (self.reg()?, self.reg()?);
            self.emit(Op::Move { d: p, a: result });
            self.number(u64::from(size), step);
            let begin = self.emit(Op::Jump { to: 0 });
            let top = self.here();
            self.start_default(ty, Place::Ptr(p, 0), at)?;
            self.emit(Op::Calc(Calc::AddU, p, p, step));
            self.emit(Op::AddI { d: count, a: count, v: -1 });
            self.land(&[begin]);
            self.emit(Op::IfTrue { a: count, to: top });
        }
        self.f.next = u32::from(result) + 1;
        Ok(Val { ty: self.t.ptr(ty), k: K::Reg(result) })
    }

    fn delete(&mut self, a: &Expr, at: Pos) -> R<Val> {
        let v = self.expr(a)?;
        let v = self.simple(v, at)?;
        self.f.pos = at;
        let Some(ty) = self.t.pointee(v.ty) else {
            let what = self.describe(&v);
            return fail(at, format!("type '{what}' argument given to 'delete', expected pointer"));
        };
        self.complete(ty, at)?;
        let next = self.f.next;
        let p = self.reg()?;
        self.value_in(&v, p)?;
        let none = self.emit(Op::IfFalse { a: p, to: 0 });
        let ends = self.needs_end(ty);
        if ends {
            let (count, step, q) = (self.reg()?, self.reg()?, self.reg()?);
            let first = self.reg()?;
            self.emit(Op::Move { d: first, a: p });
            self.emit(Op::Native { n: Native::count, at: first, x: 0 });
            self.emit(Op::Move { d: count, a: first });
            self.emit(Op::Move { d: q, a: p });
            self.number(u64::from(self.t.size(ty)), step);
            let begin = self.emit(Op::Jump { to: 0 });
            let top = self.here();
            let ender = self.t.class(ty).and_then(|c| self.classes[c as usize].ender);
            match ender {
                // The destructor of what it really is.
                Some(f) if self.funcs[f].slot.is_some() => {
                    self.call_id(f, Some((Place::Ptr(q, 0), ty.plain(), true)), Vec::new(), None, at)?;
                }
                _ => self.drop_value(&Drop { place: Place::Ptr(q, 0), ty: ty.plain(), flag: None })?,
            }
            self.emit(Op::Calc(Calc::AddU, q, q, step));
            self.emit(Op::AddI { d: count, a: count, v: -1 });
            self.land(&[begin]);
            self.emit(Op::IfTrue { a: count, to: top });
        }
        let first = self.regs(2)?;
        self.emit(Op::Move { d: first, a: p });
        self.number(ends as u64, first + 1);
        self.emit(Op::Native { n: Native::destroy, at: first, x: 0 });
        self.land(&[none]);
        self.f.next = next;
        Ok(Val { ty: Ty::VOID, k: K::Void })
    }
}
