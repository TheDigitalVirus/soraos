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
//! Uma mensagem também pode ser um **handle de arquivo** (H1, passo 3): [`Hub::send_grant`] /
//! [`Hub::try_recv_grant`]. Ela anda na mesma fila, em ordem, mas é de outro tipo: `recv` não a
//! entrega como bytes (nem `recv-handle` entrega bytes), e quem manda bytes não consegue forjá-la.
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
/// `recv` com um handle na frente da fila (a mensagem fica onde está).
pub const GRANT_NEXT: &str = "a próxima mensagem é um handle: use recv-handle";
/// `recv-handle` com bytes na frente da fila (a mensagem fica onde está).
pub const DATA_NEXT: &str = "a próxima mensagem não é um handle: use recv";
/// `recv`/`recv-handle` com uma superfície na frente da fila.
pub const SURFACE_NEXT: &str = "a próxima mensagem é uma superfície: use recv-surface";
/// `recv`/`recv-handle`/`recv-surface` com um objeto na frente da fila.
pub const OBJECT_NEXT: &str = "a próxima mensagem é um objeto: use recv-object";
/// `recv-object` com outro tipo de mensagem na frente da fila.
pub const NOT_OBJECT: &str = "a próxima mensagem não é um objeto";
/// `recv-surface` com outro tipo de mensagem na frente da fila.
pub const NOT_SURFACE: &str = "a próxima mensagem não é uma superfície";

/// Um arquivo da pasta pessoal com os direitos que o destinatário vai ter (ver `handle`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub path: String,
    pub rights: u32,
}

/// Objeto do kernel (opaco aqui) com os direitos que o destinatário vai ter (G1, memória
/// compartilhada). O kernel faz o `downcast` para o seu tipo de objeto.
pub type Object = alloc::sync::Arc<dyn core::any::Any + Send + Sync>;

impl core::fmt::Debug for Msg {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Msg::Data(d) => write!(f, "Data({} bytes)", d.len()),
            Msg::Grant(g) => write!(f, "{g:?}"),
            Msg::Surface(s) => write!(f, "{s:?}"),
            Msg::Object(_, r) => write!(f, "Object(direitos {r})"),
        }
    }
}

enum Msg {
    Data(Vec<u8>),
    Grant(Grant),
    Surface(crate::gfx::Borrowed),
    Object(Object, u32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    Data,
    Grant,
    Surface,
    Object,
}

pub fn invalid(end: u32) -> String {
    format!("ponta inválida: {end}")
}

pub fn queue_full() -> String {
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
    queues: [VecDeque<Msg>; 2],
    open: [bool; 2],
}

#[derive(Debug, Default)]
struct Proc {
    ends: BTreeMap<u32, End>,
    next: u32,
    inherited: Vec<u32>,
    /// Pontas ligadas à entrada, saída e erro padrão (0 = sem ligação; ADR-028).
    stdio: [u32; 3],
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

    /// Como [`add_process`], com o `proc.spawn` que liga a entrada (bit 0), a saída
    /// (bit 1) e o erro (bit 2) padrão a pontas: as primeiras pontas de `inherited`, na
    /// ordem dos bits, viram os fluxos padrão (não aparecem em `inherited`); as demais
    /// são herdadas como sempre.
    pub fn add_process_io(&mut self, pid: Pid, inherited: Vec<Detached>, mask: u8) {
        let mut ends = inherited.into_iter();
        let mut stdio = [0u32; 3];
        for (fd, slot) in stdio.iter_mut().enumerate() {
            if mask & (1 << fd) != 0
                && let Some(Detached(e)) = ends.next()
                && let Ok(h) = self.proc(pid).insert(e)
            {
                *slot = h;
            }
        }
        self.proc(pid).stdio = stdio;
        self.add_process(pid, ends.collect());
    }

    /// Ponta ligada ao fluxo padrão `fd` (0 entrada, 1 saída, 2 erro), se houver.
    pub fn stdio_end(&mut self, pid: Pid, fd: usize) -> Option<u32> {
        self.procs
            .get(&pid)
            .and_then(|p| p.stdio.get(fd).copied())
            .filter(|&h| h != 0)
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
        if msg.len() > MAX_MSG {
            self.end(pid, h)?;
            return Err(too_big());
        }
        self.push(pid, h, Msg::Data(msg.to_vec()))
    }

    /// `ipc.send-handle`: enfileira um handle (quem chama já conferiu os direitos).
    pub fn send_grant(&mut self, pid: Pid, h: u32, grant: Grant) -> Result<(), String> {
        self.push(pid, h, Msg::Grant(grant))
    }

    fn push(&mut self, pid: Pid, h: u32, msg: Msg) -> Result<(), String> {
        let e = self.end(pid, h)?;
        let c = self.chans[e.chan].as_mut().ok_or(CLOSED)?;
        let other = 1 - e.side;
        if !c.open[other] {
            return Err(CLOSED.into());
        }
        if c.queues[other].len() >= QUEUE {
            return Err(queue_full());
        }
        c.queues[other].push_back(msg);
        Ok(())
    }

    /// `ipc.send-surface`: enfileira uma superfície (quem chama já conferiu os direitos).
    pub fn send_surface(
        &mut self,
        pid: Pid,
        h: u32,
        s: crate::gfx::Borrowed,
    ) -> Result<(), String> {
        self.push(pid, h, Msg::Surface(s))
    }

    /// `ipc.recv-surface` sem espera.
    pub fn try_recv_surface(
        &mut self,
        pid: Pid,
        h: u32,
    ) -> Result<Option<crate::gfx::Borrowed>, String> {
        Ok(match self.pop(pid, h, Want::Surface)? {
            Some(Msg::Surface(s)) => Some(s),
            _ => None,
        })
    }

    /// Enfileira um objeto do kernel com os direitos já reduzidos (quem chama conferiu `TRANSFER`).
    pub fn send_object(&mut self, pid: Pid, h: u32, obj: Object, rights: u32) -> Result<(), String> {
        self.push(pid, h, Msg::Object(obj, rights))
    }

    /// `recv-object` sem espera.
    pub fn try_recv_object(&mut self, pid: Pid, h: u32) -> Result<Option<(Object, u32)>, String> {
        Ok(match self.pop(pid, h, Want::Object)? {
            Some(Msg::Object(o, r)) => Some((o, r)),
            _ => None,
        })
    }

    /// `ipc.recv` sem espera: `Ok(None)` = nada ainda.
    pub fn try_recv(&mut self, pid: Pid, h: u32) -> Result<Option<Vec<u8>>, String> {
        Ok(match self.pop(pid, h, Want::Data)? {
            Some(Msg::Data(d)) => Some(d),
            _ => None,
        })
    }

    /// `ipc.recv-handle` sem espera.
    pub fn try_recv_grant(&mut self, pid: Pid, h: u32) -> Result<Option<Grant>, String> {
        Ok(match self.pop(pid, h, Want::Grant)? {
            Some(Msg::Grant(g)) => Some(g),
            _ => None,
        })
    }

    /// Tira a próxima mensagem se ela for do tipo pedido; do outro tipo, erro e ela fica.
    fn pop(&mut self, pid: Pid, h: u32, want: Want) -> Result<Option<Msg>, String> {
        let e = self.end(pid, h)?;
        let c = self.chans[e.chan].as_mut().ok_or(CLOSED)?;
        match (c.queues[e.side].front(), want) {
            (None, _) => {}
            (Some(Msg::Data(_)), Want::Data)
            | (Some(Msg::Grant(_)), Want::Grant)
            | (Some(Msg::Surface(_)), Want::Surface)
            | (Some(Msg::Object(..)), Want::Object) => return Ok(c.queues[e.side].pop_front()),
            (Some(Msg::Surface(_)), _) => return Err(SURFACE_NEXT.into()),
            (Some(Msg::Object(..)), _) => return Err(OBJECT_NEXT.into()),
            (Some(_), Want::Object) => return Err(NOT_OBJECT.into()),
            (Some(Msg::Grant(_)), Want::Data) => return Err(GRANT_NEXT.into()),
            (Some(Msg::Data(_)), Want::Grant) => return Err(DATA_NEXT.into()),
            (Some(_), Want::Surface) => return Err(NOT_SURFACE.into()),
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
    fn stdio_ends_are_bound_and_hidden() {
        let mut hub = Hub::new();
        let (a1, b1) = hub.channel(1).unwrap();
        let (a2, b2) = hub.channel(1).unwrap();
        let (_a3, b3) = hub.channel(1).unwrap();
        // stdin = b1, stdout = b2 (bits 0 e 1); b3 segue como ponta herdada comum.
        let moved = hub.detach(1, &[b1, b2, b3]).unwrap();
        hub.add_process_io(2, moved, 0b011);
        let (i, o) = (hub.stdio_end(2, 0).unwrap(), hub.stdio_end(2, 1).unwrap());
        assert_eq!(hub.stdio_end(2, 2), None);
        assert_eq!(hub.inherited(2).len(), 1, "só a ponta comum é herdada");
        hub.send(1, a1, b"entrada").unwrap();
        assert_eq!(hub.try_recv(2, i).unwrap(), Some(b"entrada".to_vec()));
        hub.send(2, o, b"saida").unwrap();
        assert_eq!(hub.try_recv(1, a2).unwrap(), Some(b"saida".to_vec()));
        hub.remove_process(2);
        assert_eq!(hub.try_recv(1, a2), Err(CLOSED.into()), "o fim do filho fecha o pipe");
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
    fn grants_travel_in_order_and_are_typed() {
        let mut hub = Hub::new();
        let (a, b) = hub.channel(1).unwrap();
        let g = Grant {
            path: "x.txt".into(),
            rights: 1,
        };
        hub.send(1, a, b"antes").unwrap();
        hub.send_grant(1, a, g.clone()).unwrap();
        hub.send(1, a, b"depois").unwrap();
        // Bytes primeiro; `recv-handle` não leva bytes e deixa a mensagem na fila.
        assert_eq!(hub.try_recv_grant(1, b), Err(DATA_NEXT.into()));
        assert_eq!(hub.try_recv(1, b).unwrap(), Some(b"antes".to_vec()));
        // Agora o handle está na frente: `recv` não o entrega como bytes.
        assert_eq!(hub.try_recv(1, b), Err(GRANT_NEXT.into()));
        assert_eq!(hub.try_recv_grant(1, b).unwrap(), Some(g));
        assert_eq!(hub.try_recv(1, b).unwrap(), Some(b"depois".to_vec()));
        assert_eq!(hub.try_recv_grant(1, b).unwrap(), None);
        // O fechamento vale para os dois tipos.
        hub.close(1, a);
        assert_eq!(hub.try_recv_grant(1, b), Err(CLOSED.into()));
    }

    #[test]
    fn surfaces_are_a_third_message_type() {
        use crate::gfx::Borrowed;
        let mut hub = Hub::new();
        let (a, b) = hub.channel(1).unwrap();
        let s = Borrowed {
            owner: 1,
            id: 3,
            width: 4,
            height: 4,
            rights: 1,
        };
        hub.send_surface(1, a, s).unwrap();
        hub.send(1, a, b"x").unwrap();
        assert_eq!(hub.try_recv(1, b), Err(SURFACE_NEXT.into()));
        assert_eq!(hub.try_recv_grant(1, b), Err(SURFACE_NEXT.into()));
        assert_eq!(hub.try_recv_surface(1, b).unwrap(), Some(s));
        assert_eq!(hub.try_recv_surface(1, b), Err(NOT_SURFACE.into()));
        assert_eq!(hub.try_recv(1, b).unwrap(), Some(b"x".to_vec()));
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

#[cfg(test)]
mod object_tests {
    use super::*;
    use alloc::sync::Arc;

    #[test]
    fn objects_cross_the_channel_and_keep_the_queue_typed() {
        let mut hub = Hub::default();
        hub.add_process(1, Vec::new());
        let (a, b) = hub.channel(1).unwrap();
        let obj: Object = Arc::new(7u32);
        hub.send_object(1, a, obj.clone(), 5).unwrap();
        hub.send(1, a, b"x").unwrap();
        assert_eq!(hub.try_recv(1, b), Err(OBJECT_NEXT.into()));
        let (got, rights) = hub.try_recv_object(1, b).unwrap().unwrap();
        assert_eq!(rights, 5);
        assert_eq!(got.downcast_ref::<u32>(), Some(&7));
        assert_eq!(hub.try_recv_object(1, b).err(), Some(NOT_OBJECT.into()));
        assert_eq!(hub.try_recv(1, b), Ok(Some(b"x".to_vec())));
        assert!(matches!(hub.try_recv_object(1, b), Ok(None)));
    }
}
