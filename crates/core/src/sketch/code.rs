//! What a sketch is compiled to: a list of operations on registers.
//!
//! Each call has registers of its own, and so has each number that a function works
//! with. Whatever a pointer may point to is in memory instead: 32-bit addresses, as on
//! the chip. A call puts its arguments in the last registers of the caller, which are the
//! first of the callee. The first one then holds the result.

use super::lex::Pos;
use super::native::Native;
use super::types::Cell;

/// A register of the current function.
pub type Reg = u16;

/// Letters say what it works on: S and U are 32 bits with and without a sign, L is 64
/// bits, F and D are `float` and `double`. Without a letter, it does for all whole numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Calc {
    AddS,
    AddU,
    AddL,
    SubS,
    SubU,
    SubL,
    MulS,
    MulU,
    MulL,
    DivS,
    DivL,
    DivU,
    Rem,
    RemU,
    And,
    Or,
    Xor,
    ShlS,
    ShlU,
    ShlL,
    /// Keeps the sign.
    ShrS,
    ShrL,
    ShrU,
    ShrUL,
    Eq,
    Ne,
    Lt,
    Le,
    LtU,
    LeU,
    AddF,
    SubF,
    MulF,
    DivF,
    EqF,
    NeF,
    LtF,
    LeF,
    AddD,
    SubD,
    MulD,
    DivD,
    EqD,
    NeD,
    LtD,
    LeD,
}

fn f(x: u64) -> f32 {
    f32::from_bits(x as u32)
}
fn d(x: u64) -> f64 {
    f64::from_bits(x)
}
fn single(x: f32) -> u64 {
    u64::from(x.to_bits())
}
fn short(x: i64) -> u64 {
    i64::from(x as i32) as u64
}
fn cut(x: u64) -> u64 {
    x & 0xffff_ffff
}

/// Also used while compiling, so that constants come out the same. Never with a zero
/// divisor.
#[inline(always)]
pub fn calc(op: Calc, x: u64, y: u64) -> u64 {
    let (i, j) = (x as i64, y as i64);
    match op {
        Calc::AddS => short(i.wrapping_add(j)),
        Calc::AddU => cut(x.wrapping_add(y)),
        Calc::AddL => x.wrapping_add(y),
        Calc::SubS => short(i.wrapping_sub(j)),
        Calc::SubU => cut(x.wrapping_sub(y)),
        Calc::SubL => x.wrapping_sub(y),
        Calc::MulS => short(i.wrapping_mul(j)),
        Calc::MulU => cut(x.wrapping_mul(y)),
        Calc::MulL => x.wrapping_mul(y),
        Calc::DivS => short(i.checked_div(j).unwrap_or(0)),
        Calc::DivL => if j == 0 { 0 } else { i.wrapping_div(j) as u64 },
        Calc::DivU => x.checked_div(y).unwrap_or(0),
        Calc::Rem => if j == 0 { 0 } else { i.wrapping_rem(j) as u64 },
        Calc::RemU => x.checked_rem(y).unwrap_or(0),
        Calc::And => x & y,
        Calc::Or => x | y,
        Calc::Xor => x ^ y,
        Calc::ShlS => short(i << (y & 31)),
        Calc::ShlU => cut(x << (y & 31)),
        Calc::ShlL => x << (y & 63),
        Calc::ShrS => (i >> (y & 31)) as u64,
        Calc::ShrL => (i >> (y & 63)) as u64,
        Calc::ShrU => x >> (y & 31),
        Calc::ShrUL => x >> (y & 63),
        Calc::Eq => (x == y) as u64,
        Calc::Ne => (x != y) as u64,
        Calc::Lt => (i < j) as u64,
        Calc::Le => (i <= j) as u64,
        Calc::LtU => (x < y) as u64,
        Calc::LeU => (x <= y) as u64,
        Calc::AddF => single(f(x) + f(y)),
        Calc::SubF => single(f(x) - f(y)),
        Calc::MulF => single(f(x) * f(y)),
        Calc::DivF => single(f(x) / f(y)),
        Calc::EqF => (f(x) == f(y)) as u64,
        Calc::NeF => (f(x) != f(y)) as u64,
        Calc::LtF => (f(x) < f(y)) as u64,
        Calc::LeF => (f(x) <= f(y)) as u64,
        Calc::AddD => (d(x) + d(y)).to_bits(),
        Calc::SubD => (d(x) - d(y)).to_bits(),
        Calc::MulD => (d(x) * d(y)).to_bits(),
        Calc::DivD => (d(x) / d(y)).to_bits(),
        Calc::EqD => (d(x) == d(y)) as u64,
        Calc::NeD => (d(x) != d(y)) as u64,
        Calc::LtD => (d(x) < d(y)) as u64,
        Calc::LeD => (d(x) <= d(y)) as u64,
    }
}

/// From one kind of number to another. Floating-point values too large for a whole
/// number become its largest, as on the chip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conv {
    S8,
    U8,
    S16,
    U16,
    S32,
    U32,
    /// From whole numbers with and without a sign.
    StoF,
    UtoF,
    StoD,
    UtoD,
    FtoD,
    DtoF,
    FtoS,
    FtoU,
    FtoL,
    FtoUL,
    DtoS,
    DtoU,
    DtoL,
    DtoUL,
    /// Whether it is not zero.
    Is,
    IsF,
    IsD,
    /// Whether it is zero.
    Not,
    Inverse,
    MinusF,
    MinusD,
}

#[inline(always)]
pub fn conv(c: Conv, x: u64) -> u64 {
    match c {
        Conv::S8 => i64::from(x as i8) as u64,
        Conv::U8 => u64::from(x as u8),
        Conv::S16 => i64::from(x as i16) as u64,
        Conv::U16 => u64::from(x as u16),
        Conv::S32 => short(x as i64),
        Conv::U32 => cut(x),
        Conv::StoF => single(x as i64 as f32),
        Conv::UtoF => single(x as f32),
        Conv::StoD => (x as i64 as f64).to_bits(),
        Conv::UtoD => (x as f64).to_bits(),
        Conv::FtoD => f64::from(f(x)).to_bits(),
        Conv::DtoF => single(d(x) as f32),
        Conv::FtoS => i64::from(f(x) as i32) as u64,
        Conv::FtoU => u64::from(f(x) as u32),
        Conv::FtoL => f(x) as i64 as u64,
        Conv::FtoUL => f(x) as u64,
        Conv::DtoS => i64::from(d(x) as i32) as u64,
        Conv::DtoU => u64::from(d(x) as u32),
        Conv::DtoL => d(x) as i64 as u64,
        Conv::DtoUL => d(x) as u64,
        Conv::Is => (x != 0) as u64,
        Conv::IsF => (f(x) != 0.) as u64,
        Conv::IsD => (d(x) != 0.) as u64,
        Conv::Not => (x == 0) as u64,
        Conv::Inverse => !x,
        Conv::MinusF => single(-f(x)),
        Conv::MinusD => (-d(x)).to_bits(),
    }
}

/// Mathematics with one result of the same kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Math {
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Sinh,
    Cosh,
    Tanh,
    Exp,
    Exp2,
    Log,
    Log10,
    Log2,
    Sqrt,
    Cbrt,
    Fabs,
    Floor,
    Ceil,
    Round,
    Trunc,
    Rint,
    Pow,
    Atan2,
    Fmod,
    Hypot,
    Fmin,
    Fmax,
    Copysign,
}

impl Math {
    /// With two arguments from `Pow` on.
    pub const ALL: &'static [(&'static str, Math)] = &[
        ("sin", Math::Sin), ("cos", Math::Cos), ("tan", Math::Tan), ("asin", Math::Asin), ("acos", Math::Acos), ("atan", Math::Atan), ("sinh", Math::Sinh),
        ("cosh", Math::Cosh), ("tanh", Math::Tanh), ("exp", Math::Exp), ("exp2", Math::Exp2), ("log", Math::Log), ("log10", Math::Log10), ("log2", Math::Log2),
        ("sqrt", Math::Sqrt), ("cbrt", Math::Cbrt), ("fabs", Math::Fabs), ("floor", Math::Floor), ("ceil", Math::Ceil), ("round", Math::Round), ("trunc", Math::Trunc),
        ("rint", Math::Rint), ("pow", Math::Pow), ("atan2", Math::Atan2), ("fmod", Math::Fmod), ("hypot", Math::Hypot), ("fmin", Math::Fmin), ("fmax", Math::Fmax),
        ("copysign", Math::Copysign),
    ];
    pub fn pair(self) -> bool {
        self as u8 >= Math::Pow as u8
    }
    pub fn of(self, a: f64, b: f64) -> f64 {
        match self {
            Math::Sin => a.sin(),
            Math::Cos => a.cos(),
            Math::Tan => a.tan(),
            Math::Asin => a.asin(),
            Math::Acos => a.acos(),
            Math::Atan => a.atan(),
            Math::Sinh => a.sinh(),
            Math::Cosh => a.cosh(),
            Math::Tanh => a.tanh(),
            Math::Exp => a.exp(),
            Math::Exp2 => a.exp2(),
            Math::Log => a.ln(),
            Math::Log10 => a.log10(),
            Math::Log2 => a.log2(),
            Math::Sqrt => a.sqrt(),
            Math::Cbrt => a.cbrt(),
            Math::Fabs => a.abs(),
            Math::Floor => a.floor(),
            Math::Ceil => a.ceil(),
            Math::Round => a.round(),
            Math::Trunc => a.trunc(),
            Math::Rint => a.round_ties_even(),
            Math::Pow => a.powf(b),
            Math::Atan2 => a.atan2(b),
            Math::Fmod => a % b,
            Math::Hypot => a.hypot(b),
            Math::Fmin => a.min(b),
            Math::Fmax => a.max(b),
            Math::Copysign => a.copysign(b),
        }
    }
}

/// `d` is where the result goes. Jumps go to `to`.
#[derive(Clone, Copy, Debug)]
pub enum Op {
    Int { d: Reg, v: i32 },
    /// A constant that is too large for the operation itself.
    Wide { d: Reg, ix: u32 },
    Move { d: Reg, a: Reg },
    Calc(Calc, Reg, Reg, Reg),
    /// Adds a constant to 32 bits with a sign.
    AddI { d: Reg, a: Reg, v: i32 },
    Conv(Conv, Reg, Reg),
    MathF(Math, Reg, Reg, Reg),
    MathD(Math, Reg, Reg, Reg),
    /// Ends the sketch if this is zero, because it divides by it.
    Divisor { a: Reg },
    Jump { to: u32 },
    IfTrue { a: Reg, to: u32 },
    IfFalse { a: Reg, to: u32 },
    IfEq { a: Reg, b: Reg, to: u32 },
    IfNe { a: Reg, b: Reg, to: u32 },
    IfLt { a: Reg, b: Reg, to: u32 },
    IfLe { a: Reg, b: Reg, to: u32 },
    IfEqI { a: Reg, v: i32, to: u32 },
    IfNeI { a: Reg, v: i32, to: u32 },
    IfLtI { a: Reg, v: i32, to: u32 },
    IfGeI { a: Reg, v: i32, to: u32 },
    /// Global variables, whose addresses are right by construction.
    Get { c: Cell, d: Reg, at: u32 },
    Put { c: Cell, a: Reg, at: u32 },
    /// Local variables that are in memory.
    GetF { c: Cell, d: Reg, off: u32 },
    PutF { c: Cell, a: Reg, off: u32 },
    Load { c: Cell, d: Reg, p: Reg, off: i32 },
    Store { c: Cell, a: Reg, p: Reg, off: i32 },
    /// The address of a local variable.
    Local { d: Reg, off: u32 },
    /// An element of an array of known length.
    Elem { d: Reg, p: Reg, i: Reg, size: u16, n: u16 },
    /// Checks an index, for arrays too large for `Elem`.
    Bound { i: Reg, n: u32 },
    /// A pointer moved by so many elements.
    Shift { d: Reg, p: Reg, i: Reg, size: u32 },
    Copy { to: Reg, from: Reg, n: u32 },
    Zero { p: Reg, n: u32 },
    /// Bytes around a local array that nothing may touch.
    Fence { off: u32, n: u16 },
    Call { f: u32, at: Reg },
    CallPtr { p: Reg, at: Reg },
    /// By the class of the object, whose address is in `this`.
    CallVirtual { this: Reg, at: Reg, slot: u16, off: u16 },
    Native { n: Native, at: Reg, x: u32 },
    Return { a: Reg },
}

#[derive(Clone, Debug)]
pub struct Code {
    pub entry: u32,
    pub regs: u32,
    pub frame: u32,
    /// Whether it has fences to take away.
    pub fences: bool,
}

/// Where addresses of functions begin. Nothing else is there.
pub const FUNCTIONS: u32 = 0x4000_0000;
/// Nothing is below this, so that a null pointer to a large struct is noticed too.
pub const LOWEST: u32 = 1024;

pub struct Program {
    pub funcs: Vec<Code>,
    pub ops: Vec<Op>,
    /// Where each operation comes from.
    pub places: Vec<Pos>,
    pub wide: Vec<u64>,
    /// Global variables and texts at the start, and which bytes may be used:
    /// 0 for none, 1 for all use, 2 for reading.
    pub image: Vec<u8>,
    pub open: Vec<u8>,
    /// Where the variables are that survive deep sleep, and how long they are.
    pub kept: Vec<(u32, u32)>,
    /// For each class its virtual functions.
    pub tables: Vec<Vec<u32>>,
    /// For each call with a variable number of arguments, whether they are floating point.
    pub extras: Vec<Vec<bool>>,
    pub main: u32,
    pub files: Vec<String>,
    /// Files from this number on are Solder's own.
    pub own: u16,
    /// The global variables of the sketch that hold a number, in their order.
    pub numbers: Vec<Number>,
}

/// A number that can be looked at from outside.
pub struct Number {
    pub name: std::sync::Arc<str>,
    /// The file it is in, by its place among those of the sketch.
    pub file: u16,
    pub at: u32,
    pub cell: super::types::Cell,
    pub num: super::types::Num,
}

#[cfg(test)]
mod tests {
    #[test]
    fn operations_stay_small() {
        assert_eq!(std::mem::size_of::<super::Op>(), 12);
    }
}
