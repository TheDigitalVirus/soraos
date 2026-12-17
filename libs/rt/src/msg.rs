//! Codificação mínima para protocolos: campos little-endian de tamanho fixo e bytes precedidos do
//! tamanho. Adaptado do `vibe-rt`; objetos do kernel vão à parte, por
//! [`crate::ipc::Channel::send_object`].

use alloc::string::String;
use alloc::vec::Vec;

use crate::error::{Error, Result};

fn bad() -> Error {
    Error::new(sora_abi::err::EINVAL, "mensagem inválida")
}

/// Um tipo que sabe se codificar e decodificar.
pub trait Message: Sized {
    /// Codifica.
    fn encode(&self, e: &mut Encoder);
    /// Decodifica.
    fn decode(d: &mut Decoder) -> Result<Self>;
}

#[derive(Default)]
pub struct Encoder {
    data: Vec<u8>,
}

impl Encoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.data.push(v);
        self
    }
    pub fn u16(&mut self, v: u16) -> &mut Self {
        self.data.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.data.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn u64(&mut self, v: u64) -> &mut Self {
        self.data.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn i32(&mut self, v: i32) -> &mut Self {
        self.u32(v as u32)
    }
    pub fn i64(&mut self, v: i64) -> &mut Self {
        self.u64(v as u64)
    }
    pub fn f32(&mut self, v: f32) -> &mut Self {
        self.u32(v.to_bits())
    }
    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.u8(v as u8)
    }
    /// Bytes precedidos do tamanho (u32).
    pub fn bytes(&mut self, v: &[u8]) -> &mut Self {
        self.u32(v.len() as u32);
        self.data.extend_from_slice(v);
        self
    }
    pub fn str(&mut self, v: &str) -> &mut Self {
        self.bytes(v.as_bytes())
    }
    /// Os bytes da mensagem.
    pub fn finish(self) -> Vec<u8> {
        self.data
    }
}

pub struct Decoder<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Decoder<'a> {
    /// Lê de `data`.
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or_else(bad)?;
        let s = self.data.get(self.pos..end).ok_or_else(bad)?;
        self.pos = end;
        Ok(s)
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(
            self.take(2)?.try_into().map_err(|_| bad())?,
        ))
    }
    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().map_err(|_| bad())?,
        ))
    }
    pub fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().map_err(|_| bad())?,
        ))
    }
    pub fn i32(&mut self) -> Result<i32> {
        self.u32().map(|v| v as i32)
    }
    pub fn i64(&mut self) -> Result<i64> {
        self.u64().map(|v| v as i64)
    }
    pub fn f32(&mut self) -> Result<f32> {
        self.u32().map(f32::from_bits)
    }
    pub fn bool(&mut self) -> Result<bool> {
        self.u8().map(|v| v != 0)
    }
    pub fn bytes(&mut self) -> Result<&'a [u8]> {
        let n = self.u32()? as usize;
        self.take(n)
    }
    pub fn str(&mut self) -> Result<&'a str> {
        core::str::from_utf8(self.bytes()?).map_err(|_| bad())
    }
    pub fn string(&mut self) -> Result<String> {
        self.str().map(String::from)
    }
    /// Bytes ainda não consumidos.
    pub fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }
}
