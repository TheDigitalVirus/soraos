//! Linguagem do `sh` do SORAOS (U1): [`parse`] (léxico + parser em árvore) e o interpretador
//! ([`Shell`]) sobre um [`Host`] abstrato (apps, arquivos, terminal).

pub mod arith;
pub mod ast;
pub mod extra;
pub mod interp;
pub mod parse;

pub use interp::{Host, Run, Shell};
pub use parse::{ParseError, parse};
