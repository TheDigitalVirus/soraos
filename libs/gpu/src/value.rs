//! Valores do interpretador de shaders: escalares, vetores, matrizes,
//! compostos (structs e arrays) e ponteiros.

use alloc::vec::Vec;

/// Escalar de 32 bits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sc {
    F(f32),
    I(i32),
    U(u32),
    B(bool),
}

impl Sc {
    pub fn f(self) -> Result<f32, &'static str> {
        match self {
            Sc::F(v) => Ok(v),
            _ => Err("esperava f32"),
        }
    }
    pub fn b(self) -> Result<bool, &'static str> {
        match self {
            Sc::B(v) => Ok(v),
            _ => Err("esperava bool"),
        }
    }
    /// Índice (para `Access`): i32 ou u32; negativo vira 0.
    pub fn index(self) -> Result<u32, &'static str> {
        match self {
            Sc::I(v) => Ok(v.max(0) as u32),
            Sc::U(v) => Ok(v),
            _ => Err("índice não inteiro"),
        }
    }
    /// Escalar zero do mesmo tipo.
    pub fn zero_like(self) -> Sc {
        match self {
            Sc::F(_) => Sc::F(0.0),
            Sc::I(_) => Sc::I(0),
            Sc::U(_) => Sc::U(0),
            Sc::B(_) => Sc::B(false),
        }
    }
}

/// Raiz de um ponteiro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Root {
    /// Variável local da função atual (índice na arena).
    Local(u32),
    /// Variável global do módulo (índice na arena).
    Global(u32),
}

/// Profundidade máxima de um caminho de ponteiro (struct.campo[i].x ...).
pub const MAX_PATH: usize = 8;

/// Ponteiro: raiz + caminho de índices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ptr {
    pub root: Root,
    pub path: [u32; MAX_PATH],
    pub len: u8,
}

impl Ptr {
    pub fn new(root: Root) -> Self {
        Self {
            root,
            path: [0; MAX_PATH],
            len: 0,
        }
    }
    pub fn push(mut self, i: u32) -> Result<Self, &'static str> {
        if self.len as usize >= MAX_PATH {
            return Err("acesso aninhado demais");
        }
        self.path[self.len as usize] = i;
        self.len += 1;
        Ok(self)
    }
    pub fn path(&self) -> &[u32] {
        &self.path[..self.len as usize]
    }
}

/// Valor de uma expressão.
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    S(Sc),
    /// Vetor de 2 a 4 componentes.
    V(u8, [Sc; 4]),
    /// Matriz `cols`×`rows` de f32, por colunas: `d[c * 4 + r]`.
    M {
        cols: u8,
        rows: u8,
        d: [f32; 16],
    },
    /// Struct ou array.
    C(Vec<Val>),
    P(Ptr),
}

impl Val {
    pub fn f(v: f32) -> Val {
        Val::S(Sc::F(v))
    }

    pub fn vec_f(v: &[f32]) -> Val {
        let mut c = [Sc::F(0.0); 4];
        for (i, x) in v.iter().enumerate().take(4) {
            c[i] = Sc::F(*x);
        }
        Val::V(v.len() as u8, c)
    }

    pub fn scalar(&self) -> Result<Sc, &'static str> {
        match self {
            Val::S(s) => Ok(*s),
            _ => Err("esperava escalar"),
        }
    }

    /// Componentes de um escalar ou vetor.
    pub fn comps(&self) -> Result<(usize, [Sc; 4]), &'static str> {
        match self {
            Val::S(s) => Ok((1, [*s, *s, *s, *s])),
            Val::V(n, c) => Ok((*n as usize, *c)),
            _ => Err("esperava escalar ou vetor"),
        }
    }

    /// Componentes f32 (escalar ou vetor).
    pub fn floats(&self) -> Result<(usize, [f32; 4]), &'static str> {
        let (n, c) = self.comps()?;
        let mut out = [0.0; 4];
        for i in 0..n {
            out[i] = c[i].f()?;
        }
        Ok((n, out))
    }

    /// Elemento `i` (vetor, matriz, struct ou array), com o índice limitado
    /// ao tamanho (acesso robusto, como o WebGPU permite).
    pub fn element(&self, i: u32) -> Result<Val, &'static str> {
        match self {
            Val::V(n, c) => Ok(Val::S(c[(i as usize).min(*n as usize - 1)])),
            Val::M { cols, rows, d } => {
                let col = (i as usize).min(*cols as usize - 1);
                let mut c = [Sc::F(0.0); 4];
                for r in 0..*rows as usize {
                    c[r] = Sc::F(d[col * 4 + r]);
                }
                Ok(Val::V(*rows, c))
            }
            Val::C(items) if !items.is_empty() => {
                Ok(items[(i as usize).min(items.len() - 1)].clone())
            }
            _ => Err("acesso a índice em valor que não é composto"),
        }
    }

    /// Referência mutável ao elemento `i` (para `Store` em parte de um valor).
    /// Vetores e matrizes são tratados por [`Val::set_element`].
    pub fn element_mut(&mut self, i: u32) -> Result<&mut Val, &'static str> {
        match self {
            Val::C(items) if !items.is_empty() => {
                let n = items.len();
                Ok(&mut items[(i as usize).min(n - 1)])
            }
            _ => Err("acesso a índice em valor que não é composto"),
        }
    }

    /// Troca o elemento `i` de um vetor, matriz ou composto.
    pub fn set_element(&mut self, i: u32, v: Val) -> Result<(), &'static str> {
        match self {
            Val::V(n, c) => {
                c[(i as usize).min(*n as usize - 1)] = v.scalar()?;
                Ok(())
            }
            Val::M { cols, rows, d } => {
                let col = (i as usize).min(*cols as usize - 1);
                let (n, f) = v.floats()?;
                if n != *rows as usize {
                    return Err("coluna de tamanho errado");
                }
                d[col * 4..col * 4 + n].copy_from_slice(&f[..n]);
                Ok(())
            }
            Val::C(_) => {
                *self.element_mut(i)? = v;
                Ok(())
            }
            _ => Err("acesso a índice em valor que não é composto"),
        }
    }
}
