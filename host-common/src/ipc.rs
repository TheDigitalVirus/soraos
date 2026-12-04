//! Regras de `sora:app/ipc` (A4a), iguais nas duas edições.
//!
//! Um **canal** tem duas pontas. Cada processo enxerga as pontas que tem como
//! identificadores `u32` próprios (1, 2, 3, ... na ordem em que as ganhou).
//! Mensagens são bytes, entregues em ordem; cada ponta tem uma fila de até
//! [`QUEUE`] mensagens de até [`MAX_MSG`] bytes.
//!
//! Pontas passam de um processo para outro só no `proc.spawn` (o pai perde, o
//! filho ganha, e elas aparecem em `ipc.inherited()` dele). Quando um processo
//! termina, as pontas dele fecham: a outra ponta recebe o que ainda estava na
//! fila e depois vê `"canal fechado"`.
//!
//! Este módulo não espera nada: `try_recv` devolve na hora. Quem implementa a
//! ABI faz a espera com prazo (dormindo, no Core; com uma thread, no Linux).

use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Maior mensagem.
pub const MAX_MSG: usize = 64 * 1024;
/// Mensagens esperando em cada ponta.
pub const QUEUE: usize = 64;
/// Pontas por processo.
pub const MAX_ENDS: usize = 64;

/// Identificador de processo de quem usa o hub (cada edição usa o seu).
pub type Pid = u64;

pub const CLOSED: &str = "canal fechado";

pub fn invalid(end: u32) -> String {
    format!("ponta inválida: {end}")
}

fn queue_full() -> String {
    format!("fila cheia (máximo {QUEUE} mensagens)")
}

fn too_big() -> String {
    format!("mensagem grande demais (máximo {MAX_MSG} bytes)")
}

fn too_many() -> String {
    format!("pontas demais (máximo {MAX_ENDS})")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct End {
    chan: usize,
    side: usize,
}

/// Ponta em trânsito (tirada de um processo, ainda não entregue a outro).
/// Mantém o canal aberto. Entregue com [`Hub::add_process`] ou feche com
/// [`Hub::discard`].
#[derive(Debug, PartialEq, Eq)]
pub struct Detached(End);

#[derive(Debug, Default)]
struct Chan {
    /// `queues[s]`: mensagens esperando a ponta `s` receber.
    queues: [VecDeque<Vec<u8>>; 2],
    open: [bool; 2],
}

#[derive(Debug, Default)]
struct Proc {
    ends: BTreeMap<u32, End>,
    next: u32,
    inherited: Vec<u32>,
}

impl Proc {
    fn insert(&mut self, e: End) -> Result<u32, String> {
        if self.ends.len() >= MAX_ENDS {
            return Err(too_many());
        }
        self.next += 1;
        self.ends.insert(self.next, e);
        Ok(self.next)
    }
}

/// Todos os canais e as pontas de cada processo.
#[derive(Debug, Default)]
pub struct Hub {
    chans: Vec<Option<Chan>>,
    procs: BTreeMap<Pid, Proc>,
}

impl Hub {
    pub const fn new() -> Self {
        Self {
            chans: Vec::new(),
            procs: BTreeMap::new(),
        }
    }

    fn proc(&mut self, pid: Pid) -> &mut Proc {
        self.procs.entry(pid).or_default()
    }

    fn end(&mut self, pid: Pid, h: u32) -> Result<End, String> {
        self.proc(pid)
            .ends
            .get(&h)
            .copied()
            .ok_or_else(|| invalid(h))
    }

    /// Registra um processo novo com as pontas que ele herda (na ordem: elas
    /// viram 1, 2, ... e aparecem em `inherited`).
    pub fn add_process(&mut self, pid: Pid, inherited: Vec<Detached>) {
        let p = self.proc(pid);
        for Detached(e) in inherited {
            // O limite não pode ser atingido: `detach` aceita no máximo MAX_ENDS.
            if let Ok(h) = p.insert(e) {
                p.inherited.push(h);
            }
        }
    }

    /// O processo terminou: fecha todas as pontas dele.
    pub fn remove_process(&mut self, pid: Pid) {
        if let Some(p) = self.procs.remove(&pid) {
            for e in p.ends.into_values() {
                self.close_end(e);
            }
        }
    }

    /// `ipc.channel`.
    pub fn channel(&mut self, pid: Pid) -> Result<(u32, u32), String> {
        if self.proc(pid).ends.len() + 2 > MAX_ENDS {
            return Err(too_many());
        }
        let chan = Chan {
            open: [true, true],
            ..Chan::default()
        };
        let idx = match self.chans.iter().position(Option::is_none) {
            Some(i) => {
                self.chans[i] = Some(chan);
                i
            }
            None => {
                self.chans.push(Some(chan));
                self.chans.len() - 1
            }
        };
        let p = self.proc(pid);
        let a = p.insert(End { chan: idx, side: 0 })?;
        let b = p.insert(End { chan: idx, side: 1 })?;
        Ok((a, b))
    }

    /// `ipc.send`.
    pub fn send(&mut self, pid: Pid, h: u32, msg: &[u8]) -> Result<(), String> {
        let e = self.end(pid, h)?;
        if msg.len() > MAX_MSG {
            return Err(too_big());
        }
        let c = self.chans[e.chan].as_mut().ok_or(CLOSED)?;
        let other = 1 - e.side;
        if !c.open[other] {
            return Err(CLOSED.into());
        }
        if c.queues[other].len() >= QUEUE {
            return Err(queue_full());
        }
        c.queues[other].push_back(msg.to_vec());
        Ok(())
    }

    /// `ipc.recv` sem espera: `Ok(None)` = nada ainda.
    pub fn try_recv(&mut self, pid: Pid, h: u32) -> Result<Option<Vec<u8>>, String> {
        let e = self.end(pid, h)?;
        let c = self.chans[e.chan].as_mut().ok_or(CLOSED)?;
        if let Some(m) = c.queues[e.side].pop_front() {
            return Ok(Some(m));
        }
        if c.open[1 - e.side] {
            Ok(None)
        } else {
            Err(CLOSED.into())
        }
    }

    /// `ipc.close`. Ponta inválida é ignorada.
    pub fn close(&mut self, pid: Pid, h: u32) {
        if let Some(e) = self.proc(pid).ends.remove(&h) {
            self.close_end(e);
        }
    }

    fn close_end(&mut self, e: End) {
        if let Some(c) = self.chans[e.chan].as_mut() {
            c.open[e.side] = false;
            c.queues[e.side].clear();
            if !c.open[0] && !c.open[1] {
                self.chans[e.chan] = None;
            }
        }
    }

    /// Tira as pontas `hs` do processo para entregá-las a outro (`proc.spawn`).
    /// Tudo ou nada: com uma ponta inválida (ou repetida), nada muda.
    pub fn detach(&mut self, pid: Pid, hs: &[u32]) -> Result<Vec<Detached>, String> {
        if hs.len() > MAX_ENDS {
            return Err(too_many());
        }
        let p = self.proc(pid);
        for (i, h) in hs.iter().enumerate() {
            if !p.ends.contains_key(h) || hs[..i].contains(h) {
                return Err(invalid(*h));
            }
        }
        Ok(hs
            .iter()
            .filter_map(|h| p.ends.remove(h).map(Detached))
            .collect())
    }

    /// Fecha pontas que não chegaram a ser entregues (o `spawn` falhou).
    pub fn discard(&mut self, ends: Vec<Detached>) {
        for Detached(e) in ends {
            self.close_end(e);
        }
    }

    /// `ipc.inherited`.
    pub fn inherited(&mut self, pid: Pid) -> Vec<u32> {
        self.proc(pid).inherited.clone()
    }
}

/// Mensagem para `proc.wait` com um identificador que não é filho do app.
pub fn no_child(pid: u32) -> String {
    format!("processo inexistente: {pid}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn ping_pong_between_processes() {
        let mut hub = Hub::new();
        let (a, b) = hub.channel(1).unwrap();
        assert_eq!((a, b), (1, 2));
        hub.send(1, a, b"ping").unwrap();
        // b vai para o processo 2 (filho).
        let moved = hub.detach(1, &[b]).unwrap();
        hub.add_process(2, moved);
        assert_eq!(hub.inherited(2), vec![1]);
        assert_eq!(hub.send(1, b, b"x"), Err(invalid(2)));
        assert_eq!(hub.try_recv(2, 1).unwrap(), Some(b"ping".to_vec()));
        assert_eq!(hub.try_recv(2, 1).unwrap(), None);
        hub.send(2, 1, b"pong").unwrap();
        hub.remove_process(2);
        // O que estava na fila ainda chega; depois, fechado.
        assert_eq!(hub.try_recv(1, a).unwrap(), Some(b"pong".to_vec()));
        assert_eq!(hub.try_recv(1, a), Err(CLOSED.into()));
        assert_eq!(hub.send(1, a, b"?"), Err(CLOSED.into()));
        hub.close(1, a);
        assert!(hub.chans.iter().all(Option::is_none), "canal liberado");
    }

    #[test]
    fn limits_and_errors() {
        let mut hub = Hub::new();
        let (a, _b) = hub.channel(7).unwrap();
        assert_eq!(hub.send(7, 99, b""), Err(invalid(99)));
        assert_eq!(hub.send(7, a, &vec![0; MAX_MSG + 1]), Err(too_big()));
        for _ in 0..QUEUE {
            hub.send(7, a, b"m").unwrap();
        }
        assert_eq!(hub.send(7, a, b"m"), Err(queue_full()));
        // detach é tudo ou nada.
        assert_eq!(hub.detach(7, &[a, a]), Err(invalid(a)));
        assert_eq!(hub.detach(7, &[a, 5]), Err(invalid(5)));
        assert!(hub.try_recv(7, a).is_ok(), "a continua com o processo 7");
        // Pontas demais.
        let mut hub = Hub::new();
        for _ in 0..MAX_ENDS / 2 {
            hub.channel(1).unwrap();
        }
        assert_eq!(hub.channel(1), Err(too_many()));
    }

    #[test]
    fn discard_closes_the_other_side() {
        let mut hub = Hub::new();
        let (a, b) = hub.channel(1).unwrap();
        let moved = hub.detach(1, &[b]).unwrap();
        assert_eq!(hub.try_recv(1, a).unwrap(), None, "em trânsito: aberto");
        hub.discard(moved);
        assert_eq!(hub.try_recv(1, a), Err(CLOSED.into()));
    }
}
