//! Regras de `sora:app/wm` (A4b), iguais nas duas edições.
//!
//! Cada superfície de app é uma **janela** com um identificador global (1, 2,
//! ... na ordem em que foram abertas, nunca reaproveitado). A ordem da lista é
//! de trás para a frente: a última é a da frente, e é ela que tem o foco.
//! A **área de trabalho** é uma superfície especial do tamanho da tela, atrás
//! de tudo e fora da lista; só existe uma de cada vez no sistema.
//!
//! O Core guarda as janelas no compositor (com posição e pixels) e usa daqui
//! as mensagens; a Linux Edition (sem tela, por enquanto) e o runtime de testes
//! do Core usam o [`Registry`] inteiro.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

pub const DESKTOP_EXISTS: &str = "a área de trabalho já existe";

/// Tamanho da tela onde não há tela de verdade (Linux sem compositor, testes).
pub const HEADLESS_SCREEN: (u32, u32) = (1280, 800);

pub fn no_window(id: u32) -> String {
    format!("janela inexistente: {id}")
}

/// Uma janela como o `wm.windows()` a mostra.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: u32,
    pub app: String,
    pub title: String,
    pub focused: bool,
}

#[derive(Debug, Clone)]
struct Entry {
    id: u32,
    owner: u64,
    surface: u32,
    app: String,
    title: String,
}

/// Janelas sem tela: só a lista, a ordem e a área de trabalho.
#[derive(Debug, Default)]
pub struct Registry {
    wins: Vec<Entry>,
    next: u32,
    desktop: Option<(u64, u32)>,
}

impl Registry {
    pub const fn new() -> Self {
        Self {
            wins: Vec::new(),
            next: 0,
            desktop: None,
        }
    }

    /// Superfície nova do app `owner`: vira janela (na frente). Devolve o id.
    pub fn add(&mut self, owner: u64, surface: u32, app: &str, title: &str) -> u32 {
        self.next += 1;
        self.wins.push(Entry {
            id: self.next,
            owner,
            surface,
            app: app.into(),
            title: title.into(),
        });
        self.next
    }

    /// A superfície foi destruída (janela ou área de trabalho).
    pub fn remove(&mut self, owner: u64, surface: u32) {
        self.wins
            .retain(|e| !(e.owner == owner && e.surface == surface));
        if self.desktop == Some((owner, surface)) {
            self.desktop = None;
        }
    }

    /// O app terminou: some tudo dele.
    pub fn remove_owner(&mut self, owner: u64) {
        self.wins.retain(|e| e.owner != owner);
        if self.desktop.is_some_and(|(o, _)| o == owner) {
            self.desktop = None;
        }
    }

    /// `wm.windows()`.
    pub fn list(&self) -> Vec<WindowInfo> {
        let last = self.wins.len().saturating_sub(1);
        self.wins
            .iter()
            .enumerate()
            .map(|(i, e)| WindowInfo {
                id: e.id,
                app: e.app.clone(),
                title: e.title.clone(),
                focused: i == last,
            })
            .collect()
    }

    /// `wm.focus(id)`: traz para a frente.
    pub fn focus(&mut self, id: u32) -> Result<(), String> {
        let i = self
            .wins
            .iter()
            .position(|e| e.id == id)
            .ok_or_else(|| no_window(id))?;
        let e = self.wins.remove(i);
        self.wins.push(e);
        Ok(())
    }

    /// `wm.desktop()`: a superfície `surface` de `owner` vira a área de trabalho.
    pub fn claim_desktop(&mut self, owner: u64, surface: u32) -> Result<(), String> {
        if self.desktop.is_some() {
            return Err(DESKTOP_EXISTS.into());
        }
        self.desktop = Some((owner, surface));
        Ok(())
    }

    /// Janela com o foco: (dono, superfície); sem janelas, a área de trabalho.
    pub fn focused(&self) -> Option<(u64, u32)> {
        self.wins
            .last()
            .map(|e| (e.owner, e.surface))
            .or(self.desktop)
    }
}

/// Lista de janelas em bytes (resposta de syscall no Core): por janela,
/// id (u32 LE), foco (u8), app e título (u16 LE de tamanho + UTF-8).
pub fn encode_windows(wins: &[WindowInfo]) -> Vec<u8> {
    let mut out = Vec::new();
    for w in wins {
        out.extend_from_slice(&w.id.to_le_bytes());
        out.push(w.focused as u8);
        for s in [&w.app, &w.title] {
            let b = &s.as_bytes()[..s.len().min(u16::MAX as usize)];
            out.extend_from_slice(&(b.len() as u16).to_le_bytes());
            out.extend_from_slice(b);
        }
    }
    out
}

/// Inverso de [`encode_windows`]; `None` se os bytes estiverem truncados.
pub fn decode_windows(mut b: &[u8]) -> Option<Vec<WindowInfo>> {
    fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        let (head, rest) = b.split_at_checked(n)?;
        *b = rest;
        Some(head)
    }
    fn text(b: &mut &[u8]) -> Option<String> {
        let len = u16::from_le_bytes(take(b, 2)?.try_into().ok()?) as usize;
        Some(String::from_utf8_lossy(take(b, len)?).into_owned())
    }
    let mut out = Vec::new();
    while !b.is_empty() {
        let id = u32::from_le_bytes(take(&mut b, 4)?.try_into().ok()?);
        let focused = take(&mut b, 1)?[0] != 0;
        let app = text(&mut b)?;
        let title = text(&mut b)?;
        out.push(WindowInfo {
            id,
            app,
            title,
            focused,
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_focus_and_desktop() {
        let mut r = Registry::new();
        assert_eq!(r.claim_desktop(9, 1), Ok(()));
        assert_eq!(r.claim_desktop(8, 1), Err(DESKTOP_EXISTS.into()));
        assert_eq!(r.focused(), Some((9, 1)), "sem janelas: a área de trabalho");
        let a = r.add(1, 1, "paint", "paint");
        let b = r.add(2, 1, "edit", "edit");
        let list = r.list();
        assert_eq!(list.iter().map(|w| w.id).collect::<Vec<_>>(), [a, b]);
        assert!(list[1].focused && !list[0].focused);
        r.focus(a).unwrap();
        assert_eq!(r.focused(), Some((1, 1)));
        assert_eq!(r.focus(99), Err(no_window(99)));
        r.remove_owner(1);
        assert_eq!(r.list().len(), 1);
        let c = r.add(1, 2, "paint", "paint");
        assert!(c > b, "ids não são reaproveitados");
        r.remove(9, 1);
        assert_eq!(r.claim_desktop(8, 1), Ok(()), "área de trabalho liberada");
        let list = r.list();
        assert_eq!(decode_windows(&encode_windows(&list)), Some(list));
        assert_eq!(decode_windows(&[1, 0]), None);
    }
}
