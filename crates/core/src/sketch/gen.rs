//! Checks a sketch and compiles it: declarations, functions and statements. Expressions
//! are in `expr`.

use super::ast::*;
use super::code::*;
use super::expr::{K, Place, Val};
use super::lex::Pos;
use super::native::Native;
use super::types::*;
use super::{Fail, NOT_HERE, R, fail, quiet};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// What the chip has room for.
const MOST_DATA: usize = 300 * 1024;
const MOST_OPS: usize = 400_000;
/// Virtual functions of all classes together.
const MOST_TABLES: usize = 100_000;
/// Expressions inside each other.
pub const DEEPEST: usize = 300;
pub const MOST_LOOKS: usize = 1_000_000;

#[derive(Clone)]
pub struct Global {
    pub at: u32,
    pub ty: Ty,
    /// If it can never change.
    pub value: Option<u64>,
    pub order: u32,
    pub place: Pos,
    pub external: bool,
}

#[derive(Clone)]
pub enum Sym {
    Var(Global),
    Funcs(Vec<usize>),
    Const(Ty, u64),
    /// Of a wrong declaration, which was reported already.
    Broken,
}

#[derive(Clone)]
pub struct Field {
    pub name: Name,
    pub ty: Ty,
    pub off: u32,
    pub hidden: bool,
    /// Where its declaration is, which may have a value.
    pub from: (Rc<ClassX>, usize),
}

#[derive(Default)]
pub struct Class {
    pub fields: Vec<Field>,
    pub base: Option<u32>,
    pub union: bool,
    pub funcs: HashMap<Name, Vec<usize>>,
    pub statics: HashMap<Name, Sym>,
    pub makers: Vec<usize>,
    pub ender: Option<usize>,
    /// Where an object says which class it has, for virtual functions.
    pub tag: Option<u32>,
    pub table: Vec<usize>,
    /// Functions that the compiler writes, by what they do.
    pub own: [Option<usize>; 4],
    /// From Solder's own headers.
    pub library: bool,
    /// What an object of a finished class does, once it was looked up. See `Gen::traits`.
    pub traits: std::cell::Cell<Option<super::expr::Traits>>,
}

/// What the compiler writes by itself for a class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Auto {
    Make,
    Copy,
    Assign,
    End,
}

#[derive(Clone)]
pub struct Func {
    pub name: Name,
    pub class: Option<u32>,
    pub role: Role,
    pub ret: Ty,
    pub params: Vec<Ty>,
    pub defaults: Vec<Option<Rc<Expr>>>,
    pub body: Option<Rc<FuncX>>,
    pub auto: Option<Auto>,
    pub native: Option<Native>,
    pub fixed: bool,
    pub steady: bool,
    pub explicit: bool,
    pub variadic: bool,
    pub deleted: bool,
    pub hidden: bool,
    pub pure: bool,
    pub slot: Option<u16>,
    pub order: u32,
    pub at: Pos,
    pub queued: bool,
}

pub struct Var {
    pub name: Name,
    pub place: Place,
    pub ty: Ty,
    pub value: Option<u64>,
}

/// Something to destroy at the end of a block or statement: where, what, and how many.
#[derive(Clone, Copy)]
pub struct Drop {
    pub place: Place,
    pub ty: Ty,
    /// In memory, whether it exists, if that depends on what happens.
    pub flag: Option<u32>,
}

struct Scope {
    vars: usize,
    drops: Vec<Drop>,
    next: u32,
}

struct Loop {
    breaks: Vec<usize>,
    /// `None` for a switch, where `continue` belongs to the loop around it.
    goes: Option<Vec<usize>>,
    scopes: usize,
}

/// The function being compiled.
#[derive(Default)]
pub struct State {
    pub ops: Vec<Op>,
    pub places: Vec<Pos>,
    pub pos: Pos,
    /// The next free register, and how many there were at most.
    pub next: u32,
    pub regs: u32,
    pub frame: u32,
    pub fences: bool,
    pub vars: Vec<Var>,
    scopes: Vec<Scope>,
    pub temps: Vec<Drop>,
    /// Above zero where code may be skipped, such as behind `&&`.
    pub maybe: u32,
    pub flags: Vec<u32>,
    loops: Vec<Loop>,
    pub class: Option<u32>,
    pub this: Option<(Reg, Ty)>,
    pub to: Option<Reg>,
    pub ret: Option<Ty>,
    pub order: u32,
    /// Names whose variables must be in memory, because something may point to them.
    pub pointed: HashSet<Name>,
    /// Constants go straight into the image, because nothing has run yet.
    pub early: bool,
    pub name: Name2,
}
type Name2 = Option<Name>;

pub struct Gen {
    pub t: Types,
    pub classes: Vec<Class>,
    pub funcs: Vec<Func>,
    pub globals: HashMap<Name, Sym>,
    pub types: HashMap<Name, Ty>,
    pub image: Vec<u8>,
    pub open: Vec<u8>,
    kept: Vec<(u32, u32)>,
    pub texts: HashMap<Rc<[u8]>, u32>,
    pub wide: Vec<u64>,
    pub extras: Vec<Vec<bool>>,
    pub f: State,
    /// Names of variables around the lambda being compiled.
    pub around: Vec<Name>,
    queue: Vec<usize>,
    done: Vec<Option<Code>>,
    ops: Vec<Op>,
    places: Vec<Pos>,
    pub fails: Vec<Fail>,
    /// Functions that need a body by the end, and who calls them.
    pub wanted: Vec<(usize, Pos)>,
    /// Functions that take references, so that their arguments must be in memory.
    pub takers: HashSet<Name>,
    /// What the sides of `?:` are and the functions made from lambdas. Both are asked for
    /// more than once, and at each level inside each other.
    pub sides: HashMap<(*const Expr, Pos), Val>,
    lambdas: HashMap<Pos, (Rc<FuncX>, usize)>,
    /// Expressions looked at, against sketches that would take forever.
    pub looked: usize,
    pub deep: usize,
    pub own: u16,
    pub files: Vec<String>,
    pub arduino: bool,
    tables: usize,
}

/// Variables that are kept for each moment.
const MOST_NUMBERS: usize = 200;

fn array_error(at: Pos) -> Fail {
    Fail { at, message: "The size of an array must be a constant above zero.".into() }
}

impl Gen {
    pub fn new(files: Vec<String>, own: u16, arduino: bool) -> Self {
        Self {
            t: Types::new(), classes: Vec::new(), funcs: Vec::new(), globals: HashMap::new(), types: HashMap::new(), image: vec![0; LOWEST as usize],
            open: vec![0; LOWEST as usize], kept: Vec::new(), texts: HashMap::new(), wide: Vec::new(), extras: Vec::new(), f: State::default(), around: Vec::new(), queue: Vec::new(),
            done: Vec::new(), ops: Vec::new(), places: Vec::new(), fails: Vec::new(), wanted: Vec::new(), takers: HashSet::new(),
            sides: HashMap::new(), lambdas: HashMap::new(), looked: 0, deep: 0, own, files, arduino, tables: 0,
        }
    }

    pub fn program(mut self, items: &[Item]) -> Result<Program, Vec<Fail>> {
        // The function that creates global variables goes on until the end of this pass.
        self.begin(None);
        self.f.name = Some("global variables".into());
        self.f.early = true;
        for item in items {
            self.f.next = 0;
            let r = self.item(item);
            self.note(r);
        }
        self.f.ops.push(Op::Return { a: 0 });
        self.f.places.push(Pos::default());
        let init = self.funcs.len();
        let nowhere = Pos::default();
        self.add(Func {
            name: "global variables".into(), class: None, role: Role::Plain, ret: Ty::VOID, params: Vec::new(), defaults: Vec::new(), body: None, auto: None, native: None,
            fixed: true, steady: false, explicit: false, variadic: false, deleted: false, hidden: false, pure: false, slot: None, order: 0, at: nowhere, queued: true,
        });
        self.finish(init);

        // Everything in the sketch is compiled, so that all mistakes show, and from the
        // libraries what it uses.
        for f in 0..self.funcs.len() {
            if self.funcs[f].body.is_some() && self.funcs[f].at.file < self.own {
                self.want(f);
            }
        }
        let mut main = Vec::new();
        for name in ["setup", "loop"] {
            let f = match self.globals.get(name) {
                Some(Sym::Funcs(list)) => list.iter().copied().find(|f| self.funcs[*f].params.is_empty() && self.funcs[*f].body.is_some()),
                _ => None,
            };
            match f {
                Some(f) => main.push(f as u32),
                None => {
                    // At the end of the first file, where it could be written.
                    self.fails.push(Fail { at: Pos { file: 0, line: u32::MAX, column: 0 }, message: format!("This sketch has no {name}() function. Every sketch needs setup() and loop().") });
                }
            }
        }
        while let Some(f) = self.queue.pop() {
            let r = self.function(f);
            self.note(r);
            if self.t.deep {
                self.fails.push(Fail { at: self.funcs[f].at, message: "A type is nested too deeply.".into() });
                break;
            }
            if self.ops.len() > MOST_OPS {
                self.fails.push(Fail { at: self.funcs[f].at, message: format!("This sketch is too large for the browser demo. {NOT_HERE}") });
                break;
            }
        }
        for (f, at) in std::mem::take(&mut self.wanted) {
            let g = &self.funcs[f];
            if g.body.is_none() && g.native.is_none() && g.auto.is_none() && !g.pure {
                self.fails.push(Fail { at, message: format!("undefined reference to '{}'. It is declared, but its body is missing.", self.signature(f)) });
            }
        }
        if !self.fails.is_empty() {
            return Err(self.fails);
        }
        let [setup, run] = main[..] else { return Err(Vec::new()) };
        let entry = self.ops.len() as u32;
        self.ops.extend([
            Op::Call { f: init as u32, at: 0 }, Op::Call { f: setup, at: 0 }, Op::Call { f: run, at: 0 }, Op::Native { n: Native::rest, at: 0, x: 0 }, Op::Jump { to: entry + 2 },
        ]);
        self.places.resize(self.ops.len(), nowhere);
        let main = self.funcs.len();
        self.done.resize(main + 1, None);
        self.done[main] = Some(Code { entry, regs: 4, frame: 0, fences: false });
        // Of functions without a body, which only a wrong pointer can call.
        let nothing = Code { entry: u32::MAX, regs: 1, frame: 0, fences: false };
        let numbers = self.numbers();
        Ok(Program {
            numbers,
            funcs: self.done.into_iter().map(|c| c.unwrap_or(nothing.clone())).collect(),
            ops: self.ops,
            places: self.places,
            wide: self.wide,
            image: self.image,
            open: self.open,
            kept: self.kept,
            tables: self.classes.iter().map(|c| c.table.iter().map(|f| *f as u32).collect()).collect(),
            extras: self.extras,
            main: main as u32,
            files: self.files,
            own: self.own,
        })
    }

    /// The sketch's own global variables that are numbers and can change. Of arrays only short ones.
    fn numbers(&self) -> Vec<Number> {
        let mut found: Vec<(&Name, &Global)> = self.globals.iter().filter_map(|(n, s)| match s {
            Sym::Var(g) if g.place.file < self.own && g.value.is_none() && !g.external && !g.ty.is_const() => Some((n, g)),
            _ => None,
        }).collect();
        found.sort_by_key(|(_, g)| (g.order, g.at));
        let plain = |t: Ty| self.t.is_number(t) || matches!(self.t.kind(t), Kind::Enum(_));
        let one = |name: String, g: &Global, at: u32, t: Ty| Number { name: name.into(), file: g.place.file, at, cell: self.t.cell(t), num: self.t.num(t) };
        found.into_iter().flat_map(|(n, g)| match self.t.array(g.ty) {
            Some((t, count)) if plain(t) && count <= 16 => (0..count).map(|i| one(format!("{n}[{i}]"), g, g.at + i * self.t.size(t), t)).collect(),
            _ if plain(g.ty) => vec![one(n.to_string(), g, g.at, g.ty)],
            _ => Vec::new(),
        }).take(MOST_NUMBERS).collect()
    }

    fn note(&mut self, r: R<()>) {
        if let Err(e) = r
            && !e.message.is_empty() && self.fails.len() < 50
        {
            self.fails.push(e);
        }
    }

    pub fn add(&mut self, f: Func) -> usize {
        if f.params.iter().any(|p| matches!(self.t.kind(*p), Kind::Ref(t) if !t.is_const())) {
            let name = if f.role == Role::Constructor { "a constructor".into() } else { f.name.clone() };
            self.takers.insert(name);
        }
        self.funcs.push(f);
        self.done.push(None);
        self.funcs.len() - 1
    }
    /// Has a function compiled, now or later.
    pub fn want(&mut self, f: usize) {
        if !std::mem::replace(&mut self.funcs[f].queued, true) {
            self.queue.push(f);
        }
    }

    // ---- Memory ----

    pub fn reserve(&mut self, size: u32, align: u32, access: u8, at: Pos) -> R<u32> {
        let start = self.image.len().next_multiple_of(align.max(4) as usize);
        // Bytes that nothing may touch lie between any two.
        let end = start + size as usize;
        if end > MOST_DATA {
            return fail(at, format!("The global variables of this sketch need more than the {} kB that an ESP32 has for them.", MOST_DATA / 1024));
        }
        self.image.resize(end + 8, 0);
        self.open.resize(start, 0);
        self.open.resize(end, access);
        self.open.resize(end + 8, 0);
        Ok(start as u32)
    }
    pub fn text(&mut self, bytes: &Rc<[u8]>, at: Pos) -> R<u32> {
        if let Some(p) = self.texts.get(bytes) {
            return Ok(*p);
        }
        let p = self.reserve(bytes.len() as u32 + 1, 1, 2, at)?;
        self.image[p as usize..p as usize + bytes.len()].copy_from_slice(bytes);
        self.texts.insert(bytes.clone(), p);
        Ok(p)
    }
    pub fn poke(&mut self, at: u32, c: Cell, v: u64) {
        let n = c.size() as usize;
        self.image[at as usize..at as usize + n].copy_from_slice(&v.to_le_bytes()[..n]);
    }

    // ---- Types ----

    pub fn ty(&mut self, x: &TypeX) -> R<Ty> {
        Ok(match &x.k {
            Tx::Known(t) => *t,
            Tx::Auto => return fail(x.at, "'auto' needs a value here that says which type it is."),
            Tx::Const(x) => self.ty(x)?.steady(),
            Tx::Named(path) => return self.named(path, x.at),
            Tx::Ptr(inner) => {
                let t = self.ty(inner)?;
                if self.t.is_ref(t) {
                    return fail(x.at, "cannot declare pointer to a reference");
                }
                self.t.ptr(t)
            }
            Tx::Ref(inner) => {
                let t = self.ty(inner)?;
                if t == Ty::VOID || self.t.is_ref(t) {
                    return fail(x.at, "cannot declare reference to this type");
                }
                self.t.of(Kind::Ref(t))
            }
            Tx::Array(inner, n) => {
                let Some(n) = n else { return fail(x.at, "The size of this array is missing.") };
                let e = self.ty(inner)?;
                let n = self.count(n)?;
                self.array(e, n, x.at)?
            }
            Tx::Func(ret, params) => {
                let ret = self.ty(ret)?;
                let params = params.iter().map(|p| self.param(p)).collect::<R<Vec<_>>>()?;
                self.t.of(Kind::Func(ret, params))
            }
        })
    }
    fn array(&mut self, e: Ty, n: u32, at: Pos) -> R<Ty> {
        if e.plain() == Ty::VOID || self.t.is_ref(e) {
            return Err(array_error(at));
        }
        let size = u64::from(self.t.size(e)) * u64::from(n);
        if size > MOST_DATA as u64 {
            return fail(at, format!("This array needs {} kB, and an ESP32 has only about {} kB for variables.", size / 1024, MOST_DATA / 1024));
        }
        self.complete(e, at)?;
        Ok(self.t.of(Kind::Array(e, n)))
    }
    fn count(&mut self, e: &Expr) -> R<u32> {
        let v = self.constant(e)?;
        match v {
            Some(v) if (1..=i64::from(i32::MAX)).contains(&(v as i64)) => Ok(v as u32),
            Some(_) => Err(array_error(e.at)),
            None => fail(e.at, format!("Arrays whose size is only known while the sketch runs are not available in the browser demo. {NOT_HERE}")),
        }
    }
    /// The value of an expression, if it is a whole number that is known now.
    pub fn constant(&mut self, e: &Expr) -> R<Option<u64>> {
        let v = self.dry(|g| g.expr(e))?;
        if matches!(e.k, Ex::Call(..)) && !matches!(v.k, K::Const(_)) {
            return fail(e.at, format!("Functions that the compiler works out are not available in the browser demo. Write the number here. {NOT_HERE}"));
        }
        Ok(match v.k {
            K::Const(c) if self.t.is_whole(v.ty) || matches!(self.t.kind(v.ty), Kind::Enum(_)) => Some(c),
            _ => None,
        })
    }

    fn named(&mut self, path: &[Name], at: Pos) -> R<Ty> {
        let name: Name = path.join("::").into();
        // The innermost class first, and what it is derived from.
        let mut class = self.f.class;
        while let Some(c) = class {
            let mut scope: &str = &self.t.classes[c as usize].name.clone();
            loop {
                if let Some(t) = self.types.get(&*format!("{scope}::{name}")) {
                    return Ok(*t);
                }
                let Some(i) = scope.rfind("::") else { break };
                scope = &scope[..i];
            }
            class = self.classes[c as usize].base;
        }
        match self.types.get(&name) {
            Some(t) => Ok(*t),
            // Named in the parser, so its definition went wrong.
            None => quiet(at),
        }
    }
    pub fn complete(&self, t: Ty, at: Pos) -> R<()> {
        match self.t.class(t) {
            Some(c) if !self.t.classes[c as usize].complete => fail(at, format!("'{}' is only declared here, so its contents are unknown. Define it further up.", self.t.classes[c as usize].name)),
            _ => Ok(()),
        }
    }
    /// Arrays and functions as parameters are pointers.
    fn param(&mut self, x: &TypeX) -> R<Ty> {
        let t = match &x.k {
            Tx::Array(inner, _) => {
                let e = self.ty(inner)?;
                self.t.ptr(e)
            }
            _ => self.ty(x)?,
        };
        if t.plain() == Ty::VOID {
            return fail(x.at, "a parameter cannot have type 'void'");
        }
        Ok(if matches!(self.t.kind(t), Kind::Func(..)) { self.t.ptr(t) } else { t })
    }

    // ---- Declarations ----

    fn item(&mut self, item: &Item) -> R<()> {
        // What comes later is not known yet, so all that is known came before.
        self.f.order = u32::MAX;
        match item {
            Item::Alias(name, t) => {
                let t = self.ty(t)?;
                self.types.insert(name.clone(), t);
            }
            Item::Ahead(name) => {
                if !self.types.contains_key(name) {
                    self.shape(name, false);
                }
            }
            Item::Class(c) => self.class(c)?,
            Item::Enum(e) => self.enumeration(e, None)?,
            Item::Func(f) => {
                self.declare(f)?;
            }
            Item::Var(v) => {
                let r = self.global(v);
                if r.is_err() && v.owner.is_none() && !self.globals.contains_key(&v.name) {
                    self.globals.insert(v.name.clone(), Sym::Broken);
                }
                return r;
            }
        }
        Ok(())
    }

    fn shape(&mut self, name: &Name, library: bool) -> u32 {
        let ix = self.t.classes.len() as u32;
        self.t.classes.push(Shape { name: name.clone(), size: 1, align: 1, base: None, under: Ty::INT, scoped: false, complete: false });
        self.classes.push(Class { library, ..Class::default() });
        let t = self.t.of(Kind::Class(ix));
        self.types.insert(name.clone(), t);
        ix
    }

    pub fn class(&mut self, c: &Rc<ClassX>) -> R<()> {
        let library = c.at.file >= self.own;
        let known = self.types.get(&c.name).and_then(|t| self.t.class(*t)).filter(|ix| !self.t.classes[*ix as usize].complete);
        if known.is_none() && self.types.contains_key(&c.name) && !self.local() {
            let hint = if library { "" } else if self.is_library(&c.name) { " A library has one with this name." } else { "" };
            return fail(c.at, format!("redefinition of 'class {}'.{hint}", c.name));
        }
        let ix = known.unwrap_or_else(|| self.shape(&c.name, library));
        let (mut size, mut align) = (0u32, 1u32);
        if let Some(b) = &c.base {
            let t = self.ty(b)?;
            self.complete(t, b.at)?;
            let Some(b) = self.t.class(t) else { return fail(b.at, "This is not a class.") };
            let base = &self.classes[b as usize];
            let (tag, table) = (base.tag, base.table.clone());
            self.tables += table.len();
            if self.tables > MOST_TABLES {
                return fail(c.at, format!("This sketch is too large for the browser demo. {NOT_HERE}"));
            }
            let mine = &mut self.classes[ix as usize];
            (mine.base, mine.tag, mine.table) = (Some(b), tag, table);
            self.t.classes[ix as usize].base = Some(b);
            (size, align) = (self.t.classes[b as usize].size, self.t.classes[b as usize].align);
        }
        self.classes[ix as usize].union = c.union;
        let outer = self.f.class.replace(ix);
        let r = self.members(c, ix, &mut size, &mut align);
        self.f.class = outer;
        r?;
        let shape = &mut self.t.classes[ix as usize];
        (shape.size, shape.align, shape.complete) = (size.max(1).next_multiple_of(align), align, true);
        // Now, while those inside it are known, so that nobody has to go down through all of them.
        self.traits(ix);
        Ok(())
    }
    fn is_library(&self, name: &str) -> bool {
        self.types.get(name).and_then(|t| self.t.class(*t)).is_some_and(|c| self.classes[c as usize].library)
    }
    fn local(&self) -> bool {
        !self.f.early
    }

    fn members(&mut self, c: &Rc<ClassX>, ix: u32, size: &mut u32, align: &mut u32) -> R<()> {
        // Before any field, as compilers do it.
        let virt = |m: &MemberX| matches!(m, MemberX::Func(f) if f.virt || f.pure);
        if self.classes[ix as usize].tag.is_none() && c.members.iter().any(|m| virt(&m.1)) {
            *size = size.next_multiple_of(4);
            self.classes[ix as usize].tag = Some(*size);
            (*size, *align) = (*size + 4, (*align).max(4));
        }
        let start = *size;
        for (n, (hidden, m)) in c.members.iter().enumerate() {
            match m {
                MemberX::Alias(name, t) => {
                    let t = self.ty(t)?;
                    self.types.insert(format!("{}::{name}", c.name).into(), t);
                }
                MemberX::Class(inner) => self.class(inner)?,
                MemberX::Enum(e) => self.enumeration(e, Some(ix))?,
                MemberX::Inline(inner) => {
                    self.class(inner)?;
                    let t = self.types[&inner.name];
                    let k = self.t.class(t).unwrap_or(0);
                    let from = if c.union { start } else { *size };
                    let off = from.next_multiple_of(self.t.align(t));
                    let fields = self.classes[k as usize].fields.clone();
                    for f in fields {
                        self.classes[ix as usize].fields.push(Field { off: f.off + off, hidden: *hidden, ..f });
                    }
                    *size = (*size).max(off + self.t.size(t));
                    *align = (*align).max(self.t.align(t));
                }
                MemberX::Field(v) if v.fixed => {
                    if self.classes[ix as usize].statics.contains_key(&v.name) {
                        return fail(v.at, format!("redeclaration of '{}'", v.name));
                    }
                    let (ty, value) = self.type_of_var(v)?;
                    let at = self.reserve(self.t.size(ty), self.t.align(ty), 1, v.at)?;
                    let external = matches!(v.init, Init::None);
                    let g = Global { at, ty, value: None, order: 0, place: v.at, external };
                    self.classes[ix as usize].statics.insert(v.name.clone(), Sym::Var(g));
                    if !external {
                        let value = self.first_value(at, ty, v, value)?;
                        if let Some(Sym::Var(g)) = self.classes[ix as usize].statics.get_mut(&v.name) {
                            g.value = value;
                        }
                    }
                }
                MemberX::Field(v) => {
                    let (ty, _) = self.type_of_var(v)?;
                    self.complete(ty, v.at)?;
                    if self.classes[ix as usize].fields.iter().any(|f| f.name == v.name) {
                        return fail(v.at, format!("redeclaration of '{}'", v.name));
                    }
                    let from = if c.union { start } else { *size };
                    let off = from.next_multiple_of(self.t.align(ty));
                    if off as usize > MOST_DATA {
                        return Err(array_error(v.at));
                    }
                    self.classes[ix as usize].fields.push(Field { name: v.name.clone(), ty, off, hidden: *hidden, from: (c.clone(), n) });
                    *size = (*size).max(off + self.t.size(ty));
                    *align = (*align).max(self.t.align(ty));
                }
                MemberX::Func(f) => self.method(f, ix, *hidden)?,
            }
        }
        Ok(())
    }

    fn func(&mut self, x: &Rc<FuncX>, class: Option<u32>) -> R<Func> {
        let ret = match &x.ret.k {
            Tx::Auto => return fail(x.at, format!("Functions that return 'auto' are not available in the browser demo. {NOT_HERE}")),
            _ => self.ty(&x.ret)?,
        };
        if self.t.array(ret).is_some() || matches!(self.t.kind(ret), Kind::Func(..)) {
            return fail(x.at, format!("'{}' declared as function returning an array or a function", x.name));
        }
        let params = x.params.iter().map(|p| self.param(&p.ty)).collect::<R<Vec<_>>>()?;
        let ino = self.files.get(x.at.file as usize).is_some_and(|f| f.ends_with(".ino"));
        let native = match &x.native {
            Some(n) => Some(Native::by_name(n).ok_or(Fail { at: x.at, message: format!("no native {n}") })?),
            None => None,
        };
        Ok(Func {
            name: x.name.clone(), class, role: x.role, ret, params, defaults: x.params.iter().map(|p| p.default.clone()).collect(), body: x.body.is_some().then(|| x.clone()),
            auto: None, native, fixed: x.fixed, steady: x.steady, explicit: x.explicit, variadic: x.variadic, deleted: x.deleted, hidden: false, pure: x.pure, slot: None,
            // The Arduino builder declares the functions of .ino files ahead.
            order: if ino { 0 } else { x.order }, at: x.at, queued: false,
        })
    }

    fn method(&mut self, x: &Rc<FuncX>, class: u32, hidden: bool) -> R<()> {
        let mut f = self.func(x, Some(class))?;
        f.hidden = hidden;
        let c = class as usize;
        if f.role == Role::Constructor {
            let same = self.classes[c].makers.iter().any(|m| self.funcs[*m].params == f.params);
            if same {
                return fail(x.at, format!("'{0}::{0}' cannot be overloaded with itself", x.name));
            }
            if f.params.first().is_some_and(|p| self.t.class(*p) == Some(class)) && f.defaults.iter().skip(1).all(Option::is_some) {
                // To pass the object it would need a copy, for which it calls itself.
                return fail(x.at, format!("invalid constructor; you probably meant '{0} (const {0}&)'", x.name));
            }
            let id = self.add(f);
            self.classes[c].makers.push(id);
            return Ok(());
        }
        let name: Name = if f.role == Role::Destructor { "~".into() } else { x.name.clone() };
        // One that a base has as virtual is replaced.
        let slot = self.classes[c].table.iter().position(|o| {
            let o = &self.funcs[*o];
            let n: &str = if o.role == Role::Destructor { "~" } else { &o.name };
            *n == *name && o.params == f.params && o.steady == f.steady
        });
        if x.over && slot.is_none() {
            return fail(x.at, format!("'{}' marked 'override', but does not override", x.name));
        }
        if let Some(old) = self.classes[c].funcs.get(&name)
            && old.iter().any(|o| self.funcs[*o].params == f.params && self.funcs[*o].steady == f.steady)
        {
            return fail(x.at, format!("'{}' cannot be overloaded with itself", x.name));
        }
        let virt = x.virt || x.pure || slot.is_some();
        let role = f.role;
        let id = self.add(f);
        if virt {
            let table = &mut self.classes[c].table;
            let slot = slot.unwrap_or(table.len());
            if slot == table.len() {
                table.push(id);
            }
            table[slot] = id;
            self.funcs[id].slot = Some(slot as u16);
        }
        if role == Role::Destructor {
            self.classes[c].ender = Some(id);
        }
        self.classes[c].funcs.entry(name).or_default().push(id);
        Ok(())
    }

    fn declare(&mut self, x: &Rc<FuncX>) -> R<()> {
        if let Some(owner) = &x.owner {
            let Some(c) = self.types.get(owner).and_then(|t| self.t.class(*t)) else { return fail(x.at, format!("'{owner}' has not been declared")) };
            let outer = self.f.class.replace(c);
            let f = self.func(x, Some(c));
            self.f.class = outer;
            let f = f?;
            let class = &self.classes[c as usize];
            let list = match x.role {
                Role::Constructor => class.makers.clone(),
                Role::Destructor => class.ender.into_iter().collect(),
                Role::Plain => class.funcs.get(&x.name).cloned().unwrap_or_default(),
            };
            let Some(id) = list.iter().copied().find(|i| self.funcs[*i].params == f.params && self.funcs[*i].steady == f.steady) else {
                let what = if x.role == Role::Destructor { format!("~{}", x.name) } else { x.name.to_string() };
                return fail(x.at, if list.is_empty() {
                    format!("no declaration of '{owner}::{what}' in class '{owner}'")
                } else {
                    format!("no declaration matches '{owner}::{what}'. The class has: {}", list.iter().map(|i| self.signature(*i)).collect::<Vec<_>>().join(", "))
                });
            };
            if self.funcs[id].body.is_some() {
                return fail(x.at, format!("redefinition of '{owner}::{}'", x.name));
            }
            if self.funcs[id].ret != f.ret {
                return fail(x.at, format!("'{owner}::{}' is declared in the class with another return type", x.name));
            }
            let old = &mut self.funcs[id];
            (old.body, old.at, old.order) = (f.body, f.at, f.order);
            for (d, new) in old.defaults.iter_mut().zip(f.defaults) {
                *d = d.take().or(new);
            }
            return Ok(());
        }
        let f = self.func(x, None)?;
        let old = match self.globals.get(&x.name) {
            None | Some(Sym::Broken) => Vec::new(),
            Some(Sym::Funcs(list)) => list.clone(),
            Some(_) => return fail(x.at, format!("'{}' redeclared as different kind of entity", x.name)),
        };
        if let Some(id) = old.iter().copied().find(|i| self.funcs[*i].params == f.params) {
            let o = &self.funcs[id];
            if o.at.file >= self.own && f.at.file < self.own {
                if f.body.is_none() {
                    return Ok(());
                }
                return fail(x.at, format!("'{}' is already a function of the Arduino library. Choose another name.", x.name));
            }
            if o.ret != f.ret {
                return fail(x.at, format!("ambiguating new declaration of '{}': it is declared on line {} with another return type", x.name, o.at.line + 1));
            }
            if f.body.is_some() {
                if o.body.is_some() {
                    return fail(x.at, format!("redefinition of '{}'. It is defined on line {} already.", self.signature(id), o.at.line + 1));
                }
                let o = &mut self.funcs[id];
                (o.body, o.at) = (f.body, f.at);
                for (d, new) in o.defaults.iter_mut().zip(f.defaults) {
                    *d = d.take().or(new);
                }
            }
            return Ok(());
        }
        let id = self.add(f);
        match self.globals.entry(x.name.clone()).or_insert(Sym::Broken) {
            Sym::Funcs(list) => list.push(id),
            s => *s = Sym::Funcs(vec![id]),
        }
        Ok(())
    }

    pub fn enumeration(&mut self, e: &Rc<EnumX>, class: Option<u32>) -> R<()> {
        if self.types.contains_key(&e.name) && !self.local() {
            return fail(e.at, format!("multiple definition of 'enum {}'", e.name));
        }
        let mut under = match &e.under {
            Some(t) => self.ty(t)?,
            None => Ty::INT,
        };
        if !self.t.is_whole(under) {
            return fail(e.at, "underlying type of an enum must be an integral type");
        }
        let ix = self.t.enums.len() as u32;
        self.t.enums.push(Shape { name: e.name.clone(), size: 4, align: 4, base: None, under, scoped: e.scoped, complete: true });
        let t = self.t.of(Kind::Enum(ix));
        self.types.insert(e.name.clone(), t);
        let mut next = 0u64;
        for (at, name, v) in &e.items {
            if let Some(v) = v {
                next = match self.constant(v)? {
                    Some(v) => v,
                    None => return fail(v.at, format!("enumerator value for '{name}' is not an integer constant")),
                };
            }
            if e.under.is_none() && !e.scoped && next as i64 > i64::from(i32::MAX) {
                under = Ty::UINT;
                self.t.enums[ix as usize].under = under;
            }
            let full: Name = format!("{}::{name}", e.name).into();
            if self.globals.insert(full, Sym::Const(t, next)).is_some() && !self.local() {
                return fail(*at, format!("redefinition of '{name}'"));
            }
            if !e.scoped {
                if let Some(c) = class {
                    self.classes[c as usize].statics.insert(name.clone(), Sym::Const(t, next));
                } else if self.local() {
                    self.f.vars.push(Var { name: name.clone(), place: Place::Global(0), ty: t.steady(), value: Some(next) });
                } else {
                    self.free(name, *at)?;
                    self.globals.insert(name.clone(), Sym::Const(t, next));
                }
            }
            next = next.wrapping_add(1);
        }
        Ok(())
    }

    /// Whether a global name can be used once more.
    fn free(&self, name: &Name, at: Pos) -> R<()> {
        match self.globals.get(name) {
            None => Ok(()),
            Some(Sym::Funcs(f)) if self.funcs[f[0]].at.file >= self.own => fail(at, format!("'{name}' is already a function of the Arduino library. Choose another name.")),
            Some(Sym::Funcs(_)) => fail(at, format!("'{name}' redeclared as different kind of entity")),
            Some(Sym::Var(g)) if g.place.file >= self.own => fail(at, format!("'{name}' is already an object of the Arduino library. Choose another name.")),
            Some(Sym::Var(g)) => fail(at, format!("redefinition of '{name}'. It is defined on line {} already.", g.place.line + 1)),
            Some(_) => fail(at, format!("redeclaration of '{name}'")),
        }
    }

    /// The type of a variable, for which `auto` and `[]` need its value.
    pub fn type_of_var(&mut self, v: &VarX) -> R<(Ty, Option<()>)> {
        let value = match &v.init {
            Init::Value(e) => Some(e),
            Init::Args(a) if a.len() == 1 => Some(&a[0]),
            _ => None,
        };
        fn auto(x: &TypeX) -> bool {
            match &x.k {
                Tx::Auto => true,
                Tx::Const(x) | Tx::Ptr(x) | Tx::Ref(x) => auto(x),
                _ => false,
            }
        }
        let ty = if auto(&v.ty) {
            let Some(e) = value else { return fail(v.at, format!("declaration of 'auto {}' has no initializer", v.name)) };
            if matches!(e.k, Ex::List(_)) {
                return fail(v.at, "'auto' cannot take its type from a list in braces here.");
            }
            let got = self.dry(|g| g.expr(e))?;
            let mut t = self.decayed(&got, e.at)?;
            if t.plain() == Ty::VOID {
                return fail(e.at, format!("'{}' would have type 'void'", v.name));
            }
            let whole = got.ty;
            fn build(g: &mut Gen, x: &TypeX, t: Ty, whole: Ty) -> Ty {
                match &x.k {
                    Tx::Const(x) => build(g, x, t, whole).steady(),
                    Tx::Ref(x) => {
                        let inner = if matches!(x.k, Tx::Const(_)) { whole.steady() } else { whole };
                        g.t.of(Kind::Ref(inner))
                    }
                    _ => t,
                }
            }
            if !matches!(v.ty.k, Tx::Ref(_)) {
                t = t.plain();
            }
            build(self, &v.ty, t, whole)
        } else if let Tx::Array(inner, None) = &v.ty.k {
            let e = self.ty(inner)?;
            let n = match value.map(|v| &v.k) {
                Some(Ex::Text(t)) => t.len() as u32 + 1,
                Some(Ex::List(items)) if matches!(items[..], [(None, Expr { k: Ex::Text(_), .. })]) && self.t.size(e) == 1 => match &items[0].1.k {
                    Ex::Text(t) => t.len() as u32 + 1,
                    _ => 0,
                },
                Some(Ex::List(items)) => {
                    let mut n = 0;
                    let mut i = 0;
                    while i < items.len() {
                        self.dry(|g| g.fill(e, Place::Frame(0), super::expr::Items::Named(items), &mut i))?;
                        n += 1;
                    }
                    n
                }
                _ => return fail(v.at, format!("array size missing in '{}'", v.name)),
            };
            self.array(e, n, v.at)?
        } else {
            self.ty(&v.ty)?
        };
        if ty.plain() == Ty::VOID {
            return fail(v.at, format!("variable or field '{}' declared void", v.name));
        }
        self.complete(ty, v.at)?;
        if let Kind::Func(..) = self.t.kind(ty) {
            return fail(v.at, format!("'{}' is a function here, not a variable. A pointer to one is written void (*{})().", v.name, v.name));
        }
        if let Some(c) = self.t.class(ty) {
            self.solid(c, v.at)?;
        }
        Ok((ty, None))
    }
    /// Classes with functions that have no body cannot have objects.
    pub fn solid(&self, c: u32, at: Pos) -> R<()> {
        match self.classes[c as usize].table.iter().find(|f| self.funcs[**f].pure) {
            Some(f) => fail(at, format!("cannot make an object of abstract type '{}', because its function '{}' has no body", self.t.classes[c as usize].name, self.signature(*f))),
            None => Ok(()),
        }
    }

    fn global(&mut self, v: &VarX) -> R<()> {
        if let Some(owner) = &v.owner {
            let Some(c) = self.types.get(owner).and_then(|t| self.t.class(*t)) else { return fail(v.at, format!("'{owner}' has not been declared")) };
            let Some(Sym::Var(g)) = self.classes[c as usize].statics.get(&v.name).cloned() else {
                return fail(v.at, format!("'{}' is not a static member of 'class {owner}'", v.name));
            };
            if !g.external {
                return fail(v.at, format!("redefinition of '{owner}::{}'", v.name));
            }
            let outer = self.f.class.replace(c);
            let value = self.first_value(g.at, g.ty, v, None);
            self.f.class = outer;
            let value = value?;
            if let Some(Sym::Var(g)) = self.classes[c as usize].statics.get_mut(&v.name) {
                (g.external, g.value) = (false, value);
            }
            return Ok(());
        }
        let external = v.external && matches!(v.init, Init::None);
        let known = match self.globals.get(&v.name) {
            Some(Sym::Var(g)) if g.external || external => Some(g.clone()),
            _ => None,
        };
        if known.is_none() {
            self.free(&v.name, v.at)?;
        }
        self.f.order = v.order;
        let (ty, _) = self.type_of_var(v)?;
        let g = match known {
            Some(g) if g.ty != ty => return fail(v.at, format!("conflicting declaration of '{}'", v.name)),
            Some(g) if external => {
                debug_assert!(g.ty == ty);
                return Ok(());
            }
            Some(g) => g,
            None => {
                let at = self.reserve(self.t.size(ty), self.t.align(ty), 1, v.at)?;
                if v.kept {
                    self.kept.push((at, self.t.size(ty)));
                }
                Global { at, ty, value: None, order: v.order, place: v.at, external }
            }
        };
        let at = g.at;
        self.globals.insert(v.name.clone(), Sym::Var(Global { external, place: v.at, ..g }));
        if !external {
            let value = self.first_value(at, ty, v, None)?;
            if let Some(Sym::Var(g)) = self.globals.get_mut(&v.name) {
                g.value = value;
            }
        }
        Ok(())
    }

    /// Creates a variable that lives as long as the sketch. Returns its value if that is known
    /// and stays.
    fn first_value(&mut self, at: u32, ty: Ty, v: &VarX, _: Option<()>) -> R<Option<u64>> {
        self.f.pos = v.at;
        let count = self.f.ops.len();
        if self.t.is_ref(ty) {
            let p = self.reference(ty, v)?;
            let r = self.address(p, None);
            self.emit(Op::Put { c: Cell::U32, a: r, at });
        } else {
            self.initialize(ty, Place::Global(at), &v.init, v.at)?;
        }
        self.end_temps(0)?;
        if self.f.ops.len() == count {
            // Nothing can write to it from now on.
            if ty.is_const() || self.t.array(ty).is_some_and(|a| a.0.is_const()) {
                let size = self.t.size(ty) as usize;
                self.open[at as usize..at as usize + size].fill(2);
            }
            if ty.is_const() && self.t.is_scalar(ty) {
                return Ok(Some(self.peek_image(at, self.t.cell(ty))));
            }
        } else if v.constexpr {
            return fail(v.at, format!("The value of the constexpr '{}' is not known while compiling.", v.name));
        }
        Ok(None)
    }
    fn peek_image(&self, at: u32, c: Cell) -> u64 {
        let mut b = [0; 8];
        let n = c.size() as usize;
        b[..n].copy_from_slice(&self.image[at as usize..at as usize + n]);
        let v = u64::from_le_bytes(b);
        match c {
            Cell::S8 => conv(Conv::S8, v),
            Cell::S16 => conv(Conv::S16, v),
            Cell::S32 => conv(Conv::S32, v),
            _ => v,
        }
    }

    // ---- Functions ----

    fn begin(&mut self, class: Option<u32>) {
        self.f = State { class, ..State::default() };
        self.f.scopes.push(Scope { vars: 0, drops: Vec::new(), next: 0 });
    }

    /// Adds what is compiled to the program.
    fn finish(&mut self, id: usize) {
        let base = self.ops.len() as u32;
        let mut f = std::mem::take(&mut self.f);
        let mut entry = base;
        // What may or may not exist starts as not existing.
        if !f.flags.is_empty() {
            entry = base + f.ops.len() as u32;
            let r = f.regs as Reg;
            f.regs += 1;
            f.ops.push(Op::Int { d: r, v: 0 });
            for off in &f.flags {
                f.ops.push(Op::PutF { c: Cell::U8, a: r, off: *off });
            }
            f.ops.push(Op::Jump { to: 0 });
            f.places.resize(f.ops.len(), f.pos);
        }
        for op in &mut f.ops {
            if let Some(to) = target(op) {
                *to += base;
            }
        }
        self.ops.append(&mut f.ops);
        self.places.append(&mut f.places);
        self.done[id] = Some(Code {
            entry, regs: f.regs.max(1), frame: f.frame.next_multiple_of(8), fences: f.fences,
        });
    }

    pub fn function(&mut self, id: usize) -> R<()> {
        let f = self.funcs[id].clone();
        let class = f.class;
        self.begin(class);
        self.f.name = Some(match class {
            Some(c) => format!("{}::{}", self.t.classes[c as usize].name, f.name).into(),
            None => f.name.clone(),
        });
        self.f.order = if f.auto.is_some() { u32::MAX } else { f.body.as_ref().map_or(0, |b| b.order) };
        self.f.pos = f.at;
        self.f.ret = Some(f.ret);
        if let Some(b) = &f.body {
            let mut names = HashSet::new();
            Pointed { g: self, out: &mut names }.block(b.body.as_deref().unwrap_or(&[]));
            for s in &b.starts {
                Pointed { g: self, out: &mut names }.args(&s.name, &s.args, true);
            }
            self.f.pointed = names;
        }
        if self.t.class(f.ret).is_some() {
            self.f.to = Some(self.reg()?);
        }
        if let Some(c) = class
            && !f.fixed
        {
            let t = self.t.of(Kind::Class(c));
            self.f.this = Some((self.reg()?, if f.steady { t.steady() } else { t }));
        }
        let regs = f.params.iter().map(|_| self.reg()).collect::<R<Vec<_>>>()?;
        if let Some(b) = &f.body {
            for ((p, t), r) in b.params.iter().zip(&f.params).zip(&regs) {
                if self.f.vars.iter().any(|v| v.name == p.name && !v.name.is_empty()) {
                    return fail(p.at, format!("redefinition of parameter '{}'", p.name));
                }
                let (place, ty) = if self.t.is_ref(*t) || self.t.class(*t).is_some() {
                    self.complete(*t, p.at)?;
                    (Place::Ptr(*r, 0), self.t.target(*t))
                } else if self.f.pointed.contains(&p.name) {
                    let place = Place::Frame(self.memory(self.t.size(*t), self.t.align(*t), p.at)?);
                    self.store(place, *t, *r);
                    (place, *t)
                } else {
                    (Place::Reg(*r), *t)
                };
                self.f.vars.push(Var { name: p.name.clone(), place, ty, value: None });
            }
        }
        match f.auto {
            Some(a) => self.write_auto(a, class.unwrap_or(0), regs.first().copied())?,
            None => {
                let body = f.body.clone();
                let Some(b) = body else { return Ok(()) };
                if f.role == Role::Constructor {
                    self.make_members(class.unwrap_or(0), &b.starts, b.at)?;
                }
                self.block(b.body.as_deref().unwrap_or(&[]))?;
                if f.role == Role::Destructor {
                    // `return` in a destructor skips this; its fields then only leak.
                    self.end_members(class.unwrap_or(0))?;
                }
            }
        }
        let zero = self.reg()?;
        self.emit(Op::Int { d: zero, v: 0 });
        self.emit(Op::Return { a: zero });
        self.finish(id);
        Ok(())
    }

    /// Compiles a lambda in the middle of another function.
    pub fn lambda(&mut self, x: &Rc<FuncX>) -> R<usize> {
        if let Some((known, id)) = self.lambdas.get(&x.at)
            && Rc::ptr_eq(known, x)
        {
            return Ok(*id);
        }
        let auto = matches!(x.ret.k, Tx::Auto);
        let mut f = self.func(&Rc::new(FuncX {
            at: x.at, name: x.name.clone(), owner: None, role: Role::Plain, ret: TypeX { at: x.at, k: Tx::Known(Ty::VOID) }, params: Vec::new(), variadic: false, body: None,
            starts: Vec::new(), fixed: true, virt: false, pure: false, steady: false, explicit: false, deleted: false, over: false, native: None, order: x.order,
        }), None)?;
        f.params = x.params.iter().map(|p| self.param(&p.ty)).collect::<R<Vec<_>>>()?;
        f.defaults = vec![None; f.params.len()];
        f.body = Some(x.clone());
        if !auto {
            f.ret = self.ty(&x.ret)?;
        } else if let Some(e) = first_return(x.body.as_deref().unwrap_or(&[])) {
            // The type of what it returns, with its parameters in sight.
            f.ret = self.dry(|g| {
                for (p, t) in x.params.iter().zip(&f.params) {
                    let ty = g.t.target(*t);
                    g.f.vars.push(Var { name: p.name.clone(), place: Place::Frame(0), ty, value: None });
                }
                let v = g.expr(e)?;
                g.decayed(&v, e.at)
            }).unwrap_or(Ty::INT).plain();
        }
        f.queued = true;
        let id = self.add(f);
        let around: Vec<Name> = self.f.vars.iter().map(|v| v.name.clone()).collect();
        let outer = std::mem::take(&mut self.f);
        let before = std::mem::replace(&mut self.around, around);
        let r = self.function(id);
        self.f = outer;
        self.around = before;
        r?;
        self.lambdas.insert(x.at, (x.clone(), id));
        Ok(id)
    }

    /// Runs `f` for what it finds out, and forgets the code it made.
    pub fn dry<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let s = &self.f;
        let (ops, next, regs, frame, fences, vars, temps, flags, early, maybe) =
            (s.ops.len(), s.next, s.regs, s.frame, s.fences, s.vars.len(), s.temps.len(), s.flags.len(), s.early, s.maybe);
        let wanted = self.wanted.len();
        // Not into the image either.
        self.f.early = false;
        let r = f(self);
        let s = &mut self.f;
        s.ops.truncate(ops);
        s.places.truncate(ops);
        s.vars.truncate(vars);
        s.temps.truncate(temps);
        s.flags.truncate(flags);
        (s.next, s.regs, s.frame, s.fences, s.early, s.maybe) = (next, regs, frame, fences, early, maybe);
        self.wanted.truncate(wanted);
        r
    }

    // ---- Code ----

    pub fn emit(&mut self, op: Op) -> usize {
        self.f.ops.push(op);
        self.f.places.push(self.f.pos);
        self.f.ops.len() - 1
    }
    pub fn here(&self) -> u32 {
        self.f.ops.len() as u32
    }
    /// Lets jumps go to the next operation.
    pub fn land(&mut self, jumps: &[usize]) {
        let here = self.here();
        for j in jumps {
            if let Some(to) = target(&mut self.f.ops[*j]) {
                *to = here;
            }
        }
    }
    pub fn regs(&mut self, n: u32) -> R<Reg> {
        let r = self.f.next;
        self.f.next += n;
        self.f.regs = self.f.regs.max(self.f.next);
        if self.f.next > 4000 {
            return fail(self.f.pos, "This function has too many variables. Split it into smaller ones.");
        }
        Ok(r as Reg)
    }
    pub fn reg(&mut self) -> R<Reg> {
        self.regs(1)
    }
    pub fn memory(&mut self, size: u32, align: u32, at: Pos) -> R<u32> {
        let off = self.f.frame.next_multiple_of(align.max(1));
        self.f.frame = off + size;
        if self.f.frame > super::vm::STACK / 2 {
            return fail(at, format!("The local variables of this function need more than {} kB. Make large arrays global.", super::vm::STACK / 2048));
        }
        Ok(off)
    }

    // ---- Statements ----

    fn open_scope(&mut self) {
        let s = Scope { vars: self.f.vars.len(), drops: Vec::new(), next: self.f.next };
        self.f.scopes.push(s);
    }
    fn close_scope(&mut self) -> R<()> {
        let Some(s) = self.f.scopes.last() else { return Ok(()) };
        let drops = s.drops.clone();
        for d in drops.iter().rev() {
            self.drop_value(d)?;
        }
        if let Some(s) = self.f.scopes.pop() {
            self.f.vars.truncate(s.vars);
            self.f.next = s.next;
        }
        Ok(())
    }
    /// Destroys what the blocks from `depth` on have created, which goes on existing for
    /// the code behind.
    fn leave(&mut self, depth: usize) -> R<()> {
        let drops: Vec<Drop> = self.f.scopes[depth..].iter().flat_map(|s| s.drops.iter().copied()).collect();
        for d in drops.iter().rev() {
            self.drop_value(d)?;
        }
        Ok(())
    }

    fn block(&mut self, list: &[Stmt]) -> R<()> {
        self.open_scope();
        for s in list {
            let r = self.statement(s);
            self.note(r);
        }
        self.close_scope()
    }
    fn scoped(&mut self, s: &Stmt) -> R<()> {
        self.open_scope();
        let r = self.statement(s);
        self.note(r);
        self.close_scope()
    }

    /// Jumps that are taken when the condition is not true.
    fn test(&mut self, t: &Test) -> R<Vec<usize>> {
        match t {
            Test::Expr(e) => self.condition(e, false),
            Test::Var(v) => {
                self.variable(v)?;
                let Some(var) = self.f.vars.last() else { return Ok(Vec::new()) };
                let v = Val { ty: var.ty, k: K::At(var.place) };
                self.jump(&v, false)
            }
        }
    }
    /// The same for an expression, with everything it leaves behind destroyed either way.
    fn condition(&mut self, e: &Expr, on: bool) -> R<Vec<usize>> {
        self.f.pos = e.at;
        let (next, temps) = (self.f.next, self.f.temps.len());
        let clean = self.dry(|g| {
            g.jump_if(e, on)?;
            Ok(g.f.temps.len() == temps)
        })?;
        if clean {
            let r = self.jump_if(e, on)?;
            self.f.next = next;
            return Ok(r);
        }
        let v = self.expr(e)?;
        let b = self.truth(&v, e.at)?;
        let kept = self.reg()?;
        let r = self.value(&b, Some(kept))?;
        self.f.next = u32::from(kept) + 1;
        if r != kept {
            self.emit(Op::Move { d: kept, a: r });
        }
        self.end_temps(temps)?;
        self.f.next = next;
        Ok(vec![self.emit(if on { Op::IfTrue { a: kept, to: 0 } } else { Op::IfFalse { a: kept, to: 0 } })])
    }

    /// An expression whose value nobody needs.
    fn effect(&mut self, e: &Expr) -> R<()> {
        self.f.pos = e.at;
        let (next, temps) = (self.f.next, self.f.temps.len());
        match &e.k {
            Ex::Step { up, e: inner, .. } => {
                self.step(*up, false, inner, e.at)?;
            }
            _ => {
                let v = self.expr(e)?;
                if matches!(v.k, K::Funcs(_) | K::Method(..)) {
                    return fail(e.at, "This names a function without calling it. Parentheses () are missing.");
                }
            }
        }
        self.end_temps(temps)?;
        self.f.next = next;
        Ok(())
    }

    pub fn statement(&mut self, s: &Stmt) -> R<()> {
        self.f.pos = s.at;
        match &s.k {
            St::Empty => {}
            St::Expr(e) => self.effect(e)?,
            St::Vars(list) => {
                for v in list {
                    let r = self.variable(v);
                    if r.is_err() && !self.f.vars.iter().any(|o| o.name == v.name) {
                        // So that its uses are not reported as well.
                        self.f.vars.push(Var { name: v.name.clone(), place: Place::Nowhere, ty: Ty::INT, value: None });
                    }
                    self.note(r);
                }
            }
            St::Class(c) => {
                let old = self.types.get(&c.name).copied();
                self.types.remove(&c.name);
                let r = self.class(c);
                if r.is_err() && let Some(old) = old {
                    self.types.insert(c.name.clone(), old);
                }
                r?;
                for f in self.classes.last().map(|c| c.makers.clone()).unwrap_or_default() {
                    self.want(f);
                }
            }
            St::Enum(e) => self.enumeration(e, None)?,
            St::Alias(name, t) => {
                let t = self.ty(t)?;
                self.types.insert(name.clone(), t);
            }
            St::Block(list) => self.block(list)?,
            St::If(first, test, then, other) => {
                self.open_scope();
                if let Some(first) = first {
                    self.statement(first)?;
                }
                let no = self.test(test);
                let no = match no {
                    Ok(no) => no,
                    Err(e) => {
                        self.note(Err(e));
                        Vec::new()
                    }
                };
                self.scoped(then)?;
                match other {
                    Some(other) => {
                        let over = self.emit(Op::Jump { to: 0 });
                        self.land(&no);
                        self.scoped(other)?;
                        self.land(&[over]);
                    }
                    None => self.land(&no),
                }
                self.close_scope()?;
            }
            St::While(test, body) => {
                // The condition is at the end, so that each round has one jump. One with a
                // variable is at the start, because the body can see that.
                if let Test::Expr(e) = test {
                    let first = self.emit(Op::Jump { to: 0 });
                    let top = self.here();
                    self.run_loop(body)?;
                    let l = self.f.loops.pop();
                    let (breaks, goes) = l.map_or((Vec::new(), None), |l| (l.breaks, l.goes));
                    self.land(&goes.unwrap_or_default());
                    self.land(&[first]);
                    let r = self.condition(e, true);
                    self.back(r, top)?;
                    self.land(&breaks);
                    return Ok(());
                }
                let top = self.here();
                self.open_scope();
                let no = self.test(test)?;
                self.f.loops.push(Loop { breaks: Vec::new(), goes: Some(Vec::new()), scopes: self.f.scopes.len() });
                self.scoped(body)?;
                let l = self.f.loops.pop();
                let (breaks, goes) = l.map_or((Vec::new(), None), |l| (l.breaks, l.goes));
                self.land(&goes.unwrap_or_default());
                self.close_scope()?;
                self.emit(Op::Jump { to: top });
                self.land(&no);
                self.land(&breaks);
            }
            St::Do(body, e) => {
                let top = self.here();
                self.run_loop(body)?;
                let l = self.f.loops.pop();
                let (breaks, goes) = l.map_or((Vec::new(), None), |l| (l.breaks, l.goes));
                self.land(&goes.unwrap_or_default());
                let r = self.condition(e, true);
                self.back(r, top)?;
                self.land(&breaks);
            }
            St::For(first, test, next, body) => {
                self.open_scope();
                if let Some(first) = first {
                    self.statement(first)?;
                }
                let begin = self.emit(Op::Jump { to: 0 });
                let top = self.here();
                self.run_loop(body)?;
                let l = self.f.loops.pop();
                let (breaks, goes) = l.map_or((Vec::new(), None), |l| (l.breaks, l.goes));
                self.land(&goes.unwrap_or_default());
                if let Some(next) = next {
                    let r = self.effect(next);
                    self.note(r);
                }
                self.land(&[begin]);
                match test {
                    None => {
                        self.emit(Op::Jump { to: top });
                    }
                    Some(Test::Expr(e)) => {
                        let r = self.condition(e, true);
                        self.back(r, top)?;
                    }
                    Some(Test::Var(v)) => return fail(v.at, "A variable cannot be declared in the condition of a for loop here. Declare it in the body."),
                }
                self.land(&breaks);
                self.close_scope()?;
            }
            St::Each(v, over, body) => self.each(v, over, body)?,
            St::Switch(test, body) => self.switch(test, body, s.at)?,
            St::Case(_) => return fail(s.at, "case label not within a switch statement, or inside another block of it"),
            St::Break => {
                let Some(depth) = self.f.loops.last().map(|l| l.scopes) else { return fail(s.at, "break statement not within loop or switch") };
                self.leave(depth)?;
                let j = self.emit(Op::Jump { to: 0 });
                if let Some(l) = self.f.loops.last_mut() {
                    l.breaks.push(j);
                }
            }
            St::Continue => {
                let Some(ix) = self.f.loops.iter().rposition(|l| l.goes.is_some()) else { return fail(s.at, "continue statement not within a loop") };
                self.leave(self.f.loops[ix].scopes)?;
                let j = self.emit(Op::Jump { to: 0 });
                self.f.loops[ix].goes.get_or_insert_default().push(j);
            }
            St::Return(e) => self.return_value(e.as_ref(), s.at)?,
        }
        Ok(())
    }
    /// The body, with a loop around it that the caller takes away.
    fn run_loop(&mut self, body: &Stmt) -> R<()> {
        self.f.loops.push(Loop { breaks: Vec::new(), goes: Some(Vec::new()), scopes: self.f.scopes.len() });
        self.scoped(body)
    }
    fn back(&mut self, jumps: R<Vec<usize>>, top: u32) -> R<()> {
        match jumps {
            Ok(list) => {
                for j in list {
                    if let Some(to) = target(&mut self.f.ops[j]) {
                        *to = top;
                    }
                }
            }
            Err(e) => self.note(Err(e)),
        }
        Ok(())
    }

    fn return_value(&mut self, e: Option<&Expr>, at: Pos) -> R<()> {
        let ret = self.f.ret.unwrap_or(Ty::VOID);
        let next = self.f.next;
        let temps = self.f.temps.len();
        let mut result = None;
        match e {
            None if ret != Ty::VOID => return fail(at, format!("return-statement with no value, in function returning '{}'", self.t.name(ret))),
            None => {}
            Some(e) if ret == Ty::VOID => {
                let v = self.expr(e)?;
                if v.ty.plain() != Ty::VOID {
                    return fail(e.at, "return-statement with a value, in function returning 'void'");
                }
            }
            Some(e) if self.t.is_ref(ret) => {
                let p = self.bind(ret, e)?;
                result = Some(self.address(p, None));
            }
            Some(e) => match self.f.to {
                Some(to) => self.start_with(ret, Place::Ptr(to, 0), e)?,
                None => {
                    let r = self.reg()?;
                    let v = self.convert_expr(e, ret, Some(r), "return")?;
                    let got = self.value(&v, Some(r))?;
                    result = Some(got);
                }
            },
        }
        // Kept while destructors run.
        if let Some(r) = result {
            self.f.next = self.f.next.max(u32::from(r) + 1);
            let drops = self.f.temps.len() > temps || self.f.scopes.iter().any(|s| !s.drops.is_empty());
            if drops {
                let kept = self.reg()?;
                self.emit(Op::Move { d: kept, a: r });
                result = Some(kept);
            }
        }
        self.end_temps(temps)?;
        self.leave(0)?;
        let a = match result {
            Some(r) => r,
            None => {
                let r = self.reg()?;
                self.emit(Op::Int { d: r, v: 0 });
                r
            }
        };
        self.emit(Op::Return { a });
        self.f.next = next;
        Ok(())
    }

    fn variable(&mut self, v: &VarX) -> R<()> {
        self.f.pos = v.at;
        let scope = self.f.scopes.last().map_or(0, |s| s.vars);
        if self.f.vars[scope..].iter().any(|o| o.name == v.name) {
            return fail(v.at, format!("redeclaration of '{}'", v.name));
        }
        if v.external {
            return fail(v.at, "extern inside a function is not available in the browser demo. Put it outside.");
        }
        let (ty, _) = self.type_of_var(v)?;
        let (size, align) = (self.t.size(ty), self.t.align(ty));
        let temps = self.f.temps.len();
        // Constant tables need no time to be filled in.
        let table = self.t.array(ty).is_some_and(|a| a.0.is_const()) && matches!(v.init, Init::Value(_)) && !v.fixed;
        if v.fixed || table {
            let at = self.reserve(size, align, 1, v.at)?;
            let vars = self.f.vars.len();
            self.f.vars.push(Var { name: v.name.clone(), place: Place::Global(at), ty: self.t.target(ty), value: None });
            let (ops, next, frame) = (self.f.ops.len(), self.f.next, self.f.frame);
            let flag = self.reserve(1, 1, 1, v.at)?;
            if v.kept {
                self.kept.extend([(at, size), (flag, 1)]);
            }
            let r = self.reg()?;
            self.emit(Op::Get { c: Cell::U8, d: r, at: flag });
            let known = self.emit(Op::IfTrue { a: r, to: 0 });
            self.emit(Op::Int { d: r, v: 1 });
            self.emit(Op::Put { c: Cell::U8, a: r, at: flag });
            let count = self.f.ops.len();
            let early = std::mem::replace(&mut self.f.early, true);
            let r = self.first_value_local(at, ty, v, temps);
            self.f.early = early;
            r?;
            if self.t.is_ref(ty) {
                let r = self.regs(1)?;
                self.land(&[known]);
                self.emit(Op::Get { c: Cell::U32, d: r, at });
                self.f.vars[vars].place = Place::Ptr(r, 0);
                return Ok(());
            }
            if self.f.ops.len() == count {
                // It has its value from the start.
                self.f.ops.truncate(ops);
                self.f.places.truncate(ops);
                (self.f.next, self.f.frame) = (next, frame);
                if ty.is_const() && self.t.is_scalar(ty) {
                    self.f.vars[vars].value = Some(self.peek_image(at, self.t.cell(ty)));
                }
                return Ok(());
            }
            self.land(&[known]);
            self.f.next = next;
            if !table {
                return Ok(());
            }
            // Not constant after all, so it is an ordinary variable.
            self.f.ops.truncate(ops);
            self.f.places.truncate(ops);
            self.f.vars.truncate(vars);
            self.f.frame = frame;
        }
        if self.t.is_ref(ty) {
            let r = self.reg()?;
            let p = self.reference(ty, v)?;
            let a = self.address(p, Some(r));
            if a != r {
                self.emit(Op::Move { d: r, a });
            }
            self.f.next = u32::from(r) + 1;
            // What it refers to lives on with it.
            let kept = self.f.temps.split_off(temps);
            if let Some(s) = self.f.scopes.last_mut() {
                s.drops.extend(kept);
            }
            let ty = self.t.target(ty);
            self.f.vars.push(Var { name: v.name.clone(), place: Place::Ptr(r, 0), ty, value: None });
            return Ok(());
        }
        let scalar = self.t.is_scalar(ty);
        let place = if scalar && !self.f.pointed.contains(&v.name) {
            Place::Reg(self.reg()?)
        } else if self.t.array(ty).is_some() {
            let off = self.memory(size + 16, 8, v.at)? + 8;
            self.f.fences = true;
            self.emit(Op::Fence { off: off - 8, n: 8 });
            self.emit(Op::Fence { off: off + size, n: 8 });
            Place::Frame(off)
        } else {
            Place::Frame(self.memory(size, align, v.at)?)
        };
        // In sight of its own value, as in C++, for `Node *n = &n`-like tricks and `sizeof x`.
        self.f.vars.push(Var { name: v.name.clone(), place, ty, value: None });
        let next = self.f.next;
        let count = self.f.ops.len();
        self.initialize(ty, place, &v.init, v.at)?;
        if ty.is_const() && let ([Op::Int { v: c, .. }], Place::Reg(_)) = (&self.f.ops[count..], place) {
            let value = Some(i64::from(*c) as u64);
            if let Some(var) = self.f.vars.last_mut() {
                var.value = value;
            }
        }
        self.end_temps(temps)?;
        self.f.next = next;
        if self.needs_end(ty)
            && let Some(s) = self.f.scopes.last_mut()
        {
            s.drops.push(Drop { place, ty, flag: None });
        }
        Ok(())
    }
    fn first_value_local(&mut self, at: u32, ty: Ty, v: &VarX, temps: usize) -> R<()> {
        if self.t.is_ref(ty) {
            let p = self.reference(ty, v)?;
            let r = self.address(p, None);
            self.emit(Op::Put { c: Cell::U32, a: r, at });
        } else {
            self.initialize(ty, Place::Global(at), &v.init, v.at)?;
        }
        self.end_temps(temps)
    }
    /// What a new reference refers to.
    fn reference(&mut self, ty: Ty, v: &VarX) -> R<Place> {
        match &v.init {
            Init::Value(e) => self.bind(ty, e),
            Init::Args(a) if a.len() == 1 => self.bind(ty, &a[0]),
            _ => fail(v.at, format!("'{}' declared as reference but not initialized", v.name)),
        }
    }

    /// The array behind `for (int pin : {4, 5})`.
    fn listed(&mut self, items: &[(Option<Name>, Expr)], over: &Expr) -> R<Val> {
        let mut item = None;
        for (_, e) in items {
            if matches!(e.k, Ex::List(_)) {
                return fail(e.at, "The type of this list in braces is not clear. Write the type in front of it, or use an array.");
            }
            let got = self.dry(|g| g.expr(e))?;
            let t = self.decayed(&got, e.at)?.plain();
            match item {
                None => item = Some(t),
                Some(old) if old != t => {
                    return fail(e.at, format!("All values of this list need the same type, but this is '{}' after '{}'", self.t.name(t), self.t.name(old)));
                }
                _ => {}
            }
        }
        let Some(item) = item else { return fail(over.at, "This list is empty, so its type is not clear.") };
        let ty = self.array(item.steady(), items.len() as u32, over.at)?;
        let place = Place::Frame(self.memory(self.t.size(ty), self.t.align(ty), over.at)?);
        self.start_with(ty, place, over)?;
        if self.needs_end(ty)
            && let Some(s) = self.f.scopes.last_mut()
        {
            s.drops.push(Drop { place, ty, flag: None });
        }
        Ok(Val { ty, k: K::At(place) })
    }

    fn each(&mut self, v: &VarX, over: &Expr, body: &Stmt) -> R<()> {
        self.open_scope();
        let list = if let Ex::List(items) = &over.k { self.listed(items, over)? } else { self.expr(over)? };
        let kept = std::mem::take(&mut self.f.temps);
        if let Some(s) = self.f.scopes.last_mut() {
            s.drops.extend(kept);
        }
        let (p, end) = (self.reg()?, self.reg()?);
        let item = if let (Some((item, n)), Some(place)) = (self.t.array(list.ty), list.place()) {
            let size = self.t.size(item) * n;
            let a = self.address(place, Some(p));
            if a != p {
                self.emit(Op::Move { d: p, a });
            }
            let r = self.reg()?;
            self.emit(Op::Int { d: r, v: size as i32 });
            self.emit(Op::Calc(Calc::AddU, end, p, r));
            item
        } else if self.t.class(list.ty).is_some() && list.place().is_some() {
            let mut item = Ty::INT;
            for (name, r) in [("begin", p), ("end", end)] {
                let next = self.f.next;
                let got = self.call_method(&list, name, Vec::new(), over.at)?;
                let Some(t) = self.t.pointee(got.ty) else { return fail(over.at, format!("'{}' cannot be used in a range-based for loop", self.t.name(list.ty))) };
                item = t;
                let g = self.value(&got, Some(r))?;
                if g != r {
                    self.emit(Op::Move { d: r, a: g });
                }
                self.f.next = next;
            }
            item
        } else {
            return fail(over.at, format!("'begin' was not declared in this scope: a range-based for loop needs an array, and this has type '{}'", self.t.name(list.ty)));
        };
        let begin = self.emit(Op::Jump { to: 0 });
        let top = self.here();
        self.f.loops.push(Loop { breaks: Vec::new(), goes: Some(Vec::new()), scopes: self.f.scopes.len() });
        self.open_scope();
        let source = Val { ty: item, k: K::At(Place::Ptr(p, 0)) };
        let ty = match &v.ty.k {
            Tx::Auto => item.plain(),
            Tx::Const(x) if matches!(x.k, Tx::Auto) => item.steady(),
            Tx::Ref(x) if matches!(x.k, Tx::Auto) => self.t.of(Kind::Ref(item)),
            Tx::Ref(x) if matches!(&x.k, Tx::Const(y) if matches!(y.k, Tx::Auto)) => self.t.of(Kind::Ref(item.steady())),
            _ => self.ty(&v.ty)?,
        };
        if self.t.is_ref(ty) && self.t.target(ty).plain() == item.plain() {
            if item.is_const() && !self.t.target(ty).is_const() {
                return fail(v.at, format!("binding reference of type '{}' to '{}' discards qualifiers", self.t.name(ty), self.t.name(item)));
            }
            self.f.vars.push(Var { name: v.name.clone(), place: Place::Ptr(p, 0), ty: self.t.target(ty), value: None });
        } else {
            let ty = self.t.target(ty);
            let scalar = self.t.is_scalar(ty) && !self.f.pointed.contains(&v.name);
            let place = if scalar { Place::Reg(self.reg()?) } else { Place::Frame(self.memory(self.t.size(ty), self.t.align(ty), v.at)?) };
            self.start_with_value(ty, place, source, v.at)?;
            self.f.vars.push(Var { name: v.name.clone(), place, ty, value: None });
            if self.needs_end(ty)
                && let Some(s) = self.f.scopes.last_mut()
            {
                s.drops.push(Drop { place, ty, flag: None });
            }
        }
        self.scoped(body)?;
        // `continue` has destroyed the variable already, and goes behind that.
        self.close_scope()?;
        let l = self.f.loops.pop();
        let (breaks, goes) = l.map_or((Vec::new(), None), |l| (l.breaks, l.goes));
        self.land(&goes.unwrap_or_default());
        let size = self.t.size(item) as i32;
        let r = self.reg()?;
        self.emit(Op::Int { d: r, v: size });
        self.emit(Op::Calc(Calc::AddU, p, p, r));
        self.land(&[begin]);
        self.emit(Op::IfLt { a: p, b: end, to: top });
        self.land(&breaks);
        self.close_scope()
    }

    fn switch(&mut self, test: &Test, body: &[Stmt], at: Pos) -> R<()> {
        self.open_scope();
        let v = match test {
            Test::Expr(e) => self.expr(e)?,
            Test::Var(x) => {
                self.variable(x)?;
                let Some(var) = self.f.vars.last() else { return Ok(()) };
                Val { ty: var.ty, k: K::At(var.place) }
            }
        };
        let v = self.simple(v, at)?;
        let whole = self.t.is_whole(v.ty) || matches!(self.t.kind(v.ty), Kind::Enum(_));
        if !whole {
            return fail(at, format!("switch quantity not an integer, but '{}'", self.t.name(v.ty)));
        }
        let scoped = !self.t.is_whole(v.ty) && !self.t.loose_enum(v.ty);
        let r = self.reg()?;
        let got = self.value(&v, Some(r))?;
        if got != r {
            self.emit(Op::Move { d: r, a: got });
        }
        self.end_temps(0)?;
        self.f.next = u32::from(r) + 1;
        // First all comparisons, then the code.
        let (mut cases, mut other) = (Vec::new(), None);
        for s in body {
            let St::Case(e) = &s.k else { continue };
            let Some(e) = e else {
                if other.is_some() {
                    return fail(s.at, "multiple default labels in one switch");
                }
                other = Some(());
                continue;
            };
            self.f.pos = e.at;
            let c = self.dry(|g| g.expr(e))?;
            if scoped && c.ty.plain() != v.ty.plain() {
                return fail(e.at, format!("could not convert '{}' to '{}'", self.t.name(c.ty), self.t.name(v.ty)));
            }
            let Some(c) = self.constant(e)? else { return fail(e.at, "This case is not a whole number that is known while compiling.") };
            if cases.iter().any(|(old, _)| *old == c) {
                return fail(e.at, "duplicate case value");
            }
            let j = match i32::try_from(c as i64) {
                Ok(v) => self.emit(Op::IfEqI { a: r, v, to: 0 }),
                Err(_) => {
                    let k = self.reg()?;
                    self.number(c, k);
                    self.emit(Op::IfEq { a: r, b: k, to: 0 })
                }
            };
            cases.push((c, j));
        }
        let default = self.emit(Op::Jump { to: 0 });
        self.f.loops.push(Loop { breaks: Vec::new(), goes: None, scopes: self.f.scopes.len() });
        self.open_scope();
        let mut next = cases.iter();
        let mut crossed: Option<(Name, Pos)> = None;
        for s in body {
            if let St::Case(e) = &s.k {
                if let Some((name, line)) = &crossed {
                    let e = fail(s.at, format!("jump to case label crosses initialization of '{name}' on line {}. Put braces around the code of that case.", line.line + 1));
                    self.note(e);
                    crossed = None;
                }
                let j = if e.is_some() { next.next().map_or(default, |c| c.1) } else { default };
                self.land(&[j]);
                continue;
            }
            let r = self.statement(s);
            self.note(r);
            if let St::Vars(list) = &s.k {
                let first = |v: &&VarX| !v.fixed && (!matches!(v.init, Init::None) || self.f.vars.iter().any(|o| o.name == v.name && self.t.class(o.ty).is_some()));
                crossed = crossed.or(list.iter().find(first).map(|v| (v.name.clone(), v.at)));
            }
        }
        self.close_scope()?;
        let breaks = self.f.loops.pop().map(|l| l.breaks).unwrap_or_default();
        if other.is_none() {
            self.land(&[default]);
        }
        self.land(&breaks);
        self.close_scope()
    }
}

/// Where a jump goes.
fn target(op: &mut Op) -> Option<&mut u32> {
    match op {
        Op::Jump { to } | Op::IfTrue { to, .. } | Op::IfFalse { to, .. } | Op::IfEq { to, .. } | Op::IfNe { to, .. } | Op::IfLt { to, .. } | Op::IfLe { to, .. }
        | Op::IfEqI { to, .. } | Op::IfNeI { to, .. } | Op::IfLtI { to, .. } | Op::IfGeI { to, .. } => Some(to),
        _ => None,
    }
}

fn first_return(list: &[Stmt]) -> Option<&Expr> {
    list.iter().find_map(|s| match &s.k {
        St::Return(e) => e.as_ref(),
        St::Block(b) => first_return(b),
        St::If(_, _, a, b) => first_return(std::slice::from_ref(a)).or_else(|| b.as_ref().and_then(|b| first_return(std::slice::from_ref(b)))),
        St::While(_, b) | St::Do(b, _) | St::For(_, _, _, b) | St::Each(_, _, b) => first_return(std::slice::from_ref(b)),
        St::Switch(_, b) => first_return(b),
        _ => None,
    })
}

/// Finds the variables that something may point to. All others can live in registers.
struct Pointed<'a> {
    g: &'a Gen,
    out: &'a mut HashSet<Name>,
}

impl Pointed<'_> {
    /// Every name in an expression that stands for a variable as a whole.
    fn all(&mut self, e: &Expr) {
        match &e.k {
            Ex::Name(n) => drop(self.out.insert(n.clone())),
            Ex::Cond(_, a, b) | Ex::Comma(a, b) => {
                self.all(a);
                self.all(b);
            }
            Ex::Assign(_, a, _) | Ex::Step { e: a, .. } => self.all(a),
            Ex::Member(a, _, false) | Ex::Cast(_, a, _) => self.all(a),
            Ex::Index(a, _) => self.all(a),
            _ => {}
        }
    }
    fn args(&mut self, name: &str, args: &[Expr], maker: bool) {
        let takes = self.g.takers.contains(if maker { "a constructor" } else { name });
        for a in args {
            if takes {
                self.all(a);
            }
            self.expr(a);
        }
    }
    fn expr(&mut self, e: &Expr) {
        match &e.k {
            Ex::Unary('&', a) => {
                self.all(a);
                self.expr(a);
            }
            Ex::Unary(_, a) | Ex::Member(a, ..) | Ex::Cast(_, a, _) | Ex::Delete(a) | Ex::SizeOf(a) | Ex::Step { e: a, .. } => self.expr(a),
            Ex::Assign(_, a, b) => {
                if matches!(a.k, Ex::Cond(..)) {
                    self.all(a);
                }
                self.expr(a);
                self.expr(b);
            }
            Ex::Binary(_, a, b) | Ex::Comma(a, b) | Ex::Index(a, b) => {
                self.expr(a);
                self.expr(b);
            }
            Ex::Cond(a, b, c) => {
                self.expr(a);
                self.expr(b);
                self.expr(c);
            }
            Ex::Call(f, args) => {
                self.expr(f);
                match &f.k {
                    Ex::Name(n) => match self.g.globals.get(n) {
                        Some(Sym::Funcs(_)) => self.args(n, args, false),
                        None if &**n != "swap" && self.g.f.class.is_none() => self.args("", args, false),
                        _ => {
                            // A variable that holds a function, or one of the class.
                            let method = self.g.f.class.is_some() && !self.g.takers.contains(n);
                            args.iter().for_each(|a| {
                                if !method {
                                    self.all(a);
                                }
                                self.expr(a);
                            });
                        }
                    },
                    Ex::Member(_, n, _) => self.args(n, args, false),
                    Ex::Scoped(p) => self.args(p.last().map_or("", |p| p), args, false),
                    _ => args.iter().for_each(|a| {
                        self.all(a);
                        self.expr(a);
                    }),
                }
            }
            Ex::Make(_, args) => self.args("", args, true),
            Ex::New(_, n, args) => {
                if let Some(n) = n {
                    self.expr(n);
                }
                self.args("", args, true);
            }
            Ex::List(items) => items.iter().for_each(|i| self.expr(&i.1)),
            _ => {}
        }
    }
    fn var(&mut self, v: &VarX) {
        let reference = matches!(v.ty.k, Tx::Ref(_));
        match &v.init {
            Init::Value(e) => {
                if reference {
                    self.all(e);
                }
                self.expr(e);
            }
            Init::Args(a) => self.args("", a, true),
            Init::None => {}
        }
    }
    fn test(&mut self, t: &Test) {
        match t {
            Test::Expr(e) => self.expr(e),
            Test::Var(v) => self.var(v),
        }
    }
    fn block(&mut self, list: &[Stmt]) {
        for s in list {
            self.statement(s);
        }
    }
    fn statement(&mut self, s: &Stmt) {
        match &s.k {
            St::Expr(e) => self.expr(e),
            St::Vars(v) => v.iter().for_each(|v| self.var(v)),
            St::Block(b) => self.block(b),
            St::If(a, t, b, c) => {
                a.iter().for_each(|a| self.statement(a));
                self.test(t);
                self.statement(b);
                c.iter().for_each(|c| self.statement(c));
            }
            St::While(t, b) => {
                self.test(t);
                self.statement(b);
            }
            St::Do(b, e) => {
                self.statement(b);
                self.expr(e);
            }
            St::For(a, t, e, b) => {
                a.iter().for_each(|a| self.statement(a));
                t.iter().for_each(|t| self.test(t));
                e.iter().for_each(|e| self.expr(e));
                self.statement(b);
            }
            St::Each(v, e, b) => {
                self.var(v);
                self.all(e);
                self.expr(e);
                self.statement(b);
            }
            St::Switch(t, b) => {
                self.test(t);
                self.block(b);
            }
            St::Return(Some(e)) => {
                if self.g.f.ret.is_some_and(|r| self.g.t.is_ref(r)) {
                    self.all(e);
                }
                self.expr(e);
            }
            _ => {}
        }
    }
}
