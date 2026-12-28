//! The ns-eel2 expression language used by preset equations.
//! Precedence and numeric quirks follow ns-eel2's preprocessor and x86 code.

use std::collections::HashMap;

const CLOSE: f64 = 0.00001;
const MAX_LOOP: i64 = 1_048_576;
/// Loop rounds and filled cells one preset may use per frame, so that nested loops cannot hang us.
pub const BUDGET: i64 = 10_000_000;
/// Deepest nesting allowed; reading and running a formula recurse this far.
const MAX_DEPTH: usize = 300;
const BLOCK: usize = 65_536;
const BLOCKS: usize = 128;

#[derive(Default)]
pub struct Mem(Vec<Option<Box<[f64]>>>);

impl Mem {
    fn index(i: f64) -> Option<usize> {
        let i = i + 0.0001;
        (i >= 0.0 && i < (BLOCK * BLOCKS) as f64).then_some(i as usize)
    }
    fn read(&self, i: f64) -> f64 {
        Self::index(i)
            .and_then(|i| self.0.get(i / BLOCK)?.as_ref().map(|b| b[i % BLOCK]))
            .unwrap_or(0.0)
    }
    fn slot(&mut self, i: f64) -> Option<&mut f64> {
        let i = Self::index(i)?;
        if self.0.len() <= i / BLOCK {
            self.0.resize_with(i / BLOCK + 1, || None);
        }
        let block = self.0[i / BLOCK].get_or_insert_with(|| vec![0.0; BLOCK].into());
        Some(&mut block[i % BLOCK])
    }
}

/// State shared by every equation block of one preset: `gmegabuf` and `reg00`-`reg99`.
pub struct Globals {
    pub mem: Mem,
    pub regs: [f64; 100],
    pub budget: i64,
}

impl Globals {
    /// Uses up to `n` rounds of the budget and returns how many were left.
    fn take(&mut self, n: i64) -> i64 {
        let n = n.clamp(0, self.budget);
        self.budget -= n;
        n
    }
}

impl Default for Globals {
    fn default() -> Self {
        Globals { mem: Mem::default(), regs: [0.0; 100], budget: BUDGET }
    }
}

/// One variable scope with its own `megabuf`.
#[derive(Default)]
pub struct Vm {
    pub vars: Vec<f64>,
    names: HashMap<String, usize>,
    mem: Mem,
}

impl Vm {
    pub fn idx(&mut self, name: &str) -> usize {
        if let Some(&i) = self.names.get(name) {
            return i;
        }
        self.vars.push(0.0);
        self.names.insert(name.to_string(), self.vars.len() - 1);
        self.vars.len() - 1
    }
    pub fn indices<const N: usize>(&mut self, names: [&str; N]) -> [usize; N] {
        names.map(|n| self.idx(n))
    }
    pub fn read<const N: usize>(&self, idx: &[usize; N]) -> [f64; N] {
        idx.map(|i| self.vars[i])
    }
    pub fn get(&self, name: &str) -> f64 {
        self.names.get(name).map_or(0.0, |&i| self.vars[i])
    }
    pub fn compile(&mut self, src: &str) -> Result<Code, String> {
        let toks = tokenize(src)?;
        let mut p = Parser { toks, pos: 0, vm: self, depth: 0, height: 0 };
        let code = p.block()?;
        match p.peek() {
            None => Ok(Code(code)),
            Some(t) => Err(format!("unexpected {t:?}")),
        }
    }
    pub fn run(&mut self, code: &Code, g: &mut Globals) -> f64 {
        code.0.eval(self, g)
    }
}

pub struct Code(E);

enum E {
    Num(f64),
    Var(usize),
    Reg(usize),
    Mem(bool, Box<E>),
    Set(Box<E>, Box<E>),
    OpSet(fn(f64, f64) -> f64, Box<E>, Box<E>),
    Add(Box<E>, Box<E>),
    Sub(Box<E>, Box<E>),
    Mul(Box<E>, Box<E>),
    Un(fn(f64) -> f64, Box<E>),
    Bin(fn(f64, f64) -> f64, Box<E>, Box<E>),
    And(Box<E>, Box<E>),
    Or(Box<E>, Box<E>),
    If(Box<E>, Box<E>, Box<E>),
    Loop(Box<E>, Box<E>),
    While(Box<E>),
    Rand(Box<E>),
    /// memset / memcpy
    Fill(Box<[E; 3]>),
    Copy(Box<[E; 3]>),
    Block(Vec<E>),
}

fn truthy(x: f64) -> bool {
    x.abs() > CLOSE
}
fn b(x: bool) -> f64 {
    x as u8 as f64
}
fn modulo(x: f64, y: f64) -> f64 {
    let y = y.abs().round_ties_even() as u32;
    if y == 0 { 0.0 } else { (x.abs().round_ties_even() as u32 % y) as f64 }
}
fn bit_or(x: f64, y: f64) -> f64 {
    (x.round_ties_even() as i64 | y.round_ties_even() as i64) as f64
}
fn bit_and(x: f64, y: f64) -> f64 {
    (x.round_ties_even() as i64 & y.round_ties_even() as i64) as f64
}
fn sigmoid(x: f64, c: f64) -> f64 {
    let t = 1.0 + (-x * c).exp();
    if t.abs() > CLOSE { 1.0 / t } else { 0.0 }
}
fn sign(x: f64) -> f64 {
    if x == 0.0 { 0.0 } else { x.signum() }
}

impl E {
    fn eval(&self, vm: &mut Vm, g: &mut Globals) -> f64 {
        match self {
            E::Num(n) => *n,
            E::Var(i) => vm.vars[*i],
            E::Reg(i) => g.regs[*i],
            E::Mem(global, i) => {
                let i = i.eval(vm, g);
                if *global { g.mem.read(i) } else { vm.mem.read(i) }
            }
            E::Set(l, r) => {
                let v = r.eval(vm, g);
                l.store(v, vm, g)
            }
            E::OpSet(f, l, r) => {
                let v = r.eval(vm, g);
                let old = l.eval(vm, g);
                l.store(f(old, v), vm, g)
            }
            E::Add(x, y) => x.eval(vm, g) + y.eval(vm, g),
            E::Sub(x, y) => x.eval(vm, g) - y.eval(vm, g),
            E::Mul(x, y) => x.eval(vm, g) * y.eval(vm, g),
            E::Un(f, x) => f(x.eval(vm, g)),
            E::Bin(f, x, y) => {
                let x = x.eval(vm, g);
                f(x, y.eval(vm, g))
            }
            E::And(x, y) => b(truthy(x.eval(vm, g)) && truthy(y.eval(vm, g))),
            E::Or(x, y) => b(truthy(x.eval(vm, g)) || truthy(y.eval(vm, g))),
            E::If(c, x, y) => {
                if truthy(c.eval(vm, g)) { x.eval(vm, g) } else { y.eval(vm, g) }
            }
            E::Loop(n, body) => {
                let n = (n.eval(vm, g).round_ties_even() as i64).min(MAX_LOOP);
                let mut v = 0.0;
                for _ in 0..n {
                    if g.take(1) == 0 {
                        break;
                    }
                    v = body.eval(vm, g);
                }
                v
            }
            E::While(body) => {
                for _ in 0..MAX_LOOP {
                    if g.take(1) == 0 || !truthy(body.eval(vm, g)) {
                        break;
                    }
                }
                0.0
            }
            E::Rand(x) => crate::milkdrop::frand() as f64 * x.eval(vm, g).floor().max(1.0),
            E::Fill(a) => {
                let [d, v, n] = a.each_ref().map(|e| e.eval(vm, g));
                for i in 0..g.take(n as i64) {
                    let Some(s) = vm.mem.slot(d + i as f64) else { break };
                    *s = v;
                }
                d
            }
            E::Copy(a) => {
                let [d, s, n] = a.each_ref().map(|e| e.eval(vm, g));
                let n = g.take((n as i64).min((BLOCK * BLOCKS) as i64));
                let tmp: Vec<f64> = (0..n).map(|i| vm.mem.read(s + i as f64)).collect();
                for (i, v) in tmp.into_iter().enumerate() {
                    let Some(s) = vm.mem.slot(d + i as f64) else { break };
                    *s = v;
                }
                d
            }
            E::Block(v) => v.iter().fold(0.0, |_, e| e.eval(vm, g)),
        }
    }

    fn store(&self, v: f64, vm: &mut Vm, g: &mut Globals) -> f64 {
        let v = if v.is_normal() { v } else { 0.0 };
        match self {
            E::Var(i) => vm.vars[*i] = v,
            E::Reg(i) => g.regs[*i] = v,
            E::Mem(global, i) => {
                let i = i.eval(vm, g);
                let mem = if *global { &mut g.mem } else { &mut vm.mem };
                if let Some(s) = mem.slot(i) {
                    *s = v;
                }
            }
            E::If(c, x, y) => {
                return if truthy(c.eval(vm, g)) { x.store(v, vm, g) } else { y.store(v, vm, g) };
            }
            _ => {}
        }
        v
    }
}

#[derive(Debug, Clone, PartialEq)]
enum T {
    Num(f64),
    Id(String),
    Op(&'static str),
}

const OPS: [&str; 34] = [
    "+=", "-=", "*=", "/=", "%=", "^=", "|=", "&=", "==", "<=", ">=", "!=", "||", "&&", "+", "-",
    "*", "/", "%", "^", "|", "&", "<", ">", "=", "!", "?", ":", "(", ")", "[", "]", ",", ";",
];

fn tokenize(src: &str) -> Result<Vec<T>, String> {
    let src = src.to_ascii_lowercase();
    let mut s = src.as_str();
    let mut out = vec![];
    loop {
        s = s.trim_start();
        let Some(c) = s.chars().next() else { return Ok(out) };
        if let Some(rest) = s.strip_prefix("/*") {
            s = rest.split_once("*/").map_or("", |x| x.1);
        } else if s.starts_with("//") {
            s = s.split_once('\n').map_or("", |x| x.1);
        } else if c.is_ascii_digit() || c == '.' {
            let end = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
            // "1.2.3" is garbage the original also reads as its valid prefix
            let num = s[..end].splitn(3, '.').take(2).collect::<Vec<_>>().join(".");
            out.push(T::Num(num.parse().unwrap_or(0.0)));
            s = &s[end..];
        } else if c.is_ascii_alphabetic() || c == '_' {
            let end = s.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(s.len());
            out.push(T::Id(s[..end].to_string()));
            s = &s[end..];
        } else if let Some(rest) = s.strip_prefix('$') {
            let (v, rest) = if let Some(r) = rest.strip_prefix("phi") {
                (1.61803399, r)
            } else if let Some(r) = rest.strip_prefix("pi") {
                (std::f64::consts::PI, r)
            } else if let Some(r) = rest.strip_prefix('e') {
                (std::f64::consts::E, r)
            } else if let Some(r) = rest.strip_prefix('x') {
                let end = r.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(r.len());
                (u32::from_str_radix(&r[..end], 16).unwrap_or(0) as f64, &r[end..])
            } else {
                return Err("bad $ constant".into());
            };
            out.push(T::Num(v));
            s = rest;
        } else if let Some(op) = OPS.iter().find(|op| s.starts_with(**op)) {
            out.push(T::Op(op));
            s = &s[op.len()..];
        } else {
            return Err(format!("unexpected character {c:?}"));
        }
    }
}

struct Parser<'a> {
    toks: Vec<T>,
    pos: usize,
    vm: &'a mut Vm,
    /// Expressions currently being read, and the height of the last finished tree.
    depth: usize,
    height: usize,
}

type R = Result<E, String>;

impl Parser<'_> {
    fn peek(&self) -> Option<&T> {
        self.toks.get(self.pos)
    }
    fn eat(&mut self, op: &str) -> bool {
        let hit = matches!(self.peek(), Some(T::Op(o)) if *o == op);
        self.pos += hit as usize;
        hit
    }
    fn need(&mut self, op: &str) -> Result<(), String> {
        if self.eat(op) { Ok(()) } else { Err(format!("expected {op:?}, found {:?}", self.peek())) }
    }

    /// Statements separated by `;`, up to a closing `)`, `]`, `,`, `:` or the end.
    fn block(&mut self) -> R {
        let mut v = vec![];
        let mut height = 0;
        loop {
            while self.eat(";") {}
            match self.peek() {
                None | Some(T::Op(")" | "]" | "," | ":")) => break,
                _ => v.push(self.expr(0)?),
            }
            height = height.max(self.height + 1);
            if !matches!(self.peek(), None | Some(T::Op(";" | ")" | "]" | "," | ":"))) {
                return Err(format!("unexpected {:?}", self.peek()));
            }
        }
        self.height = height;
        Ok(if v.len() == 1 { v.pop().unwrap() } else { E::Block(v) })
    }

    fn expr(&mut self, min: u8) -> R {
        self.depth += 1;
        self.limit(self.depth)?;
        self.height = 0;
        let mut l = self.prefix()?;
        let mut height = self.height + 1;
        while let Some(T::Op(op)) = self.peek() {
            let op = *op;
            // Assignment and indexing grab only the operand directly to their left.
            let bp = match op {
                "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "^=" | "|=" | "&=" | "[" => 100,
                "?" => 2,
                "||" | "&&" => 3,
                "==" | "!=" | "<" | ">" | "<=" | ">=" => 4,
                "|" | "&" => 5,
                "+" | "-" => 6,
                "*" | "/" => 7,
                "%" | "^" => 9,
                _ => break,
            };
            if bp < min {
                break;
            }
            self.pos += 1;
            if op == "[" {
                let i = self.block()?;
                self.need("]")?;
                height = height.max(self.height) + 1;
                self.limit(height)?;
                l = match l {
                    E::Var(v) if v == self.vm.idx("gmem") => E::Mem(true, i.into()),
                    l => E::Mem(false, E::Add(l.into(), i.into()).into()),
                };
                continue;
            }
            if op == "?" {
                let x = self.expr(0)?;
                height = height.max(self.height);
                self.height = 0;
                let y = if self.eat(":") { self.expr(2)? } else { E::Num(0.0) };
                height = height.max(self.height) + 1;
                self.limit(height)?;
                l = E::If(l.into(), x.into(), y.into());
                continue;
            }
            let r = self.expr(if bp == 100 { 1 } else { bp + 1 })?;
            height = height.max(self.height) + 1;
            self.limit(height)?;
            let (l2, r) = (Box::new(l), Box::new(r));
            l = match op {
                "=" => E::Set(l2, r),
                "+=" => E::OpSet(|x, y| x + y, l2, r),
                "-=" => E::OpSet(|x, y| x - y, l2, r),
                "*=" => E::OpSet(|x, y| x * y, l2, r),
                "/=" => E::OpSet(|x, y| x / y, l2, r),
                "%=" => E::OpSet(modulo, l2, r),
                "^=" => E::OpSet(f64::powf, l2, r),
                "|=" => E::OpSet(bit_or, l2, r),
                "&=" => E::OpSet(bit_and, l2, r),
                "||" => E::Or(l2, r),
                "&&" => E::And(l2, r),
                "==" => E::Bin(|x, y| b((x - y).abs() < CLOSE), l2, r),
                "!=" => E::Bin(|x, y| b((x - y).abs() >= CLOSE), l2, r),
                "<" => E::Bin(|x, y| b(x < y), l2, r),
                ">" => E::Bin(|x, y| b(x > y), l2, r),
                "<=" => E::Bin(|x, y| b(x <= y), l2, r),
                ">=" => E::Bin(|x, y| b(x >= y), l2, r),
                "|" => E::Bin(bit_or, l2, r),
                "&" => E::Bin(bit_and, l2, r),
                "+" => E::Add(l2, r),
                "-" => E::Sub(l2, r),
                "*" => E::Mul(l2, r),
                "/" => E::Bin(|x, y| x / y, l2, r),
                "%" => E::Bin(modulo, l2, r),
                _ => E::Bin(f64::powf, l2, r),
            };
        }
        self.depth -= 1;
        self.height = height;
        Ok(l)
    }

    fn limit(&self, depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH { Err("formula is nested too deeply".into()) } else { Ok(()) }
    }

    fn prefix(&mut self) -> R {
        let t = self.peek().cloned();
        self.pos += 1;
        match t {
            Some(T::Num(n)) => Ok(E::Num(n)),
            Some(T::Op("-")) => Ok(E::Un(|x| -x, self.expr(8)?.into())),
            Some(T::Op("+")) => self.expr(8),
            Some(T::Op("!")) => Ok(E::Un(|x| b(!truthy(x)), self.expr(8)?.into())),
            Some(T::Op("(")) => {
                let e = self.block()?;
                self.need(")")?;
                Ok(e)
            }
            Some(T::Id(name)) => {
                if self.eat("(") {
                    return self.call(&name);
                }
                if let Some(n) = name.strip_prefix("reg").filter(|n| n.len() == 2) {
                    if let Ok(n) = n.parse::<usize>() {
                        return Ok(E::Reg(n));
                    }
                }
                Ok(E::Var(self.vm.idx(&name)))
            }
            t => Err(format!("unexpected {t:?}")),
        }
    }

    fn call(&mut self, name: &str) -> R {
        let mut args = vec![self.block()?];
        let mut height = self.height;
        while self.eat(",") {
            args.push(self.block()?);
            height = height.max(self.height);
        }
        self.height = height;
        self.need(")")?;
        let n = args.len();
        let mut it = args.into_iter().map(Box::new);
        let mut a = || it.next().unwrap();
        Ok(match (name, n) {
            ("sin", 1) => E::Un(f64::sin, a()),
            ("cos", 1) => E::Un(f64::cos, a()),
            ("tan", 1) => E::Un(f64::tan, a()),
            ("asin", 1) => E::Un(f64::asin, a()),
            ("acos", 1) => E::Un(f64::acos, a()),
            ("atan", 1) => E::Un(f64::atan, a()),
            ("sqr", 1) => E::Un(|x| x * x, a()),
            ("sqrt", 1) => E::Un(|x| x.abs().sqrt(), a()),
            ("invsqrt", 1) => E::Un(|x| 1.0 / x.sqrt(), a()),
            ("exp", 1) => E::Un(f64::exp, a()),
            ("log", 1) => E::Un(f64::ln, a()),
            ("log10", 1) => E::Un(f64::log10, a()),
            ("abs", 1) => E::Un(f64::abs, a()),
            ("sign", 1) => E::Un(sign, a()),
            ("int" | "floor", 1) => E::Un(f64::floor, a()),
            ("ceil", 1) => E::Un(f64::ceil, a()),
            ("bnot", 1) => E::Un(|x| b(!truthy(x)), a()),
            ("rand", 1) => E::Rand(a()),
            ("megabuf", 1) => E::Mem(false, a()),
            ("gmegabuf", 1) => E::Mem(true, a()),
            ("while", 1) => E::While(a()),
            ("freembuf", 1) => *a(),
            ("atan2", 2) => E::Bin(f64::atan2, a(), a()),
            ("pow", 2) => E::Bin(f64::powf, a(), a()),
            ("min", 2) => E::Bin(f64::min, a(), a()),
            ("max", 2) => E::Bin(f64::max, a(), a()),
            ("sigmoid", 2) => E::Bin(sigmoid, a(), a()),
            ("band", 2) => E::Bin(|x, y| b(truthy(x) && truthy(y)), a(), a()),
            ("bor", 2) => E::Bin(|x, y| b(truthy(x) || truthy(y)), a(), a()),
            ("equal", 2) => E::Bin(|x, y| b((x - y).abs() < CLOSE), a(), a()),
            ("above", 2) => E::Bin(|x, y| b(x > y), a(), a()),
            ("below", 2) => E::Bin(|x, y| b(x < y), a(), a()),
            ("assign", 2) => E::Set(a(), a()),
            ("loop", 2) => E::Loop(a(), a()),
            ("exec2", 2) => E::Block(vec![*a(), *a()]),
            ("exec3", 3) => E::Block(vec![*a(), *a(), *a()]),
            ("if", 3) => E::If(a(), a(), a()),
            ("memset", 3) => E::Fill(Box::new([*a(), *a(), *a()])),
            ("memcpy", 3) => E::Copy(Box::new([*a(), *a(), *a()])),
            _ => return Err(format!("unknown function {name}() with {n} argument(s)")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str) -> f64 {
        let mut vm = Vm::default();
        let code = vm.compile(src).unwrap();
        vm.run(&code, &mut Globals::default())
    }

    #[test]
    fn language() {
        for (src, want) in [
            ("1+2*3", 7.0),
            ("-2^2", -4.0),
            ("2^3^2", 64.0), // left-associative, as in ns-eel2
            ("2*7%4", 6.0),  // % binds tighter than *
            ("x=3; x+=2; x", 5.0),
            ("a=b=4; a+b", 8.0),
            ("1+a=3", 4.0), // assignment takes only the operand next to it
            ("x = 1 ? 5 : 6; x", 5.0),
            ("if(above(2,1), 10, 20)", 10.0),
            ("n=0; loop(5, n=n+1; n+=1); n", 10.0),
            ("n=0; while(n+=1; n<7); n", 7.0),
            ("megabuf(3)=9; megabuf(3)+megabuf(4)", 9.0),
            ("gmem[2]=5; gmegabuf(2)", 5.0),
            ("reg07=2; REG07*2", 4.0),
            ("x=1/0; x", 0.0), // stores drop infinities
            ("equal(0.000001,0) && !0", 1.0),
            (".5+$pi*0", 0.5),
            ("exec2(q=3,q*2)", 6.0),
            ("int(2.9)", 2.0),
        ] {
            assert_eq!(run(src), want, "{src}");
        }
    }

    #[test]
    fn runaway_code_is_stopped() {
        assert!(run("loop(1000000, loop(1000000, n+=1)); n") < BUDGET as f64);
        assert!(run("while(while(n+=1)); n") <= BUDGET as f64);
        assert_eq!(run("loop(1000000, memset(0,1,8000000)); megabuf(5)"), 1.0);
        let nested = |n: usize| format!("x={}1{}", "(".repeat(n), ")".repeat(n));
        assert_eq!(run(&nested(100)), 1.0);
        assert_eq!(run(&"+1".repeat(200)), 200.0);
        let chain = "+1".repeat(290);
        let chains = format!("{}1{}", "(".repeat(100), format!("{chain})").repeat(100));
        for src in [nested(20000), "+1".repeat(20000), "-".repeat(20000), "a=".repeat(20000), chains] {
            assert!(Vm::default().compile(&src).is_err());
        }
    }

    #[test]
    fn rejects_bad_code() {
        for src in ["x=(1+2", "foo(1)", "a=1 b=2", "sin(1,2)", "1+"] {
            assert!(Vm::default().compile(src).is_err(), "{src}");
        }
    }
}
