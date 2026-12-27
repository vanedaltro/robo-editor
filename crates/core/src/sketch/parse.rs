//! Reads the tokens of a sketch into the shapes of `ast`.

use super::ast::*;
use super::lex::{Pos, Tok, Token, spell, whole};
use super::types::Ty;
use super::{Fail, NOT_HERE, R, fail};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Nesting beyond this is a mistake, and would use up the stack of whoever walks it.
const DEEPEST: u16 = 90;
/// Types inside of classes that others get from them, all together.
const MOST_INHERITED: usize = 20_000;
/// The same for a chain such as `1 + 1 + 1`, which costs less of it.
const LONGEST: u16 = 250;

pub struct Parser {
    inherited: usize,
    toks: Vec<Token>,
    i: usize,
    /// Names of types, those of the innermost block last.
    types: Vec<HashSet<Name>>,
    /// The types inside each class.
    inside: HashMap<Name, HashSet<Name>>,
    class: Vec<Name>,
    defs: Vec<Def>,
    depth: u16,
    unnamed: u32,
    /// Files from this number on are Solder's own.
    own: u16,
    pub fails: Vec<Fail>,
}

enum Def {
    Class(Rc<ClassX>),
    Enum(Rc<EnumX>),
}

struct Spec {
    ty: TypeX,
    fixed: bool,
    /// It survives deep sleep.
    kept: bool,
    external: bool,
    alias: bool,
    constexpr: bool,
    virt: bool,
    explicit: bool,
}

struct Declared {
    at: Pos,
    owner: Option<Name>,
    name: Name,
    ty: TypeX,
    /// Of a function; `ty` is then what it returns.
    params: Option<(Vec<ParamX>, bool)>,
}

const WORDS: &[(&str, Ty)] = &[("void", Ty::VOID), ("bool", Ty::BOOL), ("float", Ty::FLOAT)];
const SPECIFIERS: &[&str] = &[
    "const", "volatile", "static", "extern", "constexpr", "inline", "register", "typedef", "virtual", "explicit", "mutable", "typename", "thread_local", "struct",
    "class", "union", "enum", "unsigned", "signed", "long", "short", "int", "char", "double", "auto", "void", "bool", "float", "wchar_t", "decltype", "__solder_kept",
];
const TEMPLATES: &[&str] = &[
    "vector", "map", "array", "list", "deque", "queue", "stack", "set", "unordered_map", "unordered_set", "pair", "tuple", "optional", "unique_ptr", "shared_ptr",
    "numeric_limits", "atomic", "initializer_list", "bitset",
];
const KEYWORDS: &[&str] = &[
    "if", "else", "for", "while", "do", "switch", "case", "default", "break", "continue", "return", "new", "delete", "this", "true", "false", "nullptr", "sizeof",
    "operator", "public", "private", "protected", "using", "namespace", "template", "goto", "try", "catch", "throw",
];

fn unsupported<T>(at: Pos, what: &str) -> R<T> {
    fail(at, format!("{what} not available in the browser demo. {NOT_HERE}"))
}

impl Parser {
    pub fn new(toks: Vec<Token>, own: u16) -> Self {
        Self {
            inherited: 0,
            toks, i: 0, types: vec![HashSet::new()], inside: HashMap::new(), class: Vec::new(), defs: Vec::new(), depth: 0, unnamed: 0, own, fails: Vec::new(),
        }
    }

    // ---- Tokens ----

    fn tok(&self) -> &Tok {
        &self.toks[self.i].tok
    }
    fn ahead(&self, n: usize) -> &Tok {
        &self.toks[(self.i + n).min(self.toks.len() - 1)].tok
    }
    fn at(&self) -> Pos {
        self.toks[self.i].at
    }
    fn step(&mut self) {
        if self.i + 1 < self.toks.len() {
            self.i += 1;
        }
    }
    fn is(&self, s: &str) -> bool {
        self.is_at(0, s)
    }
    fn is_at(&self, n: usize, s: &str) -> bool {
        match self.ahead(n) {
            Tok::Sign(t) => *t == s,
            Tok::Word(w) => &**w == s,
            _ => false,
        }
    }
    fn take(&mut self, s: &str) -> bool {
        let yes = self.is(s);
        if yes {
            self.step();
        }
        yes
    }
    /// What stands here instead of what should.
    fn found(&self) -> R<String> {
        match self.tok() {
            Tok::Bad(why) => fail(self.at(), why.to_string()),
            Tok::End => Ok("at end of input".into()),
            _ => Ok(format!("before '{}'", spell(&self.toks[self.i]))),
        }
    }
    fn expected<T>(&self, what: &str) -> R<T> {
        let found = self.found()?;
        // Where it is missing, which may be on the line before.
        let at = if self.i > 0 { self.toks[self.i - 1].end } else { self.at() };
        fail(at, format!("expected {what} {found}"))
    }
    fn need(&mut self, s: &str) -> R<()> {
        if self.take(s) { Ok(()) } else { self.expected(&format!("'{s}'")) }
    }
    /// `>>` closes two lists at once.
    fn need_close(&mut self) -> R<()> {
        if self.is(">>") {
            self.toks[self.i].tok = Tok::Sign(">");
            return Ok(());
        }
        self.need(">")
    }
    fn word(&mut self, what: &str) -> R<Name> {
        match self.tok() {
            Tok::Word(w) if !KEYWORDS.contains(&&**w) && !SPECIFIERS.contains(&&**w) => {
                let w = w.clone();
                self.step();
                Ok(w)
            }
            _ => self.expected(what),
        }
    }
    fn deeper<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        if self.depth >= DEEPEST {
            return fail(self.at(), "This is nested too deeply.");
        }
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }

    // ---- Types ----

    fn knows(&self, w: &str) -> bool {
        let hidden = format!("-{w}");
        self.types.iter().rev().find_map(|t| if t.contains(w) { Some(true) } else { t.contains(&*hidden).then_some(false) }).unwrap_or(false)
    }
    /// A variable takes the name from a type further out, such as Arduino's `word`.
    fn hide(&mut self, name: &Name) {
        if self.types.len() > 1 && self.knows(name) {
            let scope = self.types.last_mut().unwrap();
            scope.remove(name);
            scope.insert(format!("-{name}").into());
        }
    }

    /// How many tokens the name of a type takes here, or 0 if there is none.
    fn type_name(&self, n: usize) -> usize {
        let (mut k, mut path) = (n, String::new());
        if self.is_at(k, "std") && self.is_at(k + 1, "::") {
            k += 2;
        } else if self.is_at(k, "::") {
            k += 1;
        }
        let mut len = 0;
        while let Tok::Word(w) = self.ahead(k) {
            let full = if path.is_empty() { w.to_string() } else { format!("{path}::{w}") };
            if !self.knows(&full) && !(path.is_empty() && &**w == "function" && self.is_at(k + 1, "<")) {
                break;
            }
            len = k + 1 - n;
            if !self.is_at(k + 1, "::") {
                break;
            }
            path = full;
            k += 2;
        }
        len
    }
    fn is_type(&self, n: usize) -> bool {
        matches!(self.ahead(n), Tok::Word(w) if SPECIFIERS.contains(&&**w)) || self.type_name(n) > 0
    }
    /// Whether a declaration starts here, and not an expression such as `String(x).length()`.
    fn is_declaration(&self) -> bool {
        if matches!(self.tok(), Tok::Word(w) if SPECIFIERS.contains(&&**w)) {
            let bracket = self.is_at(1, "(") && !self.is_at(2, "*");
            return !bracket && !self.is_at(1, "{") || matches!(self.tok(), Tok::Word(w) if matches!(&**w, "struct" | "class" | "enum" | "union" | "decltype"));
        }
        let n = self.type_name(0);
        n > 0 && !(self.is_at(n, "(") && !self.is_at(n + 1, "*")) && !["{", "::", "."].iter().any(|s| self.is_at(n, s))
    }

    fn check_template(&self) -> R<()> {
        let n = if self.is("std") && self.is_at(1, "::") { 2 } else { 0 };
        if let Tok::Word(w) = self.ahead(n) {
            let known = TEMPLATES.contains(&&**w) && (n == 2 || self.is_at(1, "<"));
            if known {
                return unsupported(self.at(), &format!("std::{w} is"));
            }
            if n == 2 && matches!(&**w, "string" | "cout" | "cin" | "endl" | "string_view" | "thread" | "chrono" | "ostream" | "stringstream") {
                let instead = if &**w == "string" { "Use String instead." } else if &**w == "cout" { "Use Serial.print instead." } else { NOT_HERE };
                return fail(self.at(), format!("std::{w} is not available in the browser demo. {instead}"));
            }
        }
        Ok(())
    }

    fn spec(&mut self) -> R<Spec> {
        let at = self.at();
        let mut s = Spec { ty: TypeX { at, k: Tx::Auto }, fixed: false, kept: false, external: false, alias: false, constexpr: false, virt: false, explicit: false };
        let (mut steady, mut found, mut long, mut short, mut sign, mut base) = (false, None, 0, false, None, None);
        loop {
            self.check_template()?;
            let at = self.at();
            let Tok::Word(w) = self.tok() else {
                if found.is_none() && self.is("::") && self.type_name(0) > 0 {
                    found = Some(self.named()?);
                    continue;
                }
                break;
            };
            let w = w.clone();
            let plain = found.is_none();
            match &*w {
                "const" => steady = true,
                "constexpr" => (steady, s.constexpr) = (true, true),
                "volatile" | "inline" | "register" | "mutable" | "typename" | "thread_local" => {}
                "static" => s.fixed = true,
                "__solder_kept" => s.kept = true,
                "extern" => s.external = true,
                "typedef" => s.alias = true,
                "virtual" => s.virt = true,
                "explicit" => s.explicit = true,
                "long" => long += 1,
                "short" => short = true,
                "unsigned" => sign = Some(false),
                "signed" => sign = Some(true),
                "int" | "char" | "double" if plain => base = Some(w.clone()),
                "wchar_t" | "decltype" => return unsupported(at, &format!("{w} is")),
                "auto" if plain => found = Some(TypeX { at, k: Tx::Auto }),
                "struct" | "class" | "union" if plain => {
                    found = Some(self.class_type()?);
                    continue;
                }
                "enum" if plain => {
                    found = Some(self.enum_type()?);
                    continue;
                }
                _ => {
                    let numeric = base.is_some() || long > 0 || short || sign.is_some();
                    if !plain || numeric {
                        break;
                    }
                    if let Some((_, t)) = WORDS.iter().find(|(n, _)| *n == &*w) {
                        found = Some(TypeX { at, k: Tx::Known(*t) });
                    } else if self.type_name(0) > 0 {
                        found = Some(self.named()?);
                        continue;
                    } else {
                        break;
                    }
                }
            }
            self.step();
        }
        let number = match (base.as_deref(), long, short, sign) {
            (None, 0, false, None) => None,
            (Some("char"), _, _, None) => Some(Ty::CHAR),
            (Some("char"), _, _, Some(true)) => Some(Ty::SCHAR),
            (Some("char"), _, _, _) => Some(Ty::UCHAR),
            (Some("double"), ..) => Some(Ty::DOUBLE),
            (_, _, true, sign) => Some(if sign == Some(false) { Ty::USHORT } else { Ty::SHORT }),
            (_, 0, _, sign) => Some(if sign == Some(false) { Ty::UINT } else { Ty::INT }),
            (_, 1, _, sign) => Some(if sign == Some(false) { Ty::ULONG } else { Ty::LONG }),
            (.., sign) => Some(if sign == Some(false) { Ty::ULLONG } else { Ty::LLONG }),
        };
        let ty = match (number, found) {
            (Some(t), None) => TypeX { at, k: Tx::Known(t) },
            (None, Some(t)) => t,
            (Some(_), Some(_)) => return fail(at, "two or more data types in declaration"),
            // `constexpr x = 5` and the like.
            _ => {
                return match self.tok() {
                    Tok::Word(w) if !KEYWORDS.contains(&&**w) => fail(self.at(), format!("'{w}' does not name a type")),
                    _ => self.expected("a type"),
                };
            }
        };
        s.ty = if steady { TypeX { at, k: Tx::Const(Box::new(ty)) } } else { ty };
        Ok(s)
    }

    /// A type that has a name of its own, or `std::function`.
    fn named(&mut self) -> R<TypeX> {
        let at = self.at();
        let n = self.type_name(0);
        let mut path = Vec::new();
        for _ in 0..n {
            if let Tok::Word(w) = self.tok()
                && &**w != "std"
            {
                path.push(w.clone());
            }
            self.step();
        }
        if path.last().is_some_and(|w| &**w == "function") && self.take("<") {
            // Without captures, that is a plain pointer to a function.
            let ret = self.whole_type()?;
            self.need("(")?;
            let params = self.type_list()?;
            self.need_close()?;
            let f = TypeX { at, k: Tx::Func(Box::new(ret), params) };
            return Ok(TypeX { at, k: Tx::Ptr(Box::new(f)) });
        }
        if self.is("<") && self.i > 0 && path.iter().any(|p| TEMPLATES.contains(&&**p)) {
            return unsupported(at, "Templates are");
        }
        Ok(TypeX { at, k: Tx::Named(path) })
    }

    /// The parameters of a function type, after the `(`.
    fn type_list(&mut self) -> R<Vec<TypeX>> {
        Ok(self.params()?.0.into_iter().map(|p| p.ty).collect())
    }

    /// A type with its stars, as in a cast.
    fn whole_type(&mut self) -> R<TypeX> {
        self.deeper(|p| {
            let s = p.spec()?;
            let d = p.declarator(s.ty, false)?;
            match d.params {
                Some((params, _)) => Ok(TypeX { at: d.at, k: Tx::Func(Box::new(d.ty), params.into_iter().map(|p| p.ty).collect()) }),
                None => Ok(d.ty),
            }
        })
    }

    fn stars(&mut self, mut ty: TypeX) -> R<TypeX> {
        loop {
            let at = self.at();
            if self.take("*") {
                ty = TypeX { at, k: Tx::Ptr(Box::new(ty)) };
                while self.is("const") || self.is("volatile") {
                    if self.is("const") {
                        ty = TypeX { at, k: Tx::Const(Box::new(ty)) };
                    }
                    self.step();
                }
            } else if self.take("&") {
                ty = TypeX { at, k: Tx::Ref(Box::new(ty)) };
            } else if self.is("&&") {
                return unsupported(at, "Rvalue references (&&) are");
            } else if self.is("const") || self.is("volatile") {
                if self.is("const") {
                    ty = TypeX { at, k: Tx::Const(Box::new(ty)) };
                }
                self.step();
            } else {
                return Ok(ty);
            }
            // Each star is one level for whoever walks through the type.
            self.depth += 1;
            if self.depth > LONGEST {
                return fail(at, "This is nested too deeply.");
            }
        }
    }

    /// The part of a declaration after its type: stars, a name, `[]` and `()`.
    fn declarator(&mut self, ty: TypeX, named: bool) -> R<Declared> {
        let depth = self.depth;
        let r = self.deeper(|p| p.declarator_inner(ty, named));
        self.depth = depth;
        r
    }
    fn declarator_inner(&mut self, ty: TypeX, named: bool) -> R<Declared> {
        let ty = self.stars(ty)?;
        let at = self.at();
        if self.is("(") && (self.is_at(1, "*") || self.is_at(1, "&") || self.is_at(1, "(")) {
            // What is behind the parentheses comes first: `int (*f)(char)`.
            let inner = self.i + 1;
            self.i = match matching(&self.toks, self.i) {
                Some(i) => i + 1,
                None => return self.expected("')'"),
            };
            let ty = self.suffix(ty)?;
            let after = std::mem::replace(&mut self.i, inner);
            let d = self.declarator(ty, named)?;
            self.need(")")?;
            self.i = after;
            return Ok(d);
        }
        let (mut owner, mut name): (Option<Name>, Name) = (None, "".into());
        if matches!(self.tok(), Tok::Word(_)) && !self.is("operator") && !self.is("override") && !self.is("final") {
            name = self.word("a name")?;
        }
        while self.is("::") {
            self.step();
            owner = Some(match owner {
                Some(o) => format!("{o}::{name}").into(),
                None => name,
            });
            name = if self.is("operator") { "".into() } else { self.word("a name")? };
        }
        if self.is("operator") {
            self.step();
            name = self.operator()?;
        }
        if name.is_empty() && named {
            return match self.tok() {
                Tok::Word(w) => fail(at, format!("'{w}' is a word of the language and cannot be a name")),
                _ => self.expected("a name"),
            };
        }
        if self.is("(") && (named || name.is_empty()) {
            // The parameters of `void Door::send(Event e)` are written as inside of the class.
            if let Some(o) = &owner {
                self.enter(o);
            }
            let params = if self.is_params() {
                self.step();
                self.params().map(Some)
            } else {
                Ok(None)
            };
            if owner.is_some() {
                self.leave();
            }
            if let Some(params) = params? {
                return Ok(Declared { at, owner, name, ty, params: Some(params) });
            }
        }
        let ty = self.suffix(ty)?;
        Ok(Declared { at, owner, name, ty, params: None })
    }

    fn operator(&mut self) -> R<Name> {
        if self.take("(") {
            self.need(")")?;
            return Ok("operator()".into());
        }
        if self.take("[") {
            self.need("]")?;
            return Ok("operator[]".into());
        }
        if let Tok::Sign(s) = self.tok() {
            let s = *s;
            self.step();
            return Ok(format!("operator{s}").into());
        }
        unsupported(self.at(), "This operator is")
    }

    fn suffix(&mut self, ty: TypeX) -> R<TypeX> {
        self.deeper(|p| {
            let at = p.at();
            if p.take("[") {
                let n = if p.is("]") { None } else { Some(Rc::new(p.expr()?)) };
                p.need("]")?;
                let inner = p.suffix(ty)?;
                return Ok(TypeX { at, k: Tx::Array(Box::new(inner), n) });
            }
            if p.is("(") && p.is_params() {
                p.step();
                let params = p.type_list()?;
                return Ok(TypeX { at, k: Tx::Func(Box::new(ty), params) });
            }
            Ok(ty)
        })
    }

    /// Whether this `(` starts parameters, and not the arguments of a constructor.
    fn is_params(&self) -> bool {
        self.is_at(1, ")") || self.is_at(1, "...") || self.is_type(1) && {
            let n = self.type_name(1);
            n == 0 || !(self.is_at(1 + n, "(") && !self.is_at(2 + n, "*") || self.is_at(1 + n, "{") || self.is_at(1 + n, "::") || self.is_at(1 + n, "."))
        }
    }

    /// After the `(`, up to and with the `)`.
    fn params(&mut self) -> R<(Vec<ParamX>, bool)> {
        let mut list = Vec::new();
        if self.is("void") && self.is_at(1, ")") {
            self.step();
        }
        while !self.is(")") {
            if self.take("...") {
                self.need(")")?;
                return Ok((list, true));
            }
            let s = self.spec()?;
            let d = self.declarator(s.ty, false)?;
            let ty = match d.params {
                Some((p, _)) => TypeX { at: d.at, k: Tx::Func(Box::new(d.ty), p.into_iter().map(|p| p.ty).collect()) },
                None => d.ty,
            };
            let default = if self.take("=") { Some(Rc::new(self.assign()?)) } else { None };
            list.push(ParamX { at: d.at, name: d.name, ty, default });
            if !self.is(")") {
                self.need(",")?;
            }
        }
        self.step();
        Ok((list, false))
    }

    fn declare_type(&mut self, name: &Name) {
        self.types.last_mut().unwrap().insert(name.clone());
        if let Some(c) = self.class.last() {
            let full: Name = format!("{c}::{name}").into();
            self.types[0].insert(full);
            self.inside.entry(c.clone()).or_default().insert(name.clone());
        }
    }
    /// The name a type has from the outside.
    fn full(&self, name: &Name) -> Name {
        match self.class.last() {
            Some(c) => format!("{c}::{name}").into(),
            None => name.clone(),
        }
    }
    fn unnamed(&mut self, what: &str) -> Name {
        self.unnamed += 1;
        format!("unnamed {what} {}", self.unnamed).into()
    }

    fn class_type(&mut self) -> R<TypeX> {
        let at = self.at();
        let (union, hidden) = (self.is("union"), self.is("class"));
        self.step();
        let name = if matches!(self.tok(), Tok::Word(_)) { Some(self.word("a name")?) } else { None };
        self.take("final");
        if !self.is("{") && !self.is(":") {
            let Some(name) = name else { return self.expected("a name") };
            if !self.knows(&name) {
                self.declare_type(&name);
            }
            return Ok(TypeX { at, k: Tx::Named(vec![name]) });
        }
        let name = name.unwrap_or_else(|| self.unnamed(if union { "union" } else { "struct" }));
        self.declare_type(&name);
        let full = self.full(&name);
        let mut base = None;
        if self.take(":") {
            while ["public", "private", "protected", "virtual"].iter().any(|w| self.is(w)) {
                self.step();
            }
            if self.type_name(0) == 0 {
                self.check_template()?;
                let Tok::Word(w) = self.tok() else { return self.expected("a class") };
                return fail(self.at(), format!("expected class-name, but '{w}' is not one"));
            }
            let b = self.named()?;
            if self.is(",") {
                return unsupported(self.at(), "Classes with more than one base are");
            }
            if let Tx::Named(path) = &b.k {
                let path: Name = path.join("::").into();
                let inherited = self.inside.get(&path).cloned().unwrap_or_default();
                self.inherited += inherited.len();
                if self.inherited > MOST_INHERITED {
                    return fail(at, format!("This sketch is too large for the browser demo. {NOT_HERE}"));
                }
                self.inside.entry(full.clone()).or_default().extend(inherited);
            }
            base = Some(b);
        }
        self.need("{")?;
        let members = self.deeper(|p| {
            p.enter(&full);
            let r = p.members(&name, hidden);
            p.leave();
            r
        })?;
        // `struct` here, or the type of the variable that follows.
        self.defs.push(Def::Class(Rc::new(ClassX { at, name: full.clone(), union, base, members })));
        Ok(TypeX { at, k: Tx::Named(vec![full]) })
    }
    fn enter(&mut self, class: &Name) {
        self.types.push(self.inside.get(class).cloned().unwrap_or_default());
        self.class.push(class.clone());
    }
    fn leave(&mut self) {
        self.types.pop();
        self.class.pop();
    }

    fn members(&mut self, class: &Name, hidden: bool) -> R<Vec<(bool, MemberX)>> {
        let mut out = Vec::new();
        let mut hidden = hidden;
        while !self.take("}") {
            if let Some(w) = ["public", "private", "protected"].iter().find(|w| self.is(w)) {
                hidden = *w != "public";
                self.step();
                self.need(":")?;
                continue;
            }
            if self.take(";") {
                continue;
            }
            let from = self.defs.len();
            let mut list = self.member(class)?;
            for d in self.defs.split_off(from) {
                let unnamed = |n: &Name| n.rsplit("::").next().is_some_and(|n| n.starts_with("unnamed"));
                out.push((hidden, match d {
                    // `union { ... };` without a variable gives its members to this class.
                    Def::Class(c) if list.is_empty() && unnamed(&c.name) => MemberX::Inline(c),
                    Def::Class(c) => MemberX::Class(c),
                    Def::Enum(e) => MemberX::Enum(e),
                }));
            }
            out.extend(list.drain(..).map(|m| (hidden, m)));
        }
        Ok(out)
    }

    fn native(&mut self) -> R<Option<Name>> {
        let mut native = None;
        while self.is("[") && self.is_at(1, "[") {
            self.step();
            self.step();
            if let Tok::Word(w) = self.tok()
                && self.at().file >= self.own
            {
                native = Some(w.clone());
            }
            while !self.is("]") && *self.tok() != Tok::End {
                self.step();
            }
            self.need("]")?;
            self.need("]")?;
        }
        Ok(native)
    }

    fn member(&mut self, class: &Name) -> R<Vec<MemberX>> {
        let native = self.native()?;
        if self.is("using") {
            // `using Base::Base;`
            if let (Tok::Word(a), Tok::Word(b)) = (self.ahead(1), self.ahead(3))
                && a == b && self.is_at(2, "::")
            {
                return unsupported(self.at(), "Constructors taken over from a base class are");
            }
            return Ok(self.using()?.into_iter().map(|(n, t)| MemberX::Alias(n, t)).collect());
        }
        self.check_unsupported()?;
        let (start, at) = (self.i, self.at());
        let (mut explicit, mut virt) = (false, false);
        while ["explicit", "virtual", "inline", "constexpr"].iter().any(|w| self.is(w)) {
            explicit |= self.is("explicit");
            virt |= self.is("virtual");
            self.step();
        }
        let destructor = self.take("~");
        if self.is(class) && self.is_at(1, "(") {
            let name = self.word("a name")?;
            self.step();
            let params = self.params()?;
            let role = if destructor { Role::Destructor } else { Role::Constructor };
            let d = Declared { at, owner: None, name, ty: TypeX { at, k: Tx::Known(Ty::VOID) }, params: Some(params) };
            let mut f = self.function(d, role, native)?;
            (f.explicit, f.virt) = (explicit, virt);
            return Ok(vec![MemberX::Func(Rc::new(f))]);
        }
        if destructor {
            return self.expected("the name of the class");
        }
        if self.take("operator") {
            let ret = self.whole_type_here()?;
            self.need("(")?;
            self.need(")")?;
            let d = Declared { at, owner: None, name: "operator cast".into(), ty: ret, params: Some((Vec::new(), false)) };
            return Ok(vec![MemberX::Func(Rc::new(self.function(d, Role::Plain, native)?))]);
        }
        self.i = start;
        let s = self.member_spec()?;
        if self.take(";") {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        loop {
            let d = self.declarator(s.ty.clone(), true)?;
            if s.alias {
                out.push(MemberX::Alias(d.name.clone(), self.finished_type(d)));
            } else if d.params.is_some() {
                let mut f = self.function(d, Role::Plain, native)?;
                (f.fixed, f.virt) = (s.fixed, s.virt);
                // With its body or its semicolon.
                out.push(MemberX::Func(Rc::new(f)));
                return Ok(out);
            } else {
                if self.is(":") {
                    return unsupported(self.at(), "Bit fields are");
                }
                out.push(MemberX::Field(self.variable(d, &s)?));
            }
            if !self.take(",") {
                break;
            }
        }
        self.need(";")?;
        if s.alias {
            for m in &out {
                if let MemberX::Alias(n, _) = m {
                    self.declare_type(&n.clone());
                }
            }
        }
        Ok(out)
    }
    fn member_spec(&mut self) -> R<Spec> {
        if let Tok::Word(w) = self.tok()
            && !self.is_type(0) && !KEYWORDS.contains(&&**w)
        {
            self.check_template()?;
            return fail(self.at(), format!("'{w}' does not name a type"));
        }
        self.spec()
    }
    /// The type of a conversion: no parentheses belong to it.
    fn whole_type_here(&mut self) -> R<TypeX> {
        let s = self.spec()?;
        self.stars(s.ty)
    }
    fn finished_type(&self, d: Declared) -> TypeX {
        match d.params {
            Some((p, _)) => TypeX { at: d.at, k: Tx::Func(Box::new(d.ty), p.into_iter().map(|p| p.ty).collect()) },
            None => d.ty,
        }
    }

    fn enum_type(&mut self) -> R<TypeX> {
        let at = self.at();
        self.step();
        let scoped = self.take("class") || self.take("struct");
        let name = if matches!(self.tok(), Tok::Word(_)) { Some(self.word("a name")?) } else { None };
        let under = if self.take(":") { Some(self.deeper(Self::spec)?.ty) } else { None };
        if !self.is("{") {
            let Some(name) = name else { return self.expected("'{'") };
            self.declare_type(&name);
            return Ok(TypeX { at, k: Tx::Named(vec![name]) });
        }
        self.step();
        let name = name.unwrap_or_else(|| self.unnamed("enum"));
        self.declare_type(&name);
        let mut items = Vec::new();
        while !self.is("}") {
            let at = self.at();
            let item = self.word("a name")?;
            let v = if self.take("=") { Some(self.cond()?) } else { None };
            items.push((at, item, v));
            if !self.is("}") {
                self.need(",")?;
            }
        }
        self.step();
        let full = self.full(&name);
        self.defs.push(Def::Enum(Rc::new(EnumX { at, name: full.clone(), scoped, under, items })));
        Ok(TypeX { at, k: Tx::Named(vec![full]) })
    }

    // ---- Declarations ----

    /// The rest of a function after its parameters.
    fn function(&mut self, d: Declared, role: Role, native: Option<Name>) -> R<FuncX> {
        let (params, variadic) = d.params.unwrap_or_default();
        let mut f = FuncX {
            at: d.at, name: d.name, owner: d.owner, role, ret: d.ty, params, variadic, body: None, starts: Vec::new(), fixed: false, virt: false, pure: false, steady: false,
            explicit: false, deleted: false, over: false, native, order: self.i as u32,
        };
        loop {
            if self.take("const") {
                f.steady = true;
            } else if self.take("override") {
                f.over = true;
            } else if self.take("->") {
                f.ret = self.whole_type()?;
            } else if !(self.take("noexcept") || self.take("final")) {
                break;
            }
        }
        if self.take("=") {
            match self.tok() {
                Tok::Number(n) if &**n == "0" => f.pure = true,
                Tok::Word(w) if &**w == "delete" => f.deleted = true,
                Tok::Word(w) if &**w == "default" => f.body = Some(Vec::new()),
                _ => return self.expected("0, default or delete"),
            }
            self.step();
            self.need(";")?;
            return Ok(f);
        }
        if self.take(";") {
            return Ok(f);
        }
        if self.is(",") {
            return self.expected("';'");
        }
        let class = f.owner.clone();
        if let Some(c) = &class {
            self.enter(c);
        }
        let r = self.function_body(&mut f);
        if class.is_some() {
            self.leave();
        }
        r?;
        Ok(f)
    }
    fn function_body(&mut self, f: &mut FuncX) -> R<()> {
        if f.role == Role::Constructor && self.take(":") {
            loop {
                let at = self.at();
                let name = self.word("the name of a member")?;
                let close = if self.take("(") { ")" } else { self.need("{")?; "}" };
                let args = self.list(close)?;
                f.starts.push(Start { at, name, args });
                if !self.take(",") {
                    break;
                }
            }
        }
        if !self.is("{") {
            return self.expected(if f.owner.is_some() || f.role != Role::Plain { "'{'" } else { "';' or '{'" });
        }
        // Types inside a function belong to nobody.
        let class = std::mem::take(&mut self.class);
        let (open, depth, types, defs) = (self.i, self.depth, self.types.len(), self.defs.len());
        self.step();
        self.types.push(HashSet::new());
        f.params.iter().for_each(|p| self.hide(&p.name));
        let r = self.block();
        self.types.truncate(types);
        self.class = class;
        f.body = Some(match r {
            Ok(b) => b,
            // The rest of the sketch can still be checked if this function has an end.
            Err(e) => {
                let Some(end) = matching(&self.toks, open) else { return Err(e) };
                self.fails.push(e);
                (self.i, self.depth) = (end, depth);
                self.types.truncate(types);
                self.defs.truncate(defs);
                self.step();
                Vec::new()
            }
        });
        Ok(())
    }

    fn variable(&mut self, d: Declared, s: &Spec) -> R<VarX> {
        self.hide(&d.name);
        let mut v = VarX {
            at: d.at, name: d.name, ty: d.ty, init: Init::None, fixed: s.fixed, kept: s.kept, external: s.external, constexpr: s.constexpr, owner: d.owner, order: self.i as u32,
        };
        if self.take("=") {
            v.init = Init::Value(self.initial()?);
        } else if self.is("{") {
            v.init = Init::Value(self.initial()?);
        } else if self.take("(") {
            v.init = Init::Args(self.list(")")?);
        }
        Ok(v)
    }

    fn initial(&mut self) -> R<Expr> {
        if !self.is("{") {
            return self.assign();
        }
        let at = self.at();
        self.step();
        self.deeper(|p| {
            let (mut items, mut depth) = (Vec::new(), 0);
            while !p.is("}") {
                let mut name = None;
                if p.is(".") && p.is_at(2, "=") {
                    p.step();
                    name = Some(p.word("the name of a member")?);
                    p.step();
                } else if p.is("[") {
                    return unsupported(p.at(), "Initialisers with [index] are");
                }
                let e = p.initial()?;
                depth = depth.max(e.depth);
                items.push((name, e));
                if !p.is("}") {
                    p.need(",")?;
                }
            }
            p.step();
            Ok(Expr { at, depth: depth + 1, k: Ex::List(items) })
        })
    }

    /// Expressions up to and with `close`.
    fn list(&mut self, close: &str) -> R<Vec<Expr>> {
        let mut out = Vec::new();
        while !self.is(close) {
            out.push(self.initial()?);
            if !self.is(close) && !self.take(",") {
                return self.expected(&format!("'{close}'"));
            }
        }
        self.step();
        Ok(out)
    }

    fn using(&mut self) -> R<Option<(Name, TypeX)>> {
        self.step();
        if self.is_at(1, "=") {
            let name = self.word("a name")?;
            self.step();
            let ty = self.whole_type()?;
            self.need(";")?;
            self.declare_type(&name);
            return Ok(Some((name, ty)));
        }
        // `using namespace std;` and `using std::max;` change nothing here.
        while !self.is(";") {
            if *self.tok() == Tok::End || self.is("{") {
                return self.expected("';'");
            }
            self.step();
        }
        self.step();
        Ok(None)
    }

    fn check_unsupported(&self) -> R<()> {
        let at = self.at();
        let Tok::Word(w) = self.tok() else { return Ok(()) };
        let what = match &**w {
            "template" => "Templates are",
            "namespace" => "Namespaces are",
            "try" | "throw" | "catch" => "Exceptions are",
            "goto" => "goto is",
            "asm" | "__asm__" => "Assembly code is",
            "friend" => "friend is",
            "static_assert" => "static_assert is",
            _ => return Ok(()),
        };
        unsupported(at, what)
    }

    pub fn items(&mut self) -> Vec<Item> {
        let mut out = Vec::new();
        while *self.tok() != Tok::End {
            if let Err(e) = self.item(&mut out) {
                self.fails.push(e);
                break;
            }
        }
        out
    }

    fn drain(&mut self, out: &mut Vec<Item>) {
        out.extend(self.defs.drain(..).map(|d| match d {
            Def::Class(c) => Item::Class(c),
            Def::Enum(e) => Item::Enum(e),
        }));
    }

    fn item(&mut self, out: &mut Vec<Item>) -> R<()> {
        if self.take(";") {
            return Ok(());
        }
        let native = self.native()?;
        self.check_unsupported()?;
        self.check_template()?;
        if self.is("using") {
            out.extend(self.using()?.map(|(n, t)| Item::Alias(n, t)));
            return Ok(());
        }
        if self.is("extern") && matches!(self.ahead(1), Tok::Text(_)) {
            self.step();
            self.step();
            if self.take("{") {
                while !self.take("}") {
                    if *self.tok() == Tok::End {
                        return self.expected("'}'");
                    }
                    self.deeper(|p| p.item(out))?;
                }
                return Ok(());
            }
        }
        // `Motor::Motor()` and `Motor::~Motor()`
        if let (Tok::Word(c), at) = (self.tok().clone(), self.at())
            && self.is_at(1, "::")
        {
            let destructor = self.is_at(2, "~");
            let n = 2 + destructor as usize;
            if self.is_at(n, &c) && self.is_at(n + 1, "(") && self.knows(&c) {
                self.i += n + 2;
                let params = self.params()?;
                let role = if destructor { Role::Destructor } else { Role::Constructor };
                let d = Declared { at, owner: Some(c.clone()), name: c, ty: TypeX { at, k: Tx::Known(Ty::VOID) }, params: Some(params) };
                out.push(Item::Func(Rc::new(self.function(d, role, None)?)));
                return Ok(());
            }
        }
        if !self.is_type(0) {
            let at = self.at();
            if let Tok::Word(w) = self.tok()
                && !KEYWORDS.contains(&&**w)
            {
                return fail(at, match self.ahead(1) {
                    Tok::Sign("(" | "=" | "." | "++" | "+=") => format!("'{w}' does not name a type. Statements belong inside a function such as setup() or loop()."),
                    _ => format!("'{w}' does not name a type"),
                });
            }
            if self.is("}") {
                return fail(at, "expected declaration before '}' token. There is one '}' too many.");
            }
            let found = self.found()?;
            return fail(at, format!("expected a declaration {found}"));
        }
        let ahead = matches!(self.tok(), Tok::Word(w) if matches!(&**w, "struct" | "class" | "union")) && self.is_at(2, ";");
        let s = self.spec()?;
        if !self.defs.is_empty() && !self.is(";") && self.is_type(0) && self.i > 0 {
            return fail(self.toks[self.i - 1].end, "expected ';' after the '}' of this definition");
        }
        self.drain(out);
        if self.take(";") {
            if let (true, Tx::Named(path)) = (ahead, &s.ty.k) {
                out.push(Item::Ahead(path[0].clone()));
            }
            return Ok(());
        }
        loop {
            let d = self.declarator(s.ty.clone(), true)?;
            if s.alias {
                let name = d.name.clone();
                self.declare_type(&name);
                out.push(Item::Alias(name, self.finished_type(d)));
            } else if d.params.is_some() {
                if self.is(",") {
                    return self.expected("';'");
                }
                let mut f = self.function(d, Role::Plain, native)?;
                f.fixed = s.fixed;
                out.push(Item::Func(Rc::new(f)));
                return Ok(());
            } else {
                let v = self.variable(d, &s)?;
                self.drain(out);
                out.push(Item::Var(v));
            }
            if !self.take(",") {
                break;
            }
        }
        self.need(";")
    }

    // ---- Statements ----

    /// Up to and with the `}`.
    fn block(&mut self) -> R<Vec<Stmt>> {
        self.types.push(HashSet::new());
        let mut out = Vec::new();
        while !self.is("}") {
            if *self.tok() == Tok::End {
                self.types.pop();
                return self.expected("'}'");
            }
            let from = self.defs.len();
            let s = self.deeper(Self::statement);
            let s = match s {
                Ok(s) => s,
                Err(e) => {
                    self.types.pop();
                    return Err(e);
                }
            };
            self.local(from, &mut out);
            out.push(s);
        }
        self.step();
        self.types.pop();
        Ok(out)
    }
    /// Types that the last statement defined, ahead of it.
    fn local(&mut self, from: usize, out: &mut Vec<Stmt>) {
        for d in self.defs.split_off(from) {
            out.push(match d {
                Def::Class(c) => Stmt { at: c.at, k: St::Class(c) },
                Def::Enum(e) => Stmt { at: e.at, k: St::Enum(e) },
            });
        }
    }

    /// A statement that stands alone behind `if` or `for`. It has its own scope.
    fn inner(&mut self) -> R<Box<Stmt>> {
        let at = self.at();
        self.types.push(HashSet::new());
        let from = self.defs.len();
        let s = self.deeper(Self::statement);
        self.types.pop();
        let s = s?;
        if self.defs.len() == from && !matches!(s.k, St::Vars(_)) {
            return Ok(Box::new(s));
        }
        let mut list = Vec::new();
        self.local(from, &mut list);
        list.push(s);
        Ok(Box::new(Stmt { at, k: St::Block(list) }))
    }

    fn test(&mut self) -> R<Test> {
        if !self.is_declaration() {
            return Ok(Test::Expr(self.expr()?));
        }
        let s = self.spec()?;
        let d = self.declarator(s.ty.clone(), true)?;
        let v = self.variable(d, &s)?;
        if matches!(v.init, Init::None) {
            return self.expected("'='");
        }
        Ok(Test::Var(v))
    }

    fn declaration(&mut self) -> R<St> {
        let s = self.spec()?;
        if self.take(";") {
            return Ok(St::Empty);
        }
        let mut list = Vec::new();
        loop {
            let d = self.declarator(s.ty.clone(), true)?;
            if s.alias {
                let name = d.name.clone();
                self.declare_type(&name);
                self.need(";")?;
                return Ok(St::Alias(name, self.finished_type(d)));
            }
            if d.params.is_some() {
                if self.is("{") {
                    return fail(d.at, format!("a function-definition is not allowed here. '{}' starts inside another function, whose '}}' may be missing.", d.name));
                }
                // As written, `Servo head();` declares a function. Nobody means that.
                return fail(d.at, format!("'{0}()' declares a function here, not a variable. Write '{0}' without parentheses.", d.name));
            }
            list.push(self.variable(d, &s)?);
            if !self.take(",") {
                break;
            }
        }
        self.need(";")?;
        Ok(St::Vars(list))
    }

    fn statement(&mut self) -> R<Stmt> {
        let at = self.at();
        let k = self.statement_kind()?;
        Ok(Stmt { at, k })
    }
    fn statement_kind(&mut self) -> R<St> {
        self.check_unsupported()?;
        self.check_template()?;
        if self.take("{") {
            return Ok(St::Block(self.block()?));
        }
        if self.take(";") {
            return Ok(St::Empty);
        }
        let word = if let Tok::Word(w) = self.tok() { w.clone() } else { "".into() };
        match &*word {
            "using" => return Ok(self.using()?.map_or(St::Empty, |(n, t)| St::Alias(n, t))),
            "if" => {
                self.step();
                self.take("constexpr");
                self.need("(")?;
                self.types.push(HashSet::new());
                // `if (int n = read(); n > 0)`
                let mut first = None;
                let mut look = self.i;
                let close = matching(&self.toks, self.i - 1).unwrap_or(self.i);
                while look < close && self.toks[look].tok != Tok::Sign(";") {
                    look += 1;
                }
                if look < close {
                    first = Some(Box::new(self.deeper(Self::statement)?));
                }
                let test = self.test()?;
                self.need(")")?;
                let then = self.inner()?;
                let other = if self.take("else") { Some(self.inner()?) } else { None };
                self.types.pop();
                return Ok(St::If(first, test, then, other));
            }
            "else" => return fail(self.at(), "'else' without a previous 'if'"),
            "while" => {
                self.step();
                self.need("(")?;
                let test = self.test()?;
                self.need(")")?;
                return Ok(St::While(test, self.inner()?));
            }
            "do" => {
                self.step();
                let body = self.inner()?;
                self.need("while")?;
                self.need("(")?;
                let e = self.expr()?;
                self.need(")")?;
                self.need(";")?;
                return Ok(St::Do(body, e));
            }
            "for" => return self.for_loop(),
            "switch" => {
                self.step();
                self.need("(")?;
                let e = self.test()?;
                self.need(")")?;
                self.need("{")?;
                return Ok(St::Switch(e, self.block()?));
            }
            "case" => {
                self.step();
                let e = self.cond()?;
                self.need(":")?;
                return Ok(St::Case(Some(e)));
            }
            "default" => {
                self.step();
                self.need(":")?;
                return Ok(St::Case(None));
            }
            "break" | "continue" => {
                self.step();
                self.need(";")?;
                return Ok(if &*word == "break" { St::Break } else { St::Continue });
            }
            "return" => {
                self.step();
                if self.take(";") {
                    return Ok(St::Return(None));
                }
                let e = if self.is("{") { self.initial()? } else { self.expr()? };
                self.need(";")?;
                return Ok(St::Return(Some(e)));
            }
            _ => {}
        }
        if self.is_declaration() {
            return self.declaration();
        }
        // `Foo x;` with an unknown Foo.
        if let (Tok::Word(a), Tok::Word(b)) = (self.tok(), self.ahead(1))
            && !KEYWORDS.contains(&&**a) && !KEYWORDS.contains(&&**b) && self.type_name(0) == 0
        {
            return fail(self.at(), format!("'{a}' does not name a type"));
        }
        if matches!(self.tok(), Tok::Word(_)) && self.is_at(1, ":") && !KEYWORDS.contains(&&*word) {
            return unsupported(self.at(), "Labels for goto are");
        }
        let e = self.expr()?;
        self.need(";")?;
        Ok(St::Expr(e))
    }

    fn for_loop(&mut self) -> R<St> {
        self.step();
        self.need("(")?;
        self.types.push(HashSet::new());
        let mut first = None;
        if self.is_declaration() {
            let start = self.i;
            let s = self.spec()?;
            let d = self.declarator(s.ty.clone(), true)?;
            if self.is(":") {
                // Before the colon is gone, or a list in braces would be the variable's own.
                let v = self.variable(d, &s)?;
                self.step();
                let over = self.initial()?;
                self.need(")")?;
                let body = self.inner()?;
                self.types.pop();
                return Ok(St::Each(v, over, body));
            }
            self.i = start;
            let at = self.at();
            first = Some(Box::new(Stmt { at, k: self.declaration()? }));
        } else if !self.take(";") {
            let at = self.at();
            first = Some(Box::new(Stmt { at, k: St::Expr(self.expr()?) }));
            self.need(";")?;
        }
        let test = if self.is(";") { None } else { Some(self.test()?) };
        self.need(";")?;
        let next = if self.is(")") { None } else { Some(self.expr()?) };
        self.need(")")?;
        let body = self.inner()?;
        self.types.pop();
        Ok(St::For(first, test, next, body))
    }

    // ---- Expressions ----

    pub fn expr(&mut self) -> R<Expr> {
        let mut a = self.assign()?;
        while self.is(",") {
            let at = self.at();
            self.step();
            let b = self.assign()?;
            let depth = 1 + a.depth.max(b.depth);
            a = Expr { at, depth, k: Ex::Comma(Box::new(a), Box::new(b)) };
            if depth > LONGEST {
                return fail(at, "This expression is too long. Split it into several statements.");
            }
        }
        Ok(a)
    }

    fn assign(&mut self) -> R<Expr> {
        self.deeper(|p| {
            let a = p.cond_inner()?;
            let at = p.at();
            let Tok::Sign(s) = p.tok() else { return Ok(a) };
            let op = match *s {
                "=" => None,
                "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=" => Bin::ALL.iter().find(|b| b.0 == &s[..s.len() - 1]).map(|b| b.1),
                _ => return Ok(a),
            };
            p.step();
            let b = if op.is_none() { p.initial()? } else { p.assign()? };
            let depth = 1 + a.depth.max(b.depth);
            Ok(Expr { at, depth, k: Ex::Assign(op, Box::new(a), Box::new(b)) })
        })
    }

    fn cond(&mut self) -> R<Expr> {
        self.deeper(Self::cond_inner)
    }
    fn cond_inner(&mut self) -> R<Expr> {
        let c = self.binary(0)?;
        let at = self.at();
        if !self.take("?") {
            return Ok(c);
        }
        let a = self.deeper(Self::expr)?;
        self.need(":")?;
        let b = self.assign()?;
        let depth = 1 + a.depth.max(b.depth).max(c.depth);
        Ok(Expr { at, depth, k: Ex::Cond(Box::new(c), Box::new(a), Box::new(b)) })
    }

    fn binary(&mut self, least: u8) -> R<Expr> {
        let mut a = self.unary()?;
        loop {
            let Tok::Sign(s) = self.tok() else { return Ok(a) };
            let Some((_, op, rank)) = Bin::ALL.iter().find(|b| b.0 == *s).filter(|b| b.2 > least) else { return Ok(a) };
            let at = self.at();
            self.step();
            let b = self.binary(*rank)?;
            let depth = 1 + a.depth.max(b.depth);
            if depth > LONGEST {
                return fail(at, "This expression is too long. Split it into several statements.");
            }
            a = Expr { at, depth, k: Ex::Binary(*op, Box::new(a), Box::new(b)) };
        }
    }

    fn unary(&mut self) -> R<Expr> {
        self.deeper(Self::unary_inner)
    }
    fn unary_inner(&mut self) -> R<Expr> {
        let at = self.at();
        match self.tok().clone() {
            Tok::Sign(s @ ("-" | "+" | "!" | "~" | "*" | "&")) => {
                self.step();
                let e = self.unary()?;
                // So that `-1` is a number like any other.
                if let (Ex::Num(t, v), "-") = (&e.k, s)
                    && matches!(*t, Ty::INT | Ty::LONG | Ty::LLONG)
                {
                    let v = (*v as i64).wrapping_neg();
                    return Ok(Expr { at, depth: 1, k: Ex::Num(*t, if *t == Ty::LLONG { v } else { i64::from(v as i32) } as u64) });
                }
                let depth = e.depth + 1;
                Ok(Expr { at, depth, k: Ex::Unary(s.chars().next().unwrap_or(' '), Box::new(e)) })
            }
            Tok::Sign(s @ ("++" | "--")) => {
                self.step();
                let e = self.unary()?;
                let depth = e.depth + 1;
                Ok(Expr { at, depth, k: Ex::Step { up: s == "++", after: false, e: Box::new(e) } })
            }
            Tok::Sign("(") if self.is_type(1) && !{
                // `(String(x) + y)` is no cast.
                let n = self.type_name(1);
                let n = if n == 0 { 1 } else { n };
                self.is_at(1 + n, "(") && !self.is_at(2 + n, "*") || self.is_at(1 + n, "{") || self.is_at(1 + n, "::")
            } => {
                self.step();
                let ty = self.whole_type()?;
                self.need(")")?;
                if self.is("{") {
                    let args = self.braces()?;
                    return self.postfix(Expr { at, depth: 1 + args.iter().map(|a| a.depth).max().unwrap_or(0), k: Ex::Make(ty, args) });
                }
                let e = self.unary()?;
                let depth = e.depth + 1;
                Ok(Expr { at, depth, k: Ex::Cast(ty, Box::new(e), true) })
            }
            Tok::Word(w) => match &*w {
                "sizeof" => {
                    self.step();
                    if self.is("(") && self.is_type(1) {
                        self.step();
                        let ty = self.whole_type()?;
                        self.need(")")?;
                        return Ok(Expr { at, depth: 1, k: Ex::SizeType(ty) });
                    }
                    let e = self.unary()?;
                    let depth = e.depth + 1;
                    Ok(Expr { at, depth, k: Ex::SizeOf(Box::new(e)) })
                }
                "new" => {
                    self.step();
                    let s = self.spec()?;
                    let mut ty = s.ty;
                    while self.take("*") {
                        ty = TypeX { at, k: Tx::Ptr(Box::new(ty)) };
                    }
                    let mut count = None;
                    if self.take("[") {
                        count = Some(Box::new(self.expr()?));
                        self.need("]")?;
                        if self.is("[") {
                            return unsupported(self.at(), "new for arrays of arrays is");
                        }
                    }
                    let args = if self.take("(") { self.list(")")? } else if self.is("{") { self.braces()? } else { Vec::new() };
                    let depth = 1 + args.iter().chain(count.as_deref()).map(|a| a.depth).max().unwrap_or(0);
                    Ok(Expr { at, depth, k: Ex::New(ty, count, args) })
                }
                "delete" => {
                    self.step();
                    if self.take("[") {
                        self.need("]")?;
                    }
                    let e = self.unary()?;
                    let depth = e.depth + 1;
                    Ok(Expr { at, depth, k: Ex::Delete(Box::new(e)) })
                }
                "throw" => unsupported(at, "Exceptions are"),
                _ => {
                    let e = self.primary()?;
                    self.postfix(e)
                }
            },
            _ => {
                let e = self.primary()?;
                self.postfix(e)
            }
        }
    }

    /// The contents of `{...}`, or the one list in it.
    fn braces(&mut self) -> R<Vec<Expr>> {
        self.step();
        self.list("}")
    }

    fn postfix(&mut self, mut e: Expr) -> R<Expr> {
        loop {
            let at = self.at();
            let depth = e.depth + 1;
            if depth > LONGEST {
                return fail(at, "This expression is too long. Split it into several statements.");
            }
            if self.take("(") {
                let args = self.deeper(|p| p.list(")"))?;
                let depth = 1 + args.iter().map(|a| a.depth).max().unwrap_or(0).max(e.depth);
                e = Expr { at: e.at, depth, k: Ex::Call(Box::new(e), args) };
            } else if self.take("[") {
                let i = self.expr()?;
                self.need("]")?;
                e = Expr { at, depth: 1 + e.depth.max(i.depth), k: Ex::Index(Box::new(e), Box::new(i)) };
            } else if self.is(".") || self.is("->") {
                let arrow = self.is("->");
                self.step();
                let at = self.at();
                let name = self.word("the name of a member")?;
                e = Expr { at, depth, k: Ex::Member(Box::new(e), name, arrow) };
            } else if self.is("++") || self.is("--") {
                let up = self.is("++");
                self.step();
                e = Expr { at, depth, k: Ex::Step { up, after: true, e: Box::new(e) } };
            } else {
                return Ok(e);
            }
        }
    }

    fn number(&self, at: Pos, text: &str) -> R<Ex> {
        let bad = || fail(at, format!("'{text}' is not a number that C++ knows"));
        let hex = text.starts_with("0x") || text.starts_with("0X");
        let lower = text.to_ascii_lowercase();
        if !hex && !lower.starts_with("0b") && lower.contains(['.', 'e']) {
            let single = lower.ends_with('f');
            let digits = lower.trim_end_matches(['f', 'l']);
            let Ok(v) = digits.parse::<f64>() else { return bad() };
            return Ok(if single { Ex::Num(Ty::FLOAT, u64::from(digits.parse::<f32>().unwrap_or(v as f32).to_bits())) } else { Ex::Num(Ty::DOUBLE, v.to_bits()) });
        }
        let Some((v, decimal, suffix)) = whole(text) else {
            return if lower.bytes().all(|b| b.is_ascii_digit()) { fail(at, format!("integer constant '{text}' is too large for its type")) } else { bad() };
        };
        let suffix = suffix.to_ascii_lowercase();
        let unsigned = suffix.contains('u');
        let longs = suffix.matches('l').count();
        if suffix.len() != longs + unsigned as usize || longs > 2 {
            return bad();
        }
        let t = match (longs, unsigned) {
            (2, true) => Ty::ULLONG,
            (2, false) => if v > i64::MAX as u64 { Ty::ULLONG } else { Ty::LLONG },
            (l, u) => {
                let (signed, un) = if l == 1 { (Ty::LONG, Ty::ULONG) } else { (Ty::INT, Ty::UINT) };
                if !u && v <= i32::MAX as u64 {
                    signed
                } else if (u || !decimal) && v <= u64::from(u32::MAX) {
                    un
                } else if u || v > i64::MAX as u64 {
                    Ty::ULLONG
                } else {
                    Ty::LLONG
                }
            }
        };
        Ok(Ex::Num(t, v))
    }

    fn primary(&mut self) -> R<Expr> {
        let at = self.at();
        let leaf = |k| Ok(Expr { at, depth: 1, k });
        match self.tok().clone() {
            Tok::Number(n) => {
                let k = self.number(at, &n)?;
                self.step();
                leaf(k)
            }
            Tok::Char(c) => {
                self.step();
                leaf(Ex::Num(Ty::CHAR, u64::from(c)))
            }
            Tok::Text(t) => {
                self.step();
                let mut all = t.to_vec();
                while let Tok::Text(t) = self.tok() {
                    all.extend_from_slice(t);
                    self.step();
                }
                leaf(Ex::Text(all.into()))
            }
            Tok::Sign("(") => {
                self.step();
                let e = self.deeper(Self::expr)?;
                self.need(")")?;
                Ok(e)
            }
            Tok::Sign("[") => self.lambda(),
            Tok::Sign("::") => {
                self.step();
                self.deeper(Self::primary)
            }
            Tok::Word(w) => {
                self.check_unsupported()?;
                self.check_template()?;
                match &*w {
                    "true" | "false" => {
                        self.step();
                        return leaf(Ex::Num(Ty::BOOL, (&*w == "true") as u64));
                    }
                    "nullptr" => {
                        self.step();
                        return leaf(Ex::Num(Ty::NULL, 0));
                    }
                    "this" => {
                        self.step();
                        return leaf(Ex::This);
                    }
                    "static_cast" | "reinterpret_cast" | "const_cast" | "dynamic_cast" => {
                        if &*w == "dynamic_cast" {
                            return unsupported(at, "dynamic_cast is");
                        }
                        self.step();
                        self.need("<")?;
                        let ty = self.whole_type()?;
                        self.need_close()?;
                        self.need("(")?;
                        let e = self.expr()?;
                        self.need(")")?;
                        return Ok(Expr { at, depth: e.depth + 1, k: Ex::Cast(ty, Box::new(e), &*w != "static_cast") });
                    }
                    _ => {}
                }
                if self.is_type(0) && !matches!(&*w, "struct" | "class" | "union" | "enum" | "static" | "extern" | "typedef" | "auto") {
                    let n = self.type_name(0);
                    // `Mode::IDLE` or `Counter::total`
                    if !(n > 0 && self.is_at(n, "::")) {
                        let s = self.spec()?;
                        let args = if self.take("(") {
                            self.list(")")?
                        } else if self.is("{") {
                            self.braces()?
                        } else {
                            return self.expected("'('");
                        };
                        let depth = 1 + args.iter().map(|a| a.depth).max().unwrap_or(0);
                        return Ok(Expr { at, depth, k: Ex::Make(s.ty, args) });
                    }
                }
                if KEYWORDS.contains(&&*w) || SPECIFIERS.contains(&&*w) {
                    let found = self.found()?;
                    return fail(at, format!("expected an expression {found}"));
                }
                self.step();
                if &*w == "std" && self.take("::") {
                    return self.deeper(Self::primary);
                }
                if !self.is("::") {
                    return leaf(Ex::Name(w));
                }
                let mut path = vec![w];
                while self.take("::") {
                    path.push(self.word("a name")?);
                }
                leaf(Ex::Scoped(path))
            }
            _ => {
                let found = self.found()?;
                fail(at, format!("expected an expression {found}"))
            }
        }
    }

    fn lambda(&mut self) -> R<Expr> {
        let at = self.at();
        self.step();
        if (self.is("&") || self.is("=")) && self.is_at(1, "]") {
            self.step();
        }
        if !self.take("]") {
            return unsupported(at, "Lambdas that capture variables are");
        }
        let params = if self.take("(") { self.params()?.0 } else { Vec::new() };
        self.take("mutable");
        let ret = if self.take("->") { self.whole_type()? } else { TypeX { at, k: Tx::Auto } };
        let order = self.i as u32;
        self.need("{")?;
        let class = std::mem::take(&mut self.class);
        let body = self.deeper(Self::block);
        self.class = class;
        let f = FuncX {
            at, name: "lambda".into(), owner: None, role: Role::Plain, ret, params, variadic: false, body: Some(body?), starts: Vec::new(), fixed: true, virt: false,
            pure: false, steady: false, explicit: false, deleted: false, over: false, native: None, order,
        };
        Ok(Expr { at, depth: 1, k: Ex::Lambda(Rc::new(f)) })
    }
}

/// The bracket that closes the one at `open`.
fn matching(toks: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0;
    for (i, t) in toks.iter().enumerate().skip(open) {
        match t.tok {
            Tok::Sign("(" | "[" | "{") => depth += 1,
            Tok::Sign(")" | "]" | "}") => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}
