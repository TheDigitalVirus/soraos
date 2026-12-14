//! Interpretador da IR do naga (o WGSL validado) para os estágios de vértice
//! e de fragmento.
//!
//! - Expressões são avaliadas onde o naga as "emite" (`Statement::Emit`) e
//!   guardadas por handle; as que não precisam de emissão (literais,
//!   constantes, argumentos, variáveis) são avaliadas na hora em que são lidas.
//! - Ponteiros são uma raiz (variável local ou global) + caminho de índices.
//! - Acesso fora do tamanho é limitado ao último elemento (o WebGPU permite).
//! - Cada invocação tem um orçamento de passos ([`STEP_LIMIT`]): um laço
//!   infinito vira erro, não trava o app.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use naga::{
    AddressSpace, ArraySize, BinaryOperator as Bin, Expression as E, Function, Handle, Literal,
    MathFunction as Mf, Module, RelationalFunction, ScalarKind, Statement as St, TypeInner,
    UnaryOperator as Un,
};

use crate::value::{Ptr, Root, Sc, Val};

/// Passos (expressões + comandos) por invocação de shader.
pub const STEP_LIMIT: u64 = 200_000;
/// Maior array criado pelo shader.
const MAX_ARRAY: u32 = 4096;

pub type R<T> = Result<T, String>;

fn err<T>(msg: &str) -> R<T> {
    Err(msg.to_string())
}

/// Como a invocação terminou.
pub enum Outcome {
    Ret(Option<Val>),
    /// `discard` no fragmento.
    Kill,
}

enum Flow {
    Next,
    Break,
    Continue,
    Ret(Option<Val>),
    Kill,
}

/// Estado de uma chamada de função.
struct Frame<'f> {
    f: &'f Function,
    args: Vec<Val>,
    locals: Vec<Val>,
    values: Vec<Option<Val>>,
}

pub struct Interp<'a> {
    pub m: &'a Module,
    /// Valor de cada expressão global (constantes), por índice.
    pub consts: &'a [Option<Val>],
    /// Globais somente leitura (uniform/storage), por índice da global.
    pub ro: &'a [Option<Val>],
    /// Globais `private` desta invocação.
    pub privates: Vec<Option<Val>>,
    steps: u64,
    depth: u32,
    /// Vetores reaproveitados entre chamadas (evita alocar a cada pixel).
    pool: Vec<(Vec<Val>, Vec<Option<Val>>)>,
}

impl<'a> Interp<'a> {
    pub fn new(m: &'a Module, consts: &'a [Option<Val>], ro: &'a [Option<Val>]) -> Self {
        Self {
            m,
            consts,
            ro,
            privates: Vec::new(),
            steps: 0,
            depth: 0,
            pool: Vec::new(),
        }
    }

    /// Prepara as globais `private` (valor inicial ou zero) e zera o
    /// orçamento de passos. Chamar antes de cada invocação.
    pub fn reset(&mut self) -> R<()> {
        self.steps = 0;
        self.privates.clear();
        for (h, g) in self.m.global_variables.iter() {
            let v = if g.space == AddressSpace::Private {
                Some(match g.init {
                    Some(init) => const_val(self.consts, init)?,
                    None => zero(self.m, g.ty)?,
                })
            } else {
                None
            };
            debug_assert_eq!(self.privates.len(), h.index());
            self.privates.push(v);
        }
        Ok(())
    }

    fn step(&mut self) -> R<()> {
        self.steps += 1;
        if self.steps > STEP_LIMIT {
            return err("o shader passou do limite de passos (laço longo demais?)");
        }
        Ok(())
    }

    /// Roda `f` com `args`.
    pub fn call(&mut self, f: &Function, args: Vec<Val>) -> R<Outcome> {
        if self.depth > 32 {
            return err("chamadas aninhadas demais");
        }
        self.depth += 1;
        let (mut locals, mut values) = self.pool.pop().unwrap_or_default();
        locals.clear();
        for (_, l) in f.local_variables.iter() {
            locals.push(zero(self.m, l.ty)?);
        }
        values.clear();
        values.resize(f.expressions.len(), None);
        let mut fr = Frame {
            f,
            args,
            locals,
            values,
        };
        // Valores iniciais das locais (expressões constantes da função).
        for (h, l) in f.local_variables.iter() {
            if let Some(init) = l.init {
                let v = self.eval(&mut fr, init)?;
                fr.locals[h.index()] = v;
            }
        }
        let flow = self.block(&mut fr, &f.body);
        self.depth -= 1;
        self.pool.push((fr.locals, fr.values));
        Ok(match flow? {
            Flow::Kill => Outcome::Kill,
            Flow::Ret(v) => Outcome::Ret(v),
            _ => Outcome::Ret(None),
        })
    }

    fn block(&mut self, fr: &mut Frame<'_>, b: &naga::Block) -> R<Flow> {
        for s in b.iter() {
            self.step()?;
            match s {
                St::Emit(range) => {
                    for h in range.clone() {
                        let v = self.compute(fr, h)?;
                        fr.values[h.index()] = Some(v);
                    }
                }
                St::Block(inner) => match self.block(fr, inner)? {
                    Flow::Next => {}
                    other => return Ok(other),
                },
                St::If {
                    condition,
                    accept,
                    reject,
                } => {
                    let c = self.eval(fr, *condition)?.scalar()?.b()?;
                    match self.block(fr, if c { accept } else { reject })? {
                        Flow::Next => {}
                        other => return Ok(other),
                    }
                }
                St::Switch { selector, cases } => {
                    let sel = self.eval(fr, *selector)?.scalar()?;
                    let mut matched = false;
                    let mut flow = Flow::Next;
                    for case in cases {
                        if !matched {
                            matched = match case.value {
                                naga::SwitchValue::I32(v) => sel == Sc::I(v),
                                naga::SwitchValue::U32(v) => sel == Sc::U(v),
                                naga::SwitchValue::Default => false,
                            };
                        }
                        if matched {
                            flow = self.block(fr, &case.body)?;
                            if !case.fall_through || !matches!(flow, Flow::Next) {
                                break;
                            }
                        }
                    }
                    if !matched
                        && let Some(def) = cases
                            .iter()
                            .position(|c| matches!(c.value, naga::SwitchValue::Default))
                    {
                        for case in &cases[def..] {
                            flow = self.block(fr, &case.body)?;
                            if !case.fall_through || !matches!(flow, Flow::Next) {
                                break;
                            }
                        }
                    }
                    match flow {
                        Flow::Next | Flow::Break => {}
                        other => return Ok(other),
                    }
                }
                St::Loop {
                    body,
                    continuing,
                    break_if,
                } => loop {
                    self.step()?;
                    match self.block(fr, body)? {
                        Flow::Break => break,
                        Flow::Ret(v) => return Ok(Flow::Ret(v)),
                        Flow::Kill => return Ok(Flow::Kill),
                        Flow::Next | Flow::Continue => {}
                    }
                    match self.block(fr, continuing)? {
                        Flow::Ret(v) => return Ok(Flow::Ret(v)),
                        Flow::Kill => return Ok(Flow::Kill),
                        _ => {}
                    }
                    if let Some(c) = break_if
                        && self.eval(fr, *c)?.scalar()?.b()?
                    {
                        break;
                    }
                },
                St::Break => return Ok(Flow::Break),
                St::Continue => return Ok(Flow::Continue),
                St::Return { value } => {
                    let v = match value {
                        Some(h) => Some(self.eval(fr, *h)?),
                        None => None,
                    };
                    return Ok(Flow::Ret(v));
                }
                St::Kill => return Ok(Flow::Kill),
                St::Store { pointer, value } => {
                    let p = match self.eval(fr, *pointer)? {
                        Val::P(p) => p,
                        _ => return err("store sem ponteiro"),
                    };
                    let v = self.eval(fr, *value)?;
                    self.store(fr, p, v)?;
                }
                St::Call {
                    function,
                    arguments,
                    result,
                } => {
                    let mut args = Vec::with_capacity(arguments.len());
                    for a in arguments {
                        args.push(self.eval(fr, *a)?);
                    }
                    let m = self.m;
                    let callee = &m.functions[*function];
                    match self.call(callee, args)? {
                        Outcome::Kill => return Ok(Flow::Kill),
                        Outcome::Ret(v) => {
                            if let (Some(r), Some(v)) = (result, v) {
                                fr.values[r.index()] = Some(v);
                            }
                        }
                    }
                }
                _ => return err("comando de shader não suportado pela GPU de software"),
            }
        }
        Ok(Flow::Next)
    }

    /// Valor de uma expressão: o emitido, ou calculado agora.
    fn eval(&mut self, fr: &mut Frame<'_>, h: Handle<E>) -> R<Val> {
        if let Some(v) = &fr.values[h.index()] {
            return Ok(v.clone());
        }
        let v = self.compute(fr, h)?;
        // Só guarda o que não depende de quando é lido.
        if matches!(
            fr.f.expressions[h],
            E::Literal(_) | E::Constant(_) | E::ZeroValue(_)
        ) {
            fr.values[h.index()] = Some(v.clone());
        }
        Ok(v)
    }

    fn compute(&mut self, fr: &mut Frame<'_>, h: Handle<E>) -> R<Val> {
        self.step()?;
        let m = self.m;
        let f = fr.f;
        Ok(match &f.expressions[h] {
            E::Literal(l) => literal(*l)?,
            E::Constant(c) => const_val(self.consts, m.constants[*c].init)?,
            E::ZeroValue(ty) => zero(m, *ty)?,
            E::Compose { ty, components } => {
                let mut cs = Vec::with_capacity(components.len());
                for c in components {
                    cs.push(self.eval(fr, *c)?);
                }
                compose(m, *ty, cs)?
            }
            E::Access { base, index } => {
                let i = self.eval(fr, *index)?.scalar()?.index()?;
                match self.eval(fr, *base)? {
                    Val::P(p) => Val::P(p.push(i)?),
                    v => v.element(i)?,
                }
            }
            E::AccessIndex { base, index } => match self.eval(fr, *base)? {
                Val::P(p) => Val::P(p.push(*index)?),
                v => v.element(*index)?,
            },
            E::Splat { size, value } => {
                let s = self.eval(fr, *value)?.scalar()?;
                Val::V(*size as u8, [s; 4])
            }
            E::Swizzle {
                size,
                vector,
                pattern,
            } => {
                let (n, c) = self.eval(fr, *vector)?.comps()?;
                let mut out = [Sc::F(0.0); 4];
                for i in 0..*size as usize {
                    let k = pattern[i] as usize;
                    if k >= n {
                        return err("swizzle fora do vetor");
                    }
                    out[i] = c[k];
                }
                Val::V(*size as u8, out)
            }
            E::FunctionArgument(i) => fr
                .args
                .get(*i as usize)
                .cloned()
                .ok_or_else(|| "argumento inexistente".to_string())?,
            E::GlobalVariable(g) => Val::P(Ptr::new(Root::Global(g.index() as u32))),
            E::LocalVariable(l) => Val::P(Ptr::new(Root::Local(l.index() as u32))),
            E::Load { pointer } => match self.eval(fr, *pointer)? {
                Val::P(p) => self.load(fr, &p)?,
                _ => return err("load sem ponteiro"),
            },
            E::Unary { op, expr } => unary(*op, self.eval(fr, *expr)?)?,
            E::Binary { op, left, right } => {
                let l = self.eval(fr, *left)?;
                let r = self.eval(fr, *right)?;
                binary(*op, l, r)?
            }
            E::Select {
                condition,
                accept,
                reject,
            } => {
                let c = self.eval(fr, *condition)?;
                let a = self.eval(fr, *accept)?;
                let b = self.eval(fr, *reject)?;
                select(c, a, b)?
            }
            E::Relational { fun, argument } => {
                let (n, c) = self.eval(fr, *argument)?.comps()?;
                let bools = c[..n]
                    .iter()
                    .map(|s| s.b())
                    .collect::<Result<Vec<_>, _>>()?;
                match fun {
                    RelationalFunction::All => Val::S(Sc::B(bools.iter().all(|&b| b))),
                    RelationalFunction::Any => Val::S(Sc::B(bools.iter().any(|&b| b))),
                    _ => return err("função relacional não suportada"),
                }
            }
            E::Math {
                fun,
                arg,
                arg1,
                arg2,
                arg3: _,
            } => {
                let a = self.eval(fr, *arg)?;
                let b = match arg1 {
                    Some(x) => Some(self.eval(fr, *x)?),
                    None => None,
                };
                let c = match arg2 {
                    Some(x) => Some(self.eval(fr, *x)?),
                    None => None,
                };
                math(*fun, a, b, c)?
            }
            E::As { expr, target } => {
                if target.width != 4 && target.kind != ScalarKind::Bool {
                    return err("só tipos de 32 bits");
                }
                convert(self.eval(fr, *expr)?, target.kind, false)?
            }
            E::Bitcast { expr, ty } => {
                let kind = match m.types[*ty].inner {
                    TypeInner::Scalar(s) | TypeInner::Vector { scalar: s, .. } => s.kind,
                    _ => return err("bitcast para tipo não escalar"),
                };
                convert(self.eval(fr, *expr)?, kind, true)?
            }
            E::CallResult(_) => return err("resultado de chamada não definido"),
            _ => return err("expressão de shader não suportada pela GPU de software"),
        })
    }

    fn load(&self, fr: &Frame<'_>, p: &Ptr) -> R<Val> {
        // Caminho curto no valor de origem, sem copiar o todo quando dá.
        let mut v = match p.root {
            Root::Local(i) => &fr.locals[i as usize],
            Root::Global(i) => {
                let i = i as usize;
                match (self.privates.get(i), self.ro.get(i)) {
                    (Some(Some(v)), _) => v,
                    (_, Some(Some(v))) => v,
                    _ => return err("global sem valor (bind group faltando?)"),
                }
            }
        };
        let path = p.path();
        for (k, &i) in path.iter().enumerate() {
            match v {
                Val::C(items) if !items.is_empty() => {
                    v = &items[(i as usize).min(items.len() - 1)];
                }
                _ => {
                    // Vetor/matriz: o resto do caminho sai de cópias.
                    let mut out = v.element(i)?;
                    for &j in &path[k + 1..] {
                        out = out.element(j)?;
                    }
                    return Ok(out);
                }
            }
        }
        Ok(v.clone())
    }

    fn store(&mut self, fr: &mut Frame<'_>, p: Ptr, v: Val) -> R<()> {
        let target = match p.root {
            Root::Local(i) => &mut fr.locals[i as usize],
            Root::Global(i) => match self.privates.get_mut(i as usize) {
                Some(Some(t)) => t,
                _ => return err("escrita em global somente leitura"),
            },
        };
        store_path(target, p.path(), v)
    }
}

fn store_path(target: &mut Val, path: &[u32], v: Val) -> R<()> {
    match path {
        [] => {
            *target = v;
            Ok(())
        }
        [i] => target.set_element(*i, v).map_err(String::from),
        [i, rest @ ..] => match target {
            Val::C(_) => store_path(target.element_mut(*i)?, rest, v),
            Val::M { .. } => {
                let mut col = target.element(*i)?;
                store_path(&mut col, rest, v)?;
                target.set_element(*i, col).map_err(String::from)
            }
            _ => err("caminho de ponteiro inválido"),
        },
    }
}

fn literal(l: Literal) -> R<Val> {
    Ok(Val::S(match l {
        Literal::F32(v) => Sc::F(v),
        Literal::F64(v) => Sc::F(v as f32),
        Literal::AbstractFloat(v) => Sc::F(v as f32),
        Literal::I32(v) => Sc::I(v),
        Literal::AbstractInt(v) => Sc::I(v as i32),
        Literal::U32(v) => Sc::U(v),
        Literal::Bool(v) => Sc::B(v),
        _ => return err("literal de tipo não suportado"),
    }))
}

fn const_val(consts: &[Option<Val>], h: Handle<E>) -> R<Val> {
    consts
        .get(h.index())
        .cloned()
        .flatten()
        .ok_or_else(|| "constante não suportada".to_string())
}

fn scalar_zero(kind: ScalarKind) -> Sc {
    match kind {
        ScalarKind::Float | ScalarKind::AbstractFloat => Sc::F(0.0),
        ScalarKind::Sint | ScalarKind::AbstractInt => Sc::I(0),
        ScalarKind::Uint => Sc::U(0),
        ScalarKind::Bool => Sc::B(false),
    }
}

/// Valor zero de um tipo.
pub fn zero(m: &Module, ty: Handle<naga::Type>) -> R<Val> {
    Ok(match &m.types[ty].inner {
        TypeInner::Scalar(s) => Val::S(scalar_zero(s.kind)),
        TypeInner::Vector { size, scalar } => Val::V(*size as u8, [scalar_zero(scalar.kind); 4]),
        TypeInner::Matrix { columns, rows, .. } => Val::M {
            cols: *columns as u8,
            rows: *rows as u8,
            d: [0.0; 16],
        },
        TypeInner::Array {
            base,
            size: ArraySize::Constant(n),
            ..
        } => {
            if n.get() > MAX_ARRAY {
                return err("array grande demais");
            }
            let z = zero(m, *base)?;
            Val::C(vec![z; n.get() as usize])
        }
        TypeInner::Struct { members, .. } => {
            let mut v = Vec::with_capacity(members.len());
            for mem in members {
                v.push(zero(m, mem.ty)?);
            }
            Val::C(v)
        }
        _ => return err("tipo não suportado pela GPU de software"),
    })
}

/// Monta um valor composto (`vec3(a, b)`, `mat4x4(...)`, structs, arrays).
pub fn compose(m: &Module, ty: Handle<naga::Type>, comps: Vec<Val>) -> R<Val> {
    Ok(match &m.types[ty].inner {
        TypeInner::Vector { size, scalar } => {
            let n = *size as usize;
            let mut out = [scalar_zero(scalar.kind); 4];
            let mut k = 0;
            for c in &comps {
                let (cn, cs) = c.comps()?;
                for s in &cs[..cn] {
                    if k >= n {
                        return err("componentes demais no vetor");
                    }
                    out[k] = *s;
                    k += 1;
                }
            }
            if k != n {
                return err("componentes de menos no vetor");
            }
            Val::V(n as u8, out)
        }
        TypeInner::Matrix { columns, rows, .. } => {
            let (c, r) = (*columns as usize, *rows as usize);
            let mut d = [0.0; 16];
            if comps.len() == c {
                for (i, col) in comps.iter().enumerate() {
                    let (n, f) = col.floats()?;
                    if n != r {
                        return err("coluna de tamanho errado");
                    }
                    d[i * 4..i * 4 + r].copy_from_slice(&f[..r]);
                }
            } else if comps.len() == c * r {
                for (i, s) in comps.iter().enumerate() {
                    d[(i / r) * 4 + i % r] = s.scalar()?.f()?;
                }
            } else {
                return err("componentes errados na matriz");
            }
            Val::M {
                cols: c as u8,
                rows: r as u8,
                d,
            }
        }
        TypeInner::Array { .. } | TypeInner::Struct { .. } => Val::C(comps),
        TypeInner::Scalar(_) if comps.len() == 1 => comps.into_iter().next().unwrap_or(Val::f(0.0)),
        _ => return err("composição de tipo não suportado"),
    })
}

/// Valores das expressões globais (constantes), na ordem da arena.
pub fn eval_globals(m: &Module) -> Vec<Option<Val>> {
    let mut out: Vec<Option<Val>> = Vec::with_capacity(m.global_expressions.len());
    for (_, e) in m.global_expressions.iter() {
        let get = |h: Handle<E>, out: &Vec<Option<Val>>| out.get(h.index()).cloned().flatten();
        let v = match e {
            E::Literal(l) => literal(*l).ok(),
            E::Constant(c) => get(m.constants[*c].init, &out),
            E::ZeroValue(ty) => zero(m, *ty).ok(),
            E::Compose { ty, components } => components
                .iter()
                .map(|c| get(*c, &out))
                .collect::<Option<Vec<_>>>()
                .and_then(|cs| compose(m, *ty, cs).ok()),
            E::Splat { size, value } => get(*value, &out)
                .and_then(|v| v.scalar().ok())
                .map(|s| Val::V(*size as u8, [s; 4])),
            E::AccessIndex { base, index } => get(*base, &out).and_then(|v| v.element(*index).ok()),
            E::Unary { op, expr } => get(*expr, &out).and_then(|v| unary(*op, v).ok()),
            E::Binary { op, left, right } => match (get(*left, &out), get(*right, &out)) {
                (Some(l), Some(r)) => binary(*op, l, r).ok(),
                _ => None,
            },
            E::As { expr, target } => {
                get(*expr, &out).and_then(|v| convert(v, target.kind, false).ok())
            }
            _ => None,
        };
        out.push(v);
    }
    out
}

// --- operações ------------------------------------------------------------------

fn map1(v: Val, f: impl Fn(Sc) -> R<Sc>) -> R<Val> {
    Ok(match v {
        Val::S(s) => Val::S(f(s)?),
        Val::V(n, c) => {
            let mut out = c;
            for i in 0..n as usize {
                out[i] = f(c[i])?;
            }
            Val::V(n, out)
        }
        Val::M { cols, rows, d } => {
            let mut out = d;
            for c in 0..cols as usize {
                for r in 0..rows as usize {
                    out[c * 4 + r] = f(Sc::F(d[c * 4 + r]))?.f()?;
                }
            }
            Val::M { cols, rows, d: out }
        }
        _ => return err("operação em valor não numérico"),
    })
}

/// Componente a componente, com escalar repetido quando um lado é vetor.
fn map2(a: Val, b: Val, f: impl Fn(Sc, Sc) -> R<Sc>) -> R<Val> {
    let (na, ca) = a.comps()?;
    let (nb, cb) = b.comps()?;
    let n = na.max(nb);
    if na != nb && na != 1 && nb != 1 {
        return err("vetores de tamanhos diferentes");
    }
    let mut out = [Sc::F(0.0); 4];
    for i in 0..n {
        let x = if na == 1 { ca[0] } else { ca[i] };
        let y = if nb == 1 { cb[0] } else { cb[i] };
        out[i] = f(x, y)?;
    }
    Ok(
        if n == 1 && matches!(a, Val::S(_)) && matches!(b, Val::S(_)) {
            Val::S(out[0])
        } else {
            Val::V(n as u8, out)
        },
    )
}

fn map3(a: Val, b: Val, c: Val, f: impl Fn(f32, f32, f32) -> f32) -> R<Val> {
    let (na, fa) = a.floats()?;
    let (nb, fb) = b.floats()?;
    let (nc, fc) = c.floats()?;
    let n = na.max(nb).max(nc);
    let pick = |v: &[f32; 4], k: usize, i: usize| if k == 1 { v[0] } else { v[i] };
    let mut out = [0.0f32; 4];
    for (i, o) in out.iter_mut().enumerate().take(n) {
        *o = f(pick(&fa, na, i), pick(&fb, nb, i), pick(&fc, nc, i));
    }
    Ok(if n == 1 {
        Val::f(out[0])
    } else {
        Val::vec_f(&out[..n])
    })
}

fn bin_sc(op: Bin, a: Sc, b: Sc) -> R<Sc> {
    use Sc::*;
    Ok(match (a, b) {
        (F(x), F(y)) => match op {
            Bin::Add => F(x + y),
            Bin::Subtract => F(x - y),
            Bin::Multiply => F(x * y),
            Bin::Divide => F(x / y),
            Bin::Modulo => F(x - y * libm::truncf(x / y)),
            Bin::Equal => B(x == y),
            Bin::NotEqual => B(x != y),
            Bin::Less => B(x < y),
            Bin::LessEqual => B(x <= y),
            Bin::Greater => B(x > y),
            Bin::GreaterEqual => B(x >= y),
            _ => return err("operação inválida em f32"),
        },
        (I(x), I(y)) => match op {
            Bin::Add => I(x.wrapping_add(y)),
            Bin::Subtract => I(x.wrapping_sub(y)),
            Bin::Multiply => I(x.wrapping_mul(y)),
            // WGSL: divisão por zero dá o próprio dividendo.
            Bin::Divide => I(if y == 0 { x } else { x.wrapping_div(y) }),
            Bin::Modulo => I(if y == 0 { 0 } else { x.wrapping_rem(y) }),
            Bin::Equal => B(x == y),
            Bin::NotEqual => B(x != y),
            Bin::Less => B(x < y),
            Bin::LessEqual => B(x <= y),
            Bin::Greater => B(x > y),
            Bin::GreaterEqual => B(x >= y),
            Bin::And => I(x & y),
            Bin::InclusiveOr => I(x | y),
            Bin::ExclusiveOr => I(x ^ y),
            _ => return err("operação inválida em i32"),
        },
        (U(x), U(y)) => match op {
            Bin::Add => U(x.wrapping_add(y)),
            Bin::Subtract => U(x.wrapping_sub(y)),
            Bin::Multiply => U(x.wrapping_mul(y)),
            Bin::Divide => U(x.checked_div(y).unwrap_or(x)),
            Bin::Modulo => U(if y == 0 { 0 } else { x % y }),
            Bin::Equal => B(x == y),
            Bin::NotEqual => B(x != y),
            Bin::Less => B(x < y),
            Bin::LessEqual => B(x <= y),
            Bin::Greater => B(x > y),
            Bin::GreaterEqual => B(x >= y),
            Bin::And => U(x & y),
            Bin::InclusiveOr => U(x | y),
            Bin::ExclusiveOr => U(x ^ y),
            Bin::ShiftLeft => U(x.wrapping_shl(y)),
            Bin::ShiftRight => U(x.wrapping_shr(y)),
            _ => return err("operação inválida em u32"),
        },
        (I(x), U(y)) => match op {
            Bin::ShiftLeft => I(x.wrapping_shl(y)),
            Bin::ShiftRight => I(x.wrapping_shr(y)),
            _ => return err("operação inválida entre i32 e u32"),
        },
        (B(x), B(y)) => match op {
            Bin::Equal => B(x == y),
            Bin::NotEqual => B(x != y),
            Bin::And | Bin::LogicalAnd => B(x && y),
            Bin::InclusiveOr | Bin::LogicalOr => B(x || y),
            Bin::ExclusiveOr => B(x ^ y),
            _ => return err("operação inválida em bool"),
        },
        _ => return err("operandos de tipos diferentes"),
    })
}

pub fn binary(op: Bin, l: Val, r: Val) -> R<Val> {
    match (&l, &r) {
        (
            Val::M { cols, rows, d },
            Val::M {
                cols: c2,
                rows: r2,
                d: e,
            },
        ) => match op {
            Bin::Add | Bin::Subtract => {
                if cols != c2 || rows != r2 {
                    return err("matrizes de tamanhos diferentes");
                }
                let mut out = *d;
                for i in 0..16 {
                    out[i] = if op == Bin::Add {
                        d[i] + e[i]
                    } else {
                        d[i] - e[i]
                    };
                }
                Ok(Val::M {
                    cols: *cols,
                    rows: *rows,
                    d: out,
                })
            }
            Bin::Multiply => {
                // (cols × rows) · (c2 × r2), com cols == r2.
                if cols != r2 {
                    return err("matrizes incompatíveis na multiplicação");
                }
                let mut out = [0.0; 16];
                for c in 0..*c2 as usize {
                    for r in 0..*rows as usize {
                        let mut s = 0.0;
                        for k in 0..*cols as usize {
                            s += d[k * 4 + r] * e[c * 4 + k];
                        }
                        out[c * 4 + r] = s;
                    }
                }
                Ok(Val::M {
                    cols: *c2,
                    rows: *rows,
                    d: out,
                })
            }
            _ => err("operação inválida em matrizes"),
        },
        (Val::M { cols, rows, d }, Val::V(n, _)) if op == Bin::Multiply => {
            if *n != *cols {
                return err("matriz e vetor incompatíveis");
            }
            let (_, v) = r.floats()?;
            let mut out = [0.0; 4];
            for (row, o) in out.iter_mut().enumerate().take(*rows as usize) {
                *o = (0..*cols as usize).map(|c| d[c * 4 + row] * v[c]).sum();
            }
            Ok(Val::vec_f(&out[..*rows as usize]))
        }
        (Val::V(n, _), Val::M { cols, rows, d }) if op == Bin::Multiply => {
            if *n != *rows {
                return err("vetor e matriz incompatíveis");
            }
            let (_, v) = l.floats()?;
            let mut out = [0.0; 4];
            for (c, o) in out.iter_mut().enumerate().take(*cols as usize) {
                *o = (0..*rows as usize).map(|row| v[row] * d[c * 4 + row]).sum();
            }
            Ok(Val::vec_f(&out[..*cols as usize]))
        }
        (Val::M { .. }, Val::S(s)) | (Val::S(s), Val::M { .. }) if op == Bin::Multiply => {
            let k = s.f()?;
            let m = if matches!(l, Val::M { .. }) { l } else { r };
            map1(m, |x| Ok(Sc::F(x.f()? * k)))
        }
        _ => map2(l, r, |a, b| bin_sc(op, a, b)),
    }
}

fn unary(op: Un, v: Val) -> R<Val> {
    map1(v, |s| {
        Ok(match (op, s) {
            (Un::Negate, Sc::F(x)) => Sc::F(-x),
            (Un::Negate, Sc::I(x)) => Sc::I(x.wrapping_neg()),
            (Un::LogicalNot, Sc::B(x)) => Sc::B(!x),
            (Un::BitwiseNot, Sc::I(x)) => Sc::I(!x),
            (Un::BitwiseNot, Sc::U(x)) => Sc::U(!x),
            (Un::BitwiseNot, Sc::B(x)) => Sc::B(!x),
            _ => return err("operação unária inválida"),
        })
    })
}

fn select(c: Val, a: Val, b: Val) -> R<Val> {
    match c {
        Val::S(Sc::B(true)) => Ok(a),
        Val::S(Sc::B(false)) => Ok(b),
        Val::V(n, cs) => {
            let (_, ca) = a.comps()?;
            let (_, cb) = b.comps()?;
            let mut out = ca;
            for i in 0..n as usize {
                out[i] = if cs[i].b()? { ca[i] } else { cb[i] };
            }
            Ok(Val::V(n, out))
        }
        _ => err("condição de select não é bool"),
    }
}

/// Conversão (`f32(x)`, `u32(x)`...) ou reinterpretação de bits (`bitcast`).
fn convert(v: Val, kind: ScalarKind, bits: bool) -> R<Val> {
    map1(v, |s| {
        Ok(if bits {
            let raw = match s {
                Sc::F(x) => x.to_bits(),
                Sc::I(x) => x as u32,
                Sc::U(x) => x,
                Sc::B(_) => return err("bitcast de bool"),
            };
            match kind {
                ScalarKind::Float => Sc::F(f32::from_bits(raw)),
                ScalarKind::Sint => Sc::I(raw as i32),
                ScalarKind::Uint => Sc::U(raw),
                _ => return err("bitcast inválido"),
            }
        } else {
            match (kind, s) {
                (ScalarKind::Float, Sc::F(x)) => Sc::F(x),
                (ScalarKind::Float, Sc::I(x)) => Sc::F(x as f32),
                (ScalarKind::Float, Sc::U(x)) => Sc::F(x as f32),
                (ScalarKind::Float, Sc::B(x)) => Sc::F(if x { 1.0 } else { 0.0 }),
                // `as` do Rust já satura e manda NaN para 0, como o WGSL.
                (ScalarKind::Sint, Sc::F(x)) => Sc::I(x as i32),
                (ScalarKind::Sint, Sc::I(x)) => Sc::I(x),
                (ScalarKind::Sint, Sc::U(x)) => Sc::I(x as i32),
                (ScalarKind::Sint, Sc::B(x)) => Sc::I(x as i32),
                (ScalarKind::Uint, Sc::F(x)) => Sc::U(x as u32),
                (ScalarKind::Uint, Sc::I(x)) => Sc::U(x as u32),
                (ScalarKind::Uint, Sc::U(x)) => Sc::U(x),
                (ScalarKind::Uint, Sc::B(x)) => Sc::U(x as u32),
                (ScalarKind::Bool, Sc::F(x)) => Sc::B(x != 0.0),
                (ScalarKind::Bool, Sc::I(x)) => Sc::B(x != 0),
                (ScalarKind::Bool, Sc::U(x)) => Sc::B(x != 0),
                (ScalarKind::Bool, Sc::B(x)) => Sc::B(x),
                _ => return err("conversão inválida"),
            }
        })
    })
}

fn f1(v: Val, f: impl Fn(f32) -> f32) -> R<Val> {
    map1(v, |s| Ok(Sc::F(f(s.f()?))))
}

fn dot(a: &Val, b: &Val) -> R<f32> {
    let (n, x) = a.floats()?;
    let (m, y) = b.floats()?;
    if n != m {
        return err("dot com vetores de tamanhos diferentes");
    }
    Ok((0..n).map(|i| x[i] * y[i]).sum())
}

fn need(v: Option<Val>) -> R<Val> {
    v.ok_or_else(|| "argumento faltando".to_string())
}

fn math(fun: Mf, a: Val, b: Option<Val>, c: Option<Val>) -> R<Val> {
    use libm::*;
    Ok(match fun {
        Mf::Abs => map1(a, |s| {
            Ok(match s {
                Sc::F(x) => Sc::F(fabsf(x)),
                Sc::I(x) => Sc::I(x.wrapping_abs()),
                u => u,
            })
        })?,
        Mf::Min | Mf::Max => {
            let max = fun == Mf::Max;
            map2(a, need(b)?, |x, y| {
                Ok(match (x, y) {
                    (Sc::F(x), Sc::F(y)) => Sc::F(if max { fmaxf(x, y) } else { fminf(x, y) }),
                    (Sc::I(x), Sc::I(y)) => Sc::I(if max { x.max(y) } else { x.min(y) }),
                    (Sc::U(x), Sc::U(y)) => Sc::U(if max { x.max(y) } else { x.min(y) }),
                    _ => return err("min/max com tipos diferentes"),
                })
            })?
        }
        Mf::Clamp => {
            let lo = need(b)?;
            let hi = need(c)?;
            let t = math(Mf::Max, a, Some(lo), None)?;
            math(Mf::Min, t, Some(hi), None)?
        }
        Mf::Saturate => f1(a, |x| x.clamp(0.0, 1.0))?,
        Mf::Cos => f1(a, cosf)?,
        Mf::Cosh => f1(a, coshf)?,
        Mf::Sin => f1(a, sinf)?,
        Mf::Sinh => f1(a, sinhf)?,
        Mf::Tan => f1(a, tanf)?,
        Mf::Tanh => f1(a, tanhf)?,
        Mf::Acos => f1(a, acosf)?,
        Mf::Asin => f1(a, asinf)?,
        Mf::Atan => f1(a, atanf)?,
        Mf::Asinh => f1(a, asinhf)?,
        Mf::Acosh => f1(a, acoshf)?,
        Mf::Atanh => f1(a, atanhf)?,
        Mf::Atan2 => map2(a, need(b)?, |y, x| Ok(Sc::F(atan2f(y.f()?, x.f()?))))?,
        Mf::Radians => f1(a, |x| x * core::f32::consts::PI / 180.0)?,
        Mf::Degrees => f1(a, |x| x * 180.0 / core::f32::consts::PI)?,
        Mf::Ceil => f1(a, ceilf)?,
        Mf::Floor => f1(a, floorf)?,
        // WGSL: arredonda o meio para o par.
        Mf::Round => f1(a, rintf)?,
        Mf::Fract => f1(a, |x| x - floorf(x))?,
        Mf::Trunc => f1(a, truncf)?,
        Mf::Exp => f1(a, expf)?,
        Mf::Exp2 => f1(a, exp2f)?,
        Mf::Log => f1(a, logf)?,
        Mf::Log2 => f1(a, log2f)?,
        Mf::Pow => map2(a, need(b)?, |x, y| Ok(Sc::F(powf(x.f()?, y.f()?))))?,
        Mf::Sqrt => f1(a, sqrtf)?,
        Mf::InverseSqrt => f1(a, |x| 1.0 / sqrtf(x))?,
        Mf::Sign => map1(a, |s| {
            Ok(match s {
                Sc::F(x) => Sc::F(if x > 0.0 {
                    1.0
                } else if x < 0.0 {
                    -1.0
                } else {
                    0.0
                }),
                Sc::I(x) => Sc::I(x.signum()),
                _ => return err("sign inválido"),
            })
        })?,
        Mf::Fma => map3(a, need(b)?, need(c)?, |x, y, z| x * y + z)?,
        Mf::Mix => map3(a, need(b)?, need(c)?, |x, y, t| x * (1.0 - t) + y * t)?,
        Mf::Step => map2(a, need(b)?, |e, x| {
            Ok(Sc::F(if x.f()? >= e.f()? { 1.0 } else { 0.0 }))
        })?,
        Mf::SmoothStep => map3(a, need(b)?, need(c)?, |e0, e1, x| {
            let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        })?,
        Mf::Dot => Val::f(dot(&a, &need(b)?)?),
        Mf::Cross => {
            let (n, x) = a.floats()?;
            let (m, y) = need(b)?.floats()?;
            if n != 3 || m != 3 {
                return err("cross só com vec3");
            }
            Val::vec_f(&[
                x[1] * y[2] - x[2] * y[1],
                x[2] * y[0] - x[0] * y[2],
                x[0] * y[1] - x[1] * y[0],
            ])
        }
        Mf::Length => Val::f(sqrtf(dot(&a, &a)?)),
        Mf::Distance => {
            let d = binary(Bin::Subtract, a, need(b)?)?;
            Val::f(sqrtf(dot(&d, &d)?))
        }
        Mf::Normalize => {
            let len = sqrtf(dot(&a, &a)?);
            f1(a, |x| x / len)?
        }
        Mf::Reflect => {
            // e1 - 2 * dot(e2, e1) * e2
            let n = need(b)?;
            let k = 2.0 * dot(&n, &a)?;
            let scaled = f1(n, |x| x * k)?;
            binary(Bin::Subtract, a, scaled)?
        }
        Mf::FaceForward => {
            // dot(e2, e3) < 0 ? e1 : -e1
            let d = dot(&need(b)?, &need(c)?)?;
            if d < 0.0 { a } else { f1(a, |x| -x)? }
        }
        Mf::Transpose => match a {
            Val::M { cols, rows, d } => {
                let mut out = [0.0; 16];
                for c in 0..cols as usize {
                    for r in 0..rows as usize {
                        out[r * 4 + c] = d[c * 4 + r];
                    }
                }
                Val::M {
                    cols: rows,
                    rows: cols,
                    d: out,
                }
            }
            _ => return err("transpose sem matriz"),
        },
        Mf::Determinant => match a {
            Val::M { cols, rows, d } if cols == rows => {
                let at = |c: usize, r: usize| d[c * 4 + r];
                Val::f(match cols {
                    2 => at(0, 0) * at(1, 1) - at(1, 0) * at(0, 1),
                    3 => {
                        at(0, 0) * (at(1, 1) * at(2, 2) - at(2, 1) * at(1, 2))
                            - at(1, 0) * (at(0, 1) * at(2, 2) - at(2, 1) * at(0, 2))
                            + at(2, 0) * (at(0, 1) * at(1, 2) - at(1, 1) * at(0, 2))
                    }
                    _ => {
                        // Expansão por cofatores na primeira coluna.
                        let mut det = 0.0;
                        for i in 0..4 {
                            let mut sub = [0.0f32; 9];
                            let mut k = 0;
                            for c in 1..4 {
                                for r in 0..4 {
                                    if r != i {
                                        sub[k] = at(c, r);
                                        k += 1;
                                    }
                                }
                            }
                            let m3 = sub[0] * (sub[4] * sub[8] - sub[7] * sub[5])
                                - sub[3] * (sub[1] * sub[8] - sub[7] * sub[2])
                                + sub[6] * (sub[1] * sub[5] - sub[4] * sub[2]);
                            let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
                            det += sign * at(0, i) * m3;
                        }
                        det
                    }
                })
            }
            _ => return err("determinant sem matriz quadrada"),
        },
        _ => return Err(format!("função {fun:?} não suportada pela GPU de software")),
    })
}
