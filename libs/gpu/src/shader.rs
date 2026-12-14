//! Compilação de WGSL (naga: parser + validador) e o que o pipeline precisa
//! saber de cada estágio: entradas, saídas e recursos (bind groups).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use naga::proc::Layouter;
use naga::valid::{Capabilities, ValidationFlags, Validator};
use naga::{
    AddressSpace, Binding, BuiltIn, Expression as E, Function, Handle, Module, ScalarKind,
    ShaderStage, Statement as St, StorageAccess, Type, TypeInner,
};

use crate::interp::eval_globals;
use crate::value::Val;

/// Maior código WGSL aceito.
pub const MAX_SOURCE: usize = 256 * 1024;

/// Módulo WGSL compilado.
pub struct Shader {
    pub module: Module,
    pub layouter: Layouter,
    /// Valores das expressões globais (constantes).
    pub consts: Vec<Option<Val>>,
}

/// Compila e valida `code`. A mensagem de erro aponta a linha.
pub fn compile(code: &str) -> Result<Shader, String> {
    if code.len() > MAX_SOURCE {
        return Err("código WGSL grande demais".into());
    }
    let module = naga::front::wgsl::parse_str(code).map_err(|e| {
        let line = e
            .location(code)
            .map(|l| format!(" (linha {})", l.line_number))
            .unwrap_or_default();
        format!("WGSL: {}{line}", e.message())
    })?;
    Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .map_err(|e| {
            let text = e.emit_to_string(code);
            let first: Vec<&str> = text
                .lines()
                .filter(|l| !l.trim().is_empty())
                .take(4)
                .collect();
            format!("WGSL inválido: {}", first.join(" | "))
        })?;
    let mut layouter = Layouter::default();
    layouter
        .update(module.to_ctx())
        .map_err(|e| format!("WGSL: layout: {e}"))?;
    let consts = eval_globals(&module);
    Ok(Shader {
        module,
        layouter,
        consts,
    })
}

/// De onde vem/para onde vai um valor de entrada ou saída de um estágio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Location(u32),
    Position,
    VertexIndex,
    InstanceIndex,
    FrontFacing,
    FragDepth,
}

/// Uma entrada ou saída: onde, de que tipo e se é interpolada.
#[derive(Debug, Clone, Copy)]
pub struct Io {
    pub slot: Slot,
    pub ty: Handle<Type>,
    pub flat: bool,
    pub linear: bool,
}

/// Forma dos argumentos ou do resultado de um entry point.
#[derive(Debug, Clone)]
pub enum Shape {
    /// Um valor com binding.
    One(Io),
    /// Struct com bindings nos membros.
    Struct(Handle<Type>, Vec<Io>),
}

/// O que o pipeline precisa de um entry point.
pub struct Stage {
    pub index: usize,
    pub inputs: Vec<Shape>,
    pub output: Option<Shape>,
    pub writes_depth: bool,
}

fn slot(b: &Binding) -> Result<(Slot, bool, bool), String> {
    Ok(match b {
        Binding::Location {
            location,
            interpolation,
            ..
        } => (
            Slot::Location(*location),
            *interpolation == Some(naga::Interpolation::Flat),
            *interpolation == Some(naga::Interpolation::Linear),
        ),
        Binding::BuiltIn(BuiltIn::Position { .. }) => (Slot::Position, false, false),
        Binding::BuiltIn(BuiltIn::VertexIndex) => (Slot::VertexIndex, true, false),
        Binding::BuiltIn(BuiltIn::InstanceIndex) => (Slot::InstanceIndex, true, false),
        Binding::BuiltIn(BuiltIn::FrontFacing) => (Slot::FrontFacing, true, false),
        Binding::BuiltIn(BuiltIn::FragDepth) => (Slot::FragDepth, false, false),
        Binding::BuiltIn(b) => {
            return Err(format!("builtin {b:?} não suportado pela GPU de software"));
        }
    })
}

fn shape(m: &Module, ty: Handle<Type>, binding: Option<&Binding>) -> Result<Shape, String> {
    if let Some(b) = binding {
        let (slot, flat, linear) = slot(b)?;
        return Ok(Shape::One(Io {
            slot,
            ty,
            flat,
            linear,
        }));
    }
    match &m.types[ty].inner {
        TypeInner::Struct { members, .. } => {
            let mut ios = Vec::with_capacity(members.len());
            for mem in members {
                let b = mem.binding.as_ref().ok_or("membro de struct sem binding")?;
                let (slot, flat, linear) = slot(b)?;
                ios.push(Io {
                    slot,
                    ty: mem.ty,
                    flat,
                    linear,
                });
            }
            Ok(Shape::Struct(ty, ios))
        }
        _ => Err("entrada/saída sem binding".into()),
    }
}

/// Encontra o entry point `name` do estágio `stage` e descreve as entradas e
/// saídas dele.
pub fn stage(sh: &Shader, name: &str, stage: ShaderStage) -> Result<Stage, String> {
    let m = &sh.module;
    let index = m
        .entry_points
        .iter()
        .position(|e| e.name == name && e.stage == stage)
        .ok_or_else(|| format!("entry point {stage:?} \"{name}\" não existe"))?;
    let f = &m.entry_points[index].function;
    let mut inputs = Vec::with_capacity(f.arguments.len());
    for a in &f.arguments {
        inputs.push(shape(m, a.ty, a.binding.as_ref())?);
    }
    let output = match &f.result {
        Some(r) => Some(shape(m, r.ty, r.binding.as_ref())?),
        None => None,
    };
    let writes_depth = match &output {
        Some(Shape::One(io)) => io.slot == Slot::FragDepth,
        Some(Shape::Struct(_, ios)) => ios.iter().any(|io| io.slot == Slot::FragDepth),
        None => false,
    };
    // Tudo o que pode ser chamado a partir do entry point precisa ser
    // suportado (melhor falhar ao criar o pipeline que no meio do desenho).
    check_function(m, f)?;
    for (_, g) in m.functions.iter() {
        check_function(m, g)?;
    }
    Ok(Stage {
        index,
        inputs,
        output,
        writes_depth,
    })
}

fn check_function(m: &Module, f: &Function) -> Result<(), String> {
    for (_, e) in f.expressions.iter() {
        let ok = matches!(
            e,
            E::Literal(_)
                | E::Constant(_)
                | E::ZeroValue(_)
                | E::Compose { .. }
                | E::Access { .. }
                | E::AccessIndex { .. }
                | E::Splat { .. }
                | E::Swizzle { .. }
                | E::FunctionArgument(_)
                | E::GlobalVariable(_)
                | E::LocalVariable(_)
                | E::Load { .. }
                | E::Unary { .. }
                | E::Binary { .. }
                | E::Select { .. }
                | E::Relational { .. }
                | E::Math { .. }
                | E::As { .. }
                | E::Bitcast { .. }
                | E::CallResult(_)
        );
        if !ok {
            return Err(unsupported_expr(e));
        }
    }
    check_block(&f.body)?;
    let _ = m;
    Ok(())
}

fn unsupported_expr(e: &E) -> String {
    let what = match e {
        E::ImageSample { .. } | E::ImageLoad { .. } | E::ImageQuery { .. } => "texturas",
        E::Derivative { .. } => "derivadas (dpdx/dpdy)",
        E::AtomicResult { .. } => "atômicos",
        E::ArrayLength(_) => "arrayLength",
        E::Override(_) => "override",
        _ => "esta expressão",
    };
    format!("{what}: ainda não suportado pela GPU de software")
}

fn check_block(b: &naga::Block) -> Result<(), String> {
    for s in b.iter() {
        match s {
            St::Emit(_)
            | St::Break
            | St::Continue
            | St::Return { .. }
            | St::Kill
            | St::Store { .. }
            | St::Call { .. } => {}
            St::Block(inner) => check_block(inner)?,
            St::If { accept, reject, .. } => {
                check_block(accept)?;
                check_block(reject)?;
            }
            St::Switch { cases, .. } => {
                for c in cases {
                    check_block(&c.body)?;
                }
            }
            St::Loop {
                body, continuing, ..
            } => {
                check_block(body)?;
                check_block(continuing)?;
            }
            _ => return Err("comando de shader ainda não suportado pela GPU de software".into()),
        }
    }
    Ok(())
}

/// Recurso usado pelo pipeline: um buffer uniform ou storage (só leitura).
#[derive(Debug, Clone, Copy)]
pub struct Resource {
    pub global: usize,
    pub group: u32,
    pub binding: u32,
    pub ty: Handle<Type>,
    pub size: u32,
    pub uniform: bool,
}

/// Recursos (`@group @binding`) declarados no módulo.
pub fn resources(sh: &Shader) -> Result<Vec<Resource>, String> {
    let m = &sh.module;
    let mut out = Vec::new();
    for (h, g) in m.global_variables.iter() {
        let Some(rb) = &g.binding else {
            match g.space {
                AddressSpace::Private | AddressSpace::Function => continue,
                AddressSpace::WorkGroup => return Err("workgroup não existe em render".into()),
                _ => return Err("global sem binding em espaço não suportado".into()),
            }
        };
        let uniform = match g.space {
            AddressSpace::Uniform => true,
            AddressSpace::Storage { access } if !access.contains(StorageAccess::STORE) => false,
            AddressSpace::Storage { .. } => {
                return Err("storage gravável ainda não suportado pela GPU de software".into());
            }
            AddressSpace::Handle => {
                return Err("texturas e samplers ainda não suportados pela GPU de software".into());
            }
            _ => return Err("espaço de endereçamento não suportado".into()),
        };
        out.push(Resource {
            global: h.index(),
            group: rb.group,
            binding: rb.binding,
            ty: g.ty,
            size: sh.layouter[g.ty].size,
            uniform,
        });
    }
    Ok(out)
}

/// Lê um valor do tipo `ty` dos bytes de um buffer (layout do WGSL, com os
/// deslocamentos e passos que o naga calculou).
pub fn decode(m: &Module, ty: Handle<Type>, bytes: &[u8], at: usize) -> Result<Val, String> {
    use crate::value::Sc;
    let word = |o: usize| -> Result<u32, String> {
        bytes
            .get(o..o + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or_else(|| "buffer menor que o tipo no shader".to_string())
    };
    let scalar = |kind: ScalarKind, o: usize| -> Result<Sc, String> {
        let w = word(o)?;
        Ok(match kind {
            ScalarKind::Float => Sc::F(f32::from_bits(w)),
            ScalarKind::Sint => Sc::I(w as i32),
            ScalarKind::Uint => Sc::U(w),
            _ => return Err("tipo não compartilhável em buffer".into()),
        })
    };
    Ok(match &m.types[ty].inner {
        TypeInner::Scalar(s) => Val::S(scalar(s.kind, at)?),
        TypeInner::Vector { size, scalar: s } => {
            let mut c = [Sc::F(0.0); 4];
            for (i, slot) in c.iter_mut().enumerate().take(*size as usize) {
                *slot = scalar(s.kind, at + 4 * i)?;
            }
            Val::V(*size as u8, c)
        }
        TypeInner::Matrix { columns, rows, .. } => {
            // Coluna alinhada como o vetor dela: vec2 = 8 bytes, vec3/4 = 16.
            let stride = if *rows as usize == 2 { 8 } else { 16 };
            let mut d = [0.0f32; 16];
            for c in 0..*columns as usize {
                for r in 0..*rows as usize {
                    d[c * 4 + r] = f32::from_bits(word(at + c * stride + 4 * r)?);
                }
            }
            Val::M {
                cols: *columns as u8,
                rows: *rows as u8,
                d,
            }
        }
        TypeInner::Array {
            base,
            size: naga::ArraySize::Constant(n),
            stride,
        } => {
            if n.get() > 4096 {
                return Err("array grande demais no buffer".into());
            }
            let mut items = Vec::with_capacity(n.get() as usize);
            for i in 0..n.get() as usize {
                items.push(decode(m, *base, bytes, at + i * *stride as usize)?);
            }
            Val::C(items)
        }
        TypeInner::Struct { members, .. } => {
            let mut items = Vec::with_capacity(members.len());
            for mem in members {
                items.push(decode(m, mem.ty, bytes, at + mem.offset as usize)?);
            }
            Val::C(items)
        }
        _ => return Err("tipo não suportado em buffer".into()),
    })
}
