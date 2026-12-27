//! What the parser makes of a sketch.

use super::lex::Pos;
use super::types::Ty;
use std::rc::Rc;

pub type Name = Rc<str>;

#[derive(Clone, Debug)]
pub struct TypeX {
    pub at: Pos,
    pub k: Tx,
}

#[derive(Clone, Debug)]
pub enum Tx {
    Known(Ty),
    /// With the names of what it is in, outermost first.
    Named(Vec<Name>),
    Auto,
    Const(Box<TypeX>),
    Ptr(Box<TypeX>),
    Ref(Box<TypeX>),
    Array(Box<TypeX>, Option<Rc<Expr>>),
    Func(Box<TypeX>, Vec<TypeX>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bin {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
    And,
    Or,
    Xor,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    AndAnd,
    OrOr,
}

impl Bin {
    pub const ALL: &'static [(&'static str, Bin, u8)] = &[
        ("||", Bin::OrOr, 1), ("&&", Bin::AndAnd, 2), ("|", Bin::Or, 3), ("^", Bin::Xor, 4), ("&", Bin::And, 5), ("==", Bin::Eq, 6), ("!=", Bin::Ne, 6),
        ("<", Bin::Lt, 7), (">", Bin::Gt, 7), ("<=", Bin::Le, 7), (">=", Bin::Ge, 7), ("<<", Bin::Shl, 8), (">>", Bin::Shr, 8), ("+", Bin::Add, 9), ("-", Bin::Sub, 9),
        ("*", Bin::Mul, 10), ("/", Bin::Div, 10), ("%", Bin::Rem, 10),
    ];
    pub fn sign(self) -> &'static str {
        Self::ALL.iter().find(|b| b.1 == self).map_or("", |b| b.0)
    }
    pub fn compares(self) -> bool {
        matches!(self, Bin::Eq | Bin::Ne | Bin::Lt | Bin::Gt | Bin::Le | Bin::Ge)
    }
}

#[derive(Debug)]
pub struct Expr {
    pub at: Pos,
    /// How deeply it is nested, so that nothing that walks through it runs out of stack.
    pub depth: u16,
    pub k: Ex,
}

#[derive(Debug)]
pub enum Ex {
    /// Any number, character or truth value, in the form that registers have.
    Num(Ty, u64),
    Text(Rc<[u8]>),
    This,
    Name(Name),
    Scoped(Vec<Name>),
    Unary(char, Box<Expr>),
    Step { up: bool, after: bool, e: Box<Expr> },
    Binary(Bin, Box<Expr>, Box<Expr>),
    Assign(Option<Bin>, Box<Expr>, Box<Expr>),
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    Comma(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    /// The last is whether it was written with an arrow.
    Member(Box<Expr>, Name, bool),
    /// The last is whether any conversion goes, as in C.
    Cast(TypeX, Box<Expr>, bool),
    Make(TypeX, Vec<Expr>),
    List(Vec<(Option<Name>, Expr)>),
    SizeType(TypeX),
    SizeOf(Box<Expr>),
    New(TypeX, Option<Box<Expr>>, Vec<Expr>),
    Delete(Box<Expr>),
    Lambda(Rc<FuncX>),
}

#[derive(Debug)]
pub enum Init {
    None,
    Value(Expr),
    Args(Vec<Expr>),
}

#[derive(Debug)]
pub struct VarX {
    pub at: Pos,
    pub name: Name,
    pub ty: TypeX,
    pub init: Init,
    pub fixed: bool,
    /// It survives deep sleep.
    pub kept: bool,
    pub external: bool,
    pub constexpr: bool,
    /// The class of `int Counter::total = 0;`
    pub owner: Option<Name>,
    pub order: u32,
}

#[derive(Debug)]
pub struct ParamX {
    pub at: Pos,
    pub name: Name,
    pub ty: TypeX,
    pub default: Option<Rc<Expr>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Plain,
    Constructor,
    Destructor,
}

/// `name(arguments)` in front of a constructor's body.
#[derive(Debug)]
pub struct Start {
    pub at: Pos,
    pub name: Name,
    pub args: Vec<Expr>,
}

#[derive(Debug)]
pub struct FuncX {
    pub at: Pos,
    pub name: Name,
    pub owner: Option<Name>,
    pub role: Role,
    pub ret: TypeX,
    pub params: Vec<ParamX>,
    pub variadic: bool,
    pub body: Option<Vec<Stmt>>,
    pub starts: Vec<Start>,
    pub fixed: bool,
    pub virt: bool,
    pub pure: bool,
    pub steady: bool,
    pub explicit: bool,
    pub deleted: bool,
    pub over: bool,
    /// Done by the interpreter itself. Only in Solder's own headers.
    pub native: Option<Name>,
    pub order: u32,
}

#[derive(Debug)]
pub enum MemberX {
    Field(VarX),
    Func(Rc<FuncX>),
    Class(Rc<ClassX>),
    /// A union or struct without a name, whose members belong to this class.
    Inline(Rc<ClassX>),
    Enum(Rc<EnumX>),
    Alias(Name, TypeX),
}

#[derive(Debug)]
pub struct ClassX {
    pub at: Pos,
    /// With the names of what it is in.
    pub name: Name,
    pub union: bool,
    pub base: Option<TypeX>,
    /// Each with whether it is private or protected.
    pub members: Vec<(bool, MemberX)>,
}

#[derive(Debug)]
pub struct EnumX {
    pub at: Pos,
    pub name: Name,
    pub scoped: bool,
    pub under: Option<TypeX>,
    pub items: Vec<(Pos, Name, Option<Expr>)>,
}

#[derive(Debug)]
pub enum Test {
    Expr(Expr),
    Var(VarX),
}

#[derive(Debug)]
pub struct Stmt {
    pub at: Pos,
    pub k: St,
}

#[derive(Debug)]
pub enum St {
    Empty,
    Expr(Expr),
    Vars(Vec<VarX>),
    Class(Rc<ClassX>),
    Enum(Rc<EnumX>),
    Alias(Name, TypeX),
    Block(Vec<Stmt>),
    If(Option<Box<Stmt>>, Test, Box<Stmt>, Option<Box<Stmt>>),
    While(Test, Box<Stmt>),
    Do(Box<Stmt>, Expr),
    For(Option<Box<Stmt>>, Option<Test>, Option<Expr>, Box<Stmt>),
    Each(VarX, Expr, Box<Stmt>),
    Switch(Test, Vec<Stmt>),
    Case(Option<Expr>),
    Break,
    Continue,
    Return(Option<Expr>),
}

#[derive(Debug)]
pub enum Item {
    Var(VarX),
    Func(Rc<FuncX>),
    Class(Rc<ClassX>),
    /// `struct Name;`
    Ahead(Name),
    Enum(Rc<EnumX>),
    Alias(Name, TypeX),
}
