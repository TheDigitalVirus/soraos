//! Árvore do `sh`.

/// Pedaço de uma palavra.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// Texto sem aspas: `*`, `?` e `[` valem como glob.
    Lit(String),
    /// Texto entre aspas ou escapado: sem glob, sem divisão.
    Quoted(String),
    /// `$nome`, `${nome}`, `${nome:-palavra}`...
    Var { name: String, op: Option<VarOp>, quoted: bool },
    /// `$(...)` ou crases.
    Cmd { src: String, quoted: bool },
    /// `$((expr))`: `expr` é uma palavra (aceita `$var` e `$(..)`) calculada como inteiro.
    Arith { expr: Word, quoted: bool },
}

/// Operador de `${nome<op>palavra}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VarOp {
    /// `:-` (com `colon`) ou `-`: valor padrão.
    Default { colon: bool, word: Word },
    /// `:=` ou `=`: atribui o padrão.
    Assign { colon: bool, word: Word },
    /// `:+` ou `+`: palavra se estiver definida.
    Alt { colon: bool, word: Word },
    /// `${#nome}`: tamanho.
    Length,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Word {
    pub parts: Vec<Part>,
}

impl Word {
    /// Texto cru se a palavra é só texto sem aspas e sem expansão (palavras reservadas, `=`).
    pub fn plain(&self) -> Option<&str> {
        match self.parts.as_slice() {
            [Part::Lit(s)] => Some(s),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedirKind {
    /// `< arquivo`
    In,
    /// `> arquivo`
    Out,
    /// `>> arquivo`
    Append,
    /// `<<delim`: o corpo do heredoc está em `target` (já sem expansão se o delimitador tinha aspas).
    Here,
    /// `n>&m`: copia o destino do descritor `m` para `n`.
    Dup(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redir {
    pub fd: u32,
    pub kind: RedirKind,
    /// Arquivo (vazio para `Dup`).
    pub target: Word,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Simple { assigns: Vec<(String, Word)>, words: Vec<Word> },
    If { arms: Vec<(List, List)>, els: Option<List> },
    /// `while` (ou `until`, com `until = true`).
    While { cond: List, body: List, until: bool },
    For { var: String, items: Option<Vec<Word>>, body: List },
    Case { word: Word, arms: Vec<(Vec<Word>, List)> },
    /// `{ ...; }`
    Group(List),
    /// `( ... )`
    Subshell(List),
    Func { name: String, body: Box<Command> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub cmd: Cmd,
    pub redirs: Vec<Redir>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pipeline {
    pub negate: bool,
    pub cmds: Vec<Command>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndOr {
    pub first: Pipeline,
    /// `(é &&, pipeline)`
    pub rest: Vec<(bool, Pipeline)>,
}

pub type List = Vec<AndOr>;
