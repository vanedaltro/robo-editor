//! The types of C++ with the sizes they have on an ESP32.

use super::ast::Name;
use std::collections::HashMap;

/// A type, as a place in the table of all types, with its lowest bit for `const`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ty(u32);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Void,
    Bool,
    Char,
    SChar,
    UChar,
    Short,
    UShort,
    Int,
    UInt,
    Long,
    ULong,
    LLong,
    ULLong,
    Float,
    Double,
    /// The type of `nullptr`.
    Null,
    Enum(u32),
    Class(u32),
    Ptr(Ty),
    Ref(Ty),
    Array(Ty, u32),
    /// What it returns and takes.
    Func(Ty, Vec<Ty>),
}

impl Ty {
    pub const VOID: Ty = Ty(0);
    pub const BOOL: Ty = Ty(2);
    pub const CHAR: Ty = Ty(4);
    pub const SCHAR: Ty = Ty(6);
    pub const UCHAR: Ty = Ty(8);
    pub const SHORT: Ty = Ty(10);
    pub const USHORT: Ty = Ty(12);
    pub const INT: Ty = Ty(14);
    pub const UINT: Ty = Ty(16);
    pub const LONG: Ty = Ty(18);
    pub const ULONG: Ty = Ty(20);
    pub const LLONG: Ty = Ty(22);
    pub const ULLONG: Ty = Ty(24);
    pub const FLOAT: Ty = Ty(26);
    pub const DOUBLE: Ty = Ty(28);
    pub const NULL: Ty = Ty(30);

    pub fn plain(self) -> Ty {
        Ty(self.0 & !1)
    }
    pub fn steady(self) -> Ty {
        Ty(self.0 | 1)
    }
    pub fn is_const(self) -> bool {
        self.0 & 1 == 1
    }
}

/// How registers hold a number: whole ones as 64 bits with the sign they have, others by
/// their bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Num {
    S32,
    U32,
    S64,
    U64,
    F32,
    F64,
}

/// How memory holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    S8,
    U8,
    S16,
    U16,
    S32,
    U32,
    W64,
}

impl Cell {
    pub fn size(self) -> u32 {
        match self {
            Cell::S8 | Cell::U8 => 1,
            Cell::S16 | Cell::U16 => 2,
            Cell::S32 | Cell::U32 => 4,
            Cell::W64 => 8,
        }
    }
}

/// What a program sees of a class or enum besides its members.
#[derive(Clone, Debug)]
pub struct Shape {
    pub name: Name,
    pub size: u32,
    pub align: u32,
    pub base: Option<u32>,
    /// Of an enum: the type below it, and whether it converts to a number by itself.
    pub under: Ty,
    pub scoped: bool,
    pub complete: bool,
}

pub struct Types {
    list: Vec<Kind>,
    known: HashMap<Kind, u32>,
    /// How many types each one goes through, and whether that got too many.
    depth: Vec<u16>,
    pub deep: bool,
    pub classes: Vec<Shape>,
    pub enums: Vec<Shape>,
}

/// Names and sizes of types are found by going through them.
const MOST_DEPTH: u16 = 100;

impl Types {
    pub fn new() -> Self {
        let mut t = Self { list: Vec::new(), known: HashMap::new(), depth: Vec::new(), deep: false, classes: Vec::new(), enums: Vec::new() };
        use Kind::*;
        for k in [Void, Bool, Char, SChar, UChar, Short, UShort, Int, UInt, Long, ULong, LLong, ULLong, Float, Double, Null] {
            t.of(k);
        }
        t
    }
    pub fn of(&mut self, k: Kind) -> Ty {
        let below = |t: &Ty| self.depth.get((t.0 >> 1) as usize).copied().unwrap_or(0);
        let depth = 1 + match &k {
            Kind::Ptr(t) | Kind::Ref(t) | Kind::Array(t, _) => below(t),
            Kind::Func(r, p) => p.iter().chain([r]).map(below).max().unwrap_or(0),
            _ => 0,
        };
        if depth > MOST_DEPTH {
            // The sketch is refused for it in the end.
            self.deep = true;
            return Ty::INT;
        }
        let next = self.list.len() as u32;
        let ix = *self.known.entry(k.clone()).or_insert(next);
        if ix == next {
            self.list.push(k);
            self.depth.push(depth);
        }
        Ty(ix << 1)
    }
    pub fn kind(&self, t: Ty) -> &Kind {
        &self.list[(t.0 >> 1) as usize]
    }
    pub fn ptr(&mut self, t: Ty) -> Ty {
        self.of(Kind::Ptr(t))
    }
    pub fn class(&self, t: Ty) -> Option<u32> {
        if let Kind::Class(c) = self.kind(t) { Some(*c) } else { None }
    }
    pub fn array(&self, t: Ty) -> Option<(Ty, u32)> {
        if let Kind::Array(e, n) = self.kind(t) { Some((*e, *n)) } else { None }
    }
    pub fn pointee(&self, t: Ty) -> Option<Ty> {
        if let Kind::Ptr(e) = self.kind(t) { Some(*e) } else { None }
    }
    /// What a reference refers to, or the type itself.
    pub fn target(&self, t: Ty) -> Ty {
        if let Kind::Ref(e) = self.kind(t) { *e } else { t }
    }
    pub fn is_ref(&self, t: Ty) -> bool {
        matches!(self.kind(t), Kind::Ref(_))
    }
    pub fn is_whole(&self, t: Ty) -> bool {
        (Ty::BOOL.0..=Ty::ULLONG.0).contains(&t.plain().0)
    }
    pub fn is_float(&self, t: Ty) -> bool {
        matches!(t.plain(), Ty::FLOAT | Ty::DOUBLE)
    }
    /// A number, or an enum that becomes one.
    pub fn is_number(&self, t: Ty) -> bool {
        self.is_whole(t) || self.is_float(t) || self.loose_enum(t)
    }
    pub fn loose_enum(&self, t: Ty) -> bool {
        matches!(self.kind(t), Kind::Enum(e) if !self.enums[*e as usize].scoped)
    }
    pub fn is_scalar(&self, t: Ty) -> bool {
        !matches!(self.kind(t), Kind::Void | Kind::Class(_) | Kind::Array(..) | Kind::Func(..))
    }
    pub fn derives(&self, class: u32, from: u32) -> bool {
        let mut at = Some(class);
        while let Some(c) = at {
            if c == from {
                return true;
            }
            at = self.classes[c as usize].base;
        }
        false
    }

    pub fn size(&self, t: Ty) -> u32 {
        match self.kind(t) {
            Kind::Void | Kind::Func(..) | Kind::Bool | Kind::Char | Kind::SChar | Kind::UChar => 1,
            Kind::Short | Kind::UShort => 2,
            Kind::LLong | Kind::ULLong | Kind::Double => 8,
            Kind::Enum(e) => self.size(self.enums[*e as usize].under),
            Kind::Class(c) => self.classes[*c as usize].size,
            Kind::Array(e, n) => self.size(*e).saturating_mul(*n),
            _ => 4,
        }
    }
    pub fn align(&self, t: Ty) -> u32 {
        match self.kind(t) {
            Kind::Class(c) => self.classes[*c as usize].align,
            Kind::Array(e, _) => self.align(*e),
            _ => self.size(t).max(1),
        }
    }
    pub fn num(&self, t: Ty) -> Num {
        match self.kind(t) {
            Kind::Float => Num::F32,
            Kind::Double => Num::F64,
            Kind::LLong => Num::S64,
            Kind::ULLong => Num::U64,
            Kind::UInt | Kind::ULong | Kind::Ptr(_) | Kind::Ref(_) | Kind::Null | Kind::Func(..) | Kind::Array(..) => Num::U32,
            Kind::Enum(e) => self.num(self.enums[*e as usize].under),
            _ => Num::S32,
        }
    }
    pub fn cell(&self, t: Ty) -> Cell {
        match self.kind(t) {
            // On the ESP32 a plain char has no sign.
            Kind::Bool | Kind::Char | Kind::UChar => Cell::U8,
            Kind::SChar => Cell::S8,
            Kind::Short => Cell::S16,
            Kind::UShort => Cell::U16,
            Kind::Int | Kind::Long => Cell::S32,
            Kind::LLong | Kind::ULLong | Kind::Double => Cell::W64,
            Kind::Enum(e) => self.cell(self.enums[*e as usize].under),
            _ => Cell::U32,
        }
    }

    /// As a compiler would write it.
    pub fn name(&self, t: Ty) -> String {
        let c = if t.is_const() { "const " } else { "" };
        let n = match self.kind(t) {
            Kind::Void => "void",
            Kind::Bool => "bool",
            Kind::Char => "char",
            Kind::SChar => "int8_t",
            Kind::UChar => "uint8_t",
            Kind::Short => "short int",
            Kind::UShort => "short unsigned int",
            Kind::Int => "int",
            Kind::UInt => "unsigned int",
            Kind::Long => "long int",
            Kind::ULong => "long unsigned int",
            Kind::LLong => "long long int",
            Kind::ULLong => "long long unsigned int",
            Kind::Float => "float",
            Kind::Double => "double",
            Kind::Null => "nullptr_t",
            Kind::Enum(e) => &self.enums[*e as usize].name,
            Kind::Class(c) => &self.classes[*c as usize].name,
            Kind::Ptr(p) if matches!(self.kind(*p), Kind::Func(..)) => return self.name(*p).replacen("(", "(*)(", 1),
            Kind::Ptr(p) => return format!("{}*{}", self.name(*p), if t.is_const() { " const" } else { "" }),
            Kind::Ref(p) => return format!("{}&", self.name(*p)),
            Kind::Array(..) => {
                let (mut e, mut dims) = (t, String::new());
                while let Some((inner, n)) = self.array(e) {
                    dims += &format!("[{n}]");
                    e = inner;
                }
                return format!("{} {dims}", self.name(e));
            }
            Kind::Func(r, params) => {
                let list: Vec<String> = params.iter().map(|p| self.name(*p)).collect();
                return format!("{}({})", self.name(*r), list.join(", "));
            }
        };
        format!("{c}{n}")
    }
}
