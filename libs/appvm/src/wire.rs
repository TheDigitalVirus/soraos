//! Protocolo binário entre o kernel e o runtime de apps em ring 3 (C5d-2).
//!
//! - **Entrada** (kernel → processo): manifesto (TOML), fuel e o `.wasm`.
//! - **Saída** (processo → kernel): resultado da execução + ticks de início e
//!   fim + anel de privilégio em que o runtime rodou.
//!
//! Little-endian, strings com prefixo de tamanho `u32`. Decodificação nunca
//! confia no outro lado: tudo é validado e erros viram `None`.

use alloc::string::String;
use alloc::vec::Vec;

use sora_host_common::Capability;

use crate::{ExtractError, Level, LoadError, Report, Status};

/// Resultado completo de uma execução em ring 3.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub result: Result<Report, LoadError>,
    pub started: u64,
    pub finished: u64,
    /// Anel de privilégio (RPL de CS) do runtime: 3 em processo de usuário.
    pub ring: u8,
}

impl PartialEq for Report {
    fn eq(&self, o: &Self) -> bool {
        self.status == o.status && self.logs == o.logs && self.fuel_used == o.fuel_used
    }
}
impl Eq for Report {}

struct W(Vec<u8>);

impl W {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn bytes(&mut self, b: &[u8]) {
        self.u32(b.len() as u32);
        self.0.extend_from_slice(b);
    }
}

struct R<'a>(&'a [u8]);

impl<'a> R<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.u32()? as usize;
        self.take(n)
    }
    fn string(&mut self) -> Option<String> {
        Some(String::from(core::str::from_utf8(self.bytes()?).ok()?))
    }
}

// --- entrada ----------------------------------------------------------------

pub fn encode_input(manifest_toml: &str, fuel: u64, args: &[String], cwd: &str, wasm: &[u8]) -> Vec<u8> {
    let mut w = W(Vec::with_capacity(wasm.len() + manifest_toml.len() + 16));
    w.bytes(manifest_toml.as_bytes());
    w.u64(fuel);
    w.u64(args.len() as u64);
    for a in args {
        w.bytes(a.as_bytes());
    }
    w.bytes(cwd.as_bytes());
    w.bytes(wasm);
    w.0
}

/// Entrada decodificada: manifesto TOML, fuel, argumentos (depois do nome) e wasm.
#[derive(Debug, PartialEq, Eq)]
pub struct Input<'a> {
    pub manifest_toml: &'a str,
    pub fuel: u64,
    pub args: Vec<String>,
    /// Diretório de trabalho inicial (relativo à raiz da pasta pessoal).
    pub cwd: String,
    pub wasm: &'a [u8],
}

pub fn decode_input(buf: &[u8]) -> Option<Input<'_>> {
    let mut r = R(buf);
    let manifest_toml = core::str::from_utf8(r.bytes()?).ok()?;
    let fuel = r.u64()?;
    let n = r.u64()?;
    if n > 1024 {
        return None;
    }
    let mut args = Vec::new();
    for _ in 0..n {
        args.push(String::from(core::str::from_utf8(r.bytes()?).ok()?));
    }
    let cwd = String::from(core::str::from_utf8(r.bytes()?).ok()?);
    let wasm = r.bytes()?;
    r.0.is_empty().then_some(Input {
        manifest_toml,
        fuel,
        args,
        cwd,
        wasm,
    })
}

// --- saída ------------------------------------------------------------------

fn level_code(l: Level) -> u8 {
    match l {
        Level::Trace => 0,
        Level::Debug => 1,
        Level::Info => 2,
        Level::Warn => 3,
        Level::Error => 4,
    }
}

fn extract_code(e: ExtractError) -> u8 {
    match e {
        ExtractError::NotWasm => 0,
        ExtractError::UnknownVersion => 1,
        ExtractError::Malformed => 2,
        ExtractError::NoRunExport => 3,
    }
}

pub fn encode_outcome(o: &Outcome) -> Vec<u8> {
    let mut w = W(Vec::new());
    w.u64(o.started);
    w.u64(o.finished);
    w.u8(o.ring);
    match &o.result {
        Ok(r) => {
            w.u8(0);
            match &r.status {
                Status::Ok => w.u8(0),
                Status::AppError(m) => {
                    w.u8(1);
                    w.bytes(m.as_bytes());
                }
                Status::CapabilityDenied(c) => {
                    w.u8(2);
                    w.bytes(c.as_bytes());
                }
                Status::FuelExhausted => w.u8(3),
                Status::Trap(m) => {
                    w.u8(4);
                    w.bytes(m.as_bytes());
                }
            }
            w.u64(r.fuel_used);
            w.u32(r.logs.len() as u32);
            for (level, msg) in &r.logs {
                w.u8(level_code(*level));
                w.bytes(msg.as_bytes());
            }
        }
        Err(e) => {
            w.u8(1);
            match e {
                LoadError::Extract(x) => {
                    w.u8(0);
                    w.u8(extract_code(*x));
                }
                LoadError::Invalid(m) => {
                    w.u8(1);
                    w.bytes(m.as_bytes());
                }
                LoadError::MissingExport(_) => w.u8(2),
            }
        }
    }
    w.0
}

pub fn decode_outcome(buf: &[u8]) -> Option<Outcome> {
    let mut r = R(buf);
    let started = r.u64()?;
    let finished = r.u64()?;
    let ring = r.u8()?;
    let result = match r.u8()? {
        0 => {
            let status = match r.u8()? {
                0 => Status::Ok,
                1 => Status::AppError(r.string()?),
                2 => {
                    // Só aceita capabilities conhecidas (`&'static str` do host).
                    let cap = Capability::parse(&r.string()?)?;
                    Status::CapabilityDenied(cap.as_str())
                }
                3 => Status::FuelExhausted,
                4 => Status::Trap(r.string()?),
                _ => return None,
            };
            let fuel_used = r.u64()?;
            let n = r.u32()? as usize;
            let mut logs = Vec::with_capacity(n.min(1024));
            for _ in 0..n {
                let level = Level::from_abi(r.u8()? as i32)?;
                logs.push((level, r.string()?));
            }
            Ok(Report {
                status,
                logs,
                fuel_used,
            })
        }
        1 => Err(match r.u8()? {
            0 => LoadError::Extract(match r.u8()? {
                0 => ExtractError::NotWasm,
                1 => ExtractError::UnknownVersion,
                2 => ExtractError::Malformed,
                3 => ExtractError::NoRunExport,
                _ => return None,
            }),
            1 => LoadError::Invalid(r.string()?),
            2 => LoadError::MissingExport("run"),
            _ => return None,
        }),
        _ => return None,
    };
    r.0.is_empty().then_some(Outcome {
        result,
        started,
        finished,
        ring,
    })
}

#[cfg(test)]
mod tests {
    use alloc::string::ToString;
    use alloc::vec;

    use super::*;

    #[test]
    fn input_roundtrip() {
        let args = alloc::vec![String::from("a.txt"), String::from("olá")];
        let buf = encode_input("name = \"x\"", 42, &args, "d/e", b"\0asm");
        assert_eq!(
            decode_input(&buf),
            Some(Input {
                manifest_toml: "name = \"x\"",
                fuel: 42,
                args,
                cwd: String::from("d/e"),
                wasm: &b"\0asm"[..],
            })
        );
        assert_eq!(decode_input(&buf[..buf.len() - 1]), None);
    }

    #[test]
    fn outcome_roundtrip_all_variants() {
        let statuses = [
            Status::Ok,
            Status::AppError("boom".into()),
            Status::CapabilityDenied("log"),
            Status::FuelExhausted,
            Status::Trap("unreachable".into()),
        ];
        for status in statuses {
            let o = Outcome {
                result: Ok(Report {
                    status,
                    logs: vec![(Level::Info, "oi".to_string()), (Level::Error, "x".into())],
                    fuel_used: 123,
                }),
                started: 10,
                finished: 20,
                ring: 3,
            };
            assert_eq!(decode_outcome(&encode_outcome(&o)), Some(o));
        }
        for err in [
            LoadError::Extract(ExtractError::NoRunExport),
            LoadError::Invalid("x".into()),
            LoadError::MissingExport("run"),
        ] {
            let o = Outcome {
                result: Err(err),
                started: 1,
                finished: 2,
                ring: 3,
            };
            assert_eq!(decode_outcome(&encode_outcome(&o)), Some(o));
        }
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(decode_outcome(b""), None);
        assert_eq!(decode_outcome(&[0xFF; 40]), None);
    }
}
