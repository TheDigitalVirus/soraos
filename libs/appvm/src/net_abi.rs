//! `sora:app/net` (ADR-032) pela ABI canônica, à mão.
//!
//! Todas as funções devolvem `result<T, string>` por ponteiro de retorno, com alinhamento 4:
//! discriminante @0 e carga @4 (erro: string ptr @4, len @8).
//! - `link-info` (36 bytes): up u8 @4, address @8, gateway @16, dns @24, mac @32 (strings
//!   ptr+len) → resultado de 40 bytes.
//! - `datagram` (20 bytes): source (ptr, len) @4, port u16 @12, data (ptr, len) @16 → 24 bytes.
//! - `u32` @4; `list<u8>` ptr @4, len @8.

use alloc::string::String;
use alloc::vec::Vec;
use crate::rt::Linker;
use sora_host_common::Capability;
use sora_host_common::net::{self, Net};

use crate::{Cx, Platform, State, read_bytes, read_string, require, write_bytes, write_list, write_string};

const MAX_ARG: usize = 64 * 1024;

fn put(rec: &mut [u8], at: usize, v: u32) {
    rec[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// Grava o erro (disc 1 + string) num buffer de `size` bytes.
fn err_rec<P>(c: &mut Cx<'_, P>, size: usize, msg: &str) -> Result<Vec<u8>, crate::rt::Error> {
    let (p, l) = write_string(c, msg)?;
    let mut rec = alloc::vec![0u8; size];
    rec[0] = 1;
    put(&mut rec, 4, p as u32);
    put(&mut rec, 8, l as u32);
    Ok(rec)
}

/// Roda `f` na rede da plataforma; sem rede devolve o erro padrão.
fn with_net<P: Platform, T>(
    c: &mut Cx<'_, P>,
    f: impl FnOnce(&mut dyn Net) -> Result<T, String>,
) -> Result<T, String> {
    match c.data_mut().platform.net() {
        Some(n) => f(n),
        None => Err(net::not_available()),
    }
}

/// Resultado `u32`.
fn ret_u32<P>(c: &mut Cx<'_, P>, ret: i32, r: Result<u32, String>) -> Result<(), crate::rt::Error> {
    let rec = match r {
        Ok(v) => {
            let mut rec = alloc::vec![0u8; 12];
            put(&mut rec, 4, v);
            rec
        }
        Err(e) => err_rec(c, 12, &e)?,
    };
    write_bytes(c, ret, &rec)
}

fn ret_str<P>(c: &mut Cx<'_, P>, ret: i32, r: Result<String, String>) -> Result<(), crate::rt::Error> {
    let rec = match r {
        Ok(s) => {
            let (p, l) = write_string(c, &s)?;
            let mut rec = alloc::vec![0u8; 12];
            put(&mut rec, 4, p as u32);
            put(&mut rec, 8, l as u32);
            rec
        }
        Err(e) => err_rec(c, 12, &e)?,
    };
    write_bytes(c, ret, &rec)
}

fn ret_list<P>(c: &mut Cx<'_, P>, ret: i32, r: Result<Vec<u8>, String>) -> Result<(), crate::rt::Error> {
    let rec = match r {
        Ok(d) => {
            let (p, l) = write_list(c, &d)?;
            let mut rec = alloc::vec![0u8; 12];
            put(&mut rec, 4, p as u32);
            put(&mut rec, 8, l as u32);
            rec
        }
        Err(e) => err_rec(c, 12, &e)?,
    };
    write_bytes(c, ret, &rec)
}

pub(crate) fn add_to_linker<P: Platform + 'static>(
    linker: &mut Linker<State<P>>,
) -> Result<(), crate::rt::Error> {
    let m = "sora:app/net@0.2.0";

    linker.func_wrap(m, "link", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Net)?;
        let rec = match with_net(&mut c, |n| n.link()) {
            Ok(l) => {
                let mut rec = alloc::vec![0u8; 40];
                rec[4] = u8::from(l.up);
                for (i, s) in [&l.address, &l.gateway, &l.dns, &l.mac].into_iter().enumerate() {
                    let (p, n) = write_string(&mut c, s)?;
                    put(&mut rec, 8 + i * 8, p as u32);
                    put(&mut rec, 12 + i * 8, n as u32);
                }
                rec
            }
            Err(e) => err_rec(&mut c, 40, &e)?,
        };
        write_bytes(&mut c, ret, &rec)
    })?;

    linker.func_wrap(m, "resolve", |mut c: Cx<'_, P>, ptr: i32, len: i32, t: i32, ret: i32| {
        require(&mut c, Capability::Net)?;
        let name = read_string(&mut c, ptr, len)?;
        let r = with_net(&mut c, |n| n.resolve(&name, t as u32));
        ret_str(&mut c, ret, r)
    })?;

    linker.func_wrap(m, "ping", |mut c: Cx<'_, P>, ptr: i32, len: i32, t: i32, ret: i32| {
        require(&mut c, Capability::Net)?;
        let host = read_string(&mut c, ptr, len)?;
        let r = with_net(&mut c, |n| n.ping(&host, t as u32));
        ret_u32(&mut c, ret, r)
    })?;

    linker.func_wrap(
        m,
        "tcp-connect",
        |mut c: Cx<'_, P>, ptr: i32, len: i32, port: i32, t: i32, ret: i32| {
            require(&mut c, Capability::Net)?;
            let host = read_string(&mut c, ptr, len)?;
            let r = with_net(&mut c, |n| n.tcp_connect(&host, port as u16, t as u32));
            ret_u32(&mut c, ret, r)
        },
    )?;

    linker.func_wrap(m, "tcp-listen", |mut c: Cx<'_, P>, port: i32, ret: i32| {
        require(&mut c, Capability::Net)?;
        let r = with_net(&mut c, |n| n.tcp_listen(port as u16));
        ret_u32(&mut c, ret, r)
    })?;

    linker.func_wrap(m, "tcp-accept", |mut c: Cx<'_, P>, l: i32, t: i32, ret: i32| {
        require(&mut c, Capability::Net)?;
        let r = with_net(&mut c, |n| n.tcp_accept(l as u32, t as u32));
        ret_u32(&mut c, ret, r)
    })?;

    linker.func_wrap(m, "tcp-send", |mut c: Cx<'_, P>, s: i32, ptr: i32, len: i32, ret: i32| {
        require(&mut c, Capability::Net)?;
        let data = read_bytes(&mut c, ptr, len, MAX_ARG)?;
        let r = with_net(&mut c, |n| n.tcp_send(s as u32, &data));
        ret_u32(&mut c, ret, r)
    })?;

    linker.func_wrap(m, "tcp-recv", |mut c: Cx<'_, P>, s: i32, max: i32, t: i32, ret: i32| {
        require(&mut c, Capability::Net)?;
        let r = with_net(&mut c, |n| n.tcp_recv(s as u32, max as u32, t as u32));
        ret_list(&mut c, ret, r)
    })?;

    linker.func_wrap(m, "trust-roots", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Net)?;
        let r = with_net(&mut c, |n| n.trust_roots());
        ret_list(&mut c, ret, r)
    })?;

    linker.func_wrap(m, "udp-bind", |mut c: Cx<'_, P>, port: i32, ret: i32| {
        require(&mut c, Capability::Net)?;
        let r = with_net(&mut c, |n| n.udp_bind(port as u16));
        ret_u32(&mut c, ret, r)
    })?;

    linker.func_wrap(
        m,
        "udp-send-to",
        |mut c: Cx<'_, P>, s: i32, hp: i32, hl: i32, port: i32, dp: i32, dl: i32, ret: i32| {
            require(&mut c, Capability::Net)?;
            let host = read_string(&mut c, hp, hl)?;
            let data = read_bytes(&mut c, dp, dl, MAX_ARG)?;
            let r = with_net(&mut c, |n| n.udp_send_to(s as u32, &host, port as u16, &data));
            ret_u32(&mut c, ret, r)
        },
    )?;

    linker.func_wrap(m, "udp-recv-from", |mut c: Cx<'_, P>, s: i32, max: i32, t: i32, ret: i32| {
        require(&mut c, Capability::Net)?;
        let rec = match with_net(&mut c, |n| n.udp_recv_from(s as u32, max as u32, t as u32)) {
            Ok(d) => {
                let (fp, fl) = write_string(&mut c, &d.from)?;
                let (dp, dl) = write_list(&mut c, &d.data)?;
                let mut rec = alloc::vec![0u8; 24];
                put(&mut rec, 4, fp as u32);
                put(&mut rec, 8, fl as u32);
                rec[12..14].copy_from_slice(&d.port.to_le_bytes());
                put(&mut rec, 16, dp as u32);
                put(&mut rec, 20, dl as u32);
                rec
            }
            Err(e) => err_rec(&mut c, 24, &e)?,
        };
        write_bytes(&mut c, ret, &rec)
    })?;

    linker.func_wrap(m, "close", |mut c: Cx<'_, P>, s: i32| {
        require(&mut c, Capability::Net)?;
        // sem rede não há o que fechar
        if let Some(n) = c.data_mut().platform.net() {
            n.close(s as u32);
        }
        Ok(())
    })?;
    Ok(())
}
