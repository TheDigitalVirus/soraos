//! Instalador gráfico do Core (I5g, ADR-039). É só a **tela**: pergunta repositório, disco, idioma,
//! teclado e fuso, pede a confirmação e acompanha a instalação. Quem instala é o programa `install`
//! (`libs/coreutils/src/install.rs`), que a tela roda como filho (`Host::pty_*`, como o Terminal) e
//! acompanha pela saída: `conferindo o canal`, `baixando ...`, `progresso N%`, `instalado no disco`
//! ou `install: <erro>`. Assim a gravação, as conferências de hash e a ordem "controle por último"
//! têm um só dono, o que os gates já cobrem.
//!
//! As escolhas de idioma, teclado e fuso valem também para a sessão em curso (como nas
//! Configurações), então o próprio instalador já responde ao teclado escolhido.

use std::collections::VecDeque;

use sora_ui::kit::{Align, Canvas, Fonts, Icon, Rect, Theme, Weight};

use crate::host::{Host, Language};
use crate::input::{Input, hid};
use crate::settings::{ZONES, fmt_offset};
use crate::widgets::{ButtonStyle, TextField, button};
use crate::{Flow, Window};

const W: i32 = 660;
const H: i32 = 480;
const SIDE: i32 = 170;
const POLL_MS: u32 = 150;
/// Discos visíveis de uma vez na página do disco.
const ROWS: usize = 5;
/// Repositório guardado pelo `update`/`install`.
const REPO_FILE: &str = ".sora-update-repo";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Source,
    Disk,
    Language,
    Keyboard,
    Time,
    Confirm,
    Install,
    Done,
}

const STEPS: [(Step, &str); 6] = [
    (Step::Source, "Repositório"),
    (Step::Disk, "Disco"),
    (Step::Language, "Idioma"),
    (Step::Keyboard, "Teclado"),
    (Step::Time, "Fuso horário"),
    (Step::Confirm, "Confirmar"),
];

/// Disco que o sistema deixa gravar (linha de `install --list`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Disk {
    pub id: u32,
    pub name: String,
    pub mib: u64,
    pub writable: bool,
}

/// Parte da instalação em que o `install` está.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Phase {
    #[default]
    Starting,
    Checking,
    BootFiles,
    Partitioning,
    System,
    Verifying,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Phase::Starting => "Iniciando",
            Phase::Checking => "Conferindo o repositório e a assinatura",
            Phase::BootFiles => "Baixando o bootloader e o kernel",
            Phase::Partitioning => "Criando as partições e a partição de boot",
            Phase::System => "Baixando e gravando o sistema",
            Phase::Verifying => "Conferindo o que foi gravado",
        }
    }

    /// Fatia da barra geral (início e tamanho, em %).
    fn span(self) -> (u32, u32) {
        match self {
            Phase::Starting => (0, 0),
            Phase::Checking => (0, 3),
            Phase::BootFiles => (3, 9),
            Phase::Partitioning => (12, 6),
            Phase::System => (18, 72),
            Phase::Verifying => (90, 10),
        }
    }
}

/// Andamento lido da saída do `install`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub phase: Phase,
    /// Percentual do download da imagem (fase `System`).
    pub pct: u32,
    pub done: Option<String>,
    pub error: Option<String>,
}

impl Progress {
    /// Barra geral, de 0 a 100.
    pub fn overall(&self) -> u32 {
        if self.done.is_some() {
            return 100;
        }
        let (start, len) = self.phase.span();
        match self.phase {
            Phase::System => start + len * self.pct.min(100) / 100,
            _ => start,
        }
    }

    /// Interpreta uma linha da saída do `install`.
    pub fn line(&mut self, l: &str) {
        let l = l.trim();
        if let Some(e) = l.strip_prefix("install: ") {
            self.error = Some(e.to_string());
        } else if l.starts_with("conferindo o canal") {
            self.phase = Phase::Checking;
        } else if l.starts_with("baixando bootloader") || l.starts_with("baixando kernel") || l.starts_with("baixando boot.json") {
            self.phase = Phase::BootFiles;
        } else if l.starts_with("gravando a tabela") {
            self.phase = Phase::Partitioning;
        } else if l.starts_with("baixando e gravando o sistema") {
            self.phase = Phase::System;
            self.pct = 0;
        } else if let Some(p) = l.strip_prefix("progresso ").and_then(|p| p.strip_suffix('%')) {
            if let Ok(p) = p.parse::<u32>() {
                self.pct = p.min(100);
            }
        } else if l.starts_with("conferindo o que foi gravado") {
            self.phase = Phase::Verifying;
        } else if l.starts_with("instalado no disco") {
            self.done = Some(l.to_string());
        }
    }
}

/// Lê a saída de `install --list`: `ID NOME TAMANHO MiB sim|não`.
pub fn parse_disks(text: &str) -> Vec<Disk> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            match f.as_slice() {
                [id, name, mib, "MiB", yn] => Some(Disk { id: id.parse().ok()?, name: name.to_string(), mib: mib.parse().ok()?, writable: *yn == "sim" }),
                _ => None,
            }
        })
        .collect()
}

pub struct Installer {
    step: Step,
    repo: TextField,
    testing: bool,
    disks: Vec<Disk>,
    listing: bool,
    list_out: String,
    disk: Option<usize>,
    /// Primeiro disco visível (a lista rola com ↑/↓).
    disk_off: usize,
    lang: Language,
    layout: &'static str,
    zone: usize,
    ack: bool,
    progress: Progress,
    pending: String,
    status: String,
    hot: Option<usize>,
    /// `--selftest` (gates): os eventos do roteiro esperam a lista de discos e o fim da instalação.
    /// O repositório veio do arquivo lembrado e ainda não foi tocado: a primeira tecla o substitui.
    repo_fresh: bool,
    selftest: bool,
    held: VecDeque<Input>,
    closing: bool,
}

impl Default for Installer {
    fn default() -> Self {
        Self::new()
    }
}

impl Installer {
    pub fn new() -> Self {
        Self {
            step: Step::Source,
            repo: TextField::default(),
            testing: false,
            disks: Vec::new(),
            listing: false,
            list_out: String::new(),
            disk: None,
            disk_off: 0,
            lang: Language::PtBr,
            layout: "us",
            // Brasília.
            zone: 1,
            ack: false,
            progress: Progress::default(),
            pending: String::new(),
            status: String::new(),
            hot: None,
            repo_fresh: false,
            selftest: false,
            held: VecDeque::new(),
            closing: false,
        }
    }

    pub fn step(&self) -> Step {
        self.step
    }

    pub fn progress(&self) -> &Progress {
        &self.progress
    }

    fn content() -> Rect {
        Rect::new(SIDE + 24, 24, W - SIDE - 48, H - 24 - 76)
    }

    fn back_rect() -> Rect {
        Rect::new(SIDE + 24, H - 56, 110, 38)
    }

    fn next_rect() -> Rect {
        Rect::new(W - 24 - 150, H - 56, 150, 38)
    }

    fn card(i: usize) -> Rect {
        let c = Self::content();
        Rect::new(c.x, c.y + 60 + i as i32 * 62, c.w, 54)
    }

    fn zone_rect(i: usize) -> Rect {
        let c = Self::content();
        let col = (i / 7) as i32;
        Rect::new(c.x + col * (c.w / 2 + 4), c.y + 60 + (i % 7) as i32 * 34, c.w / 2 - 4, 30)
    }

    fn repo_rect() -> Rect {
        let c = Self::content();
        Rect::new(c.x, c.y + 90, c.w, 38)
    }

    fn channel_rect(i: usize) -> Rect {
        let c = Self::content();
        let w = (c.w - 12) / 2;
        Rect::new(c.x + i as i32 * (w + 12), c.y + 178, w, 44)
    }

    fn ack_rect() -> Rect {
        let c = Self::content();
        Rect::new(c.x, c.y + 218, c.w, 40)
    }

    fn set(&mut self, host: &mut dyn Host, key: &str, value: &str) {
        match host.set_pref(key, value) {
            Ok(()) => self.status.clear(),
            Err(e) => self.status = e,
        }
    }

    /// URL do repositório com a barra final.
    fn repo_url(&self) -> String {
        self.repo.text.trim().to_string()
    }

    fn repo_ok(&self) -> bool {
        let u = self.repo_url();
        (u.starts_with("http://") || u.starts_with("https://")) && u.len() > 8
    }

    fn can_next(&self) -> bool {
        match self.step {
            Step::Source => self.repo_ok(),
            Step::Disk => !self.listing && self.disk.is_some(),
            Step::Confirm => self.ack,
            Step::Install => false,
            _ => true,
        }
    }

    /// Argumentos do `install` para as escolhas feitas.
    pub fn install_args(&self, host: &dyn Host) -> Vec<String> {
        let disk = self.disk.and_then(|i| self.disks.get(i)).map_or(String::new(), |d| d.id.to_string());
        vec![
            self.repo_url(),
            "--disk".into(),
            disk,
            "--channel".into(),
            (if self.testing { "testing" } else { "stable" }).into(),
            "--language".into(),
            self.lang.code().into(),
            "--layout".into(),
            self.layout.into(),
            "--utc-offset".into(),
            ZONES[self.zone].1.to_string(),
            "--clock-24h".into(),
            host.clock_24h().to_string(),
            "--theme".into(),
            (if host.dark() { "dark" } else { "light" }).into(),
            "--yes".into(),
        ]
    }

    fn start_listing(&mut self, host: &mut dyn Host) {
        self.disks.clear();
        self.disk = None;
        self.disk_off = 0;
        self.list_out.clear();
        self.status.clear();
        match host.pty_open("install", &["--list".to_string()]) {
            Ok(()) => self.listing = true,
            Err(e) => self.status = format!("não foi possível listar os discos: {e}"),
        }
    }

    fn go_next(&mut self, host: &mut dyn Host) {
        if !self.can_next() {
            return;
        }
        self.step = match self.step {
            Step::Source => {
                self.start_listing(host);
                Step::Disk
            }
            Step::Disk => Step::Language,
            Step::Language => Step::Keyboard,
            Step::Keyboard => Step::Time,
            Step::Time => Step::Confirm,
            Step::Confirm => {
                let args = self.install_args(host);
                match host.pty_open("install", &args) {
                    Ok(()) => {
                        self.progress = Progress::default();
                        self.pending.clear();
                        host.log("installer: instalação iniciada");
                        Step::Install
                    }
                    Err(e) => {
                        self.status = format!("não foi possível iniciar a instalação: {e}");
                        Step::Confirm
                    }
                }
            }
            s => s,
        };
    }

    fn go_back(&mut self) {
        self.step = match self.step {
            Step::Disk => Step::Source,
            Step::Language => Step::Disk,
            Step::Keyboard => Step::Language,
            Step::Time => Step::Keyboard,
            Step::Confirm => Step::Time,
            // Depois de uma falha, volta para a confirmação (o disco não foi marcado como sistema).
            Step::Install if self.progress.error.is_some() => {
                self.ack = false;
                Step::Confirm
            }
            s => s,
        };
        self.status.clear();
    }

    fn click(&mut self, x: i32, y: i32, host: &mut dyn Host) -> bool {
        let back = matches!(self.step, Step::Disk | Step::Language | Step::Keyboard | Step::Time | Step::Confirm)
            || (self.step == Step::Install && self.progress.error.is_some());
        if back && Self::back_rect().contains(x, y) {
            self.go_back();
            return true;
        }
        if Self::next_rect().contains(x, y) {
            if self.step == Step::Done || (self.step == Step::Install && self.progress.error.is_some()) {
                return false;
            }
            self.go_next(host);
            return true;
        }
        match self.step {
            Step::Source => {
                for i in 0..2 {
                    if Self::channel_rect(i).contains(x, y) {
                        self.testing = i == 1;
                        return true;
                    }
                }
            }
            Step::Disk => {
                for i in 0..ROWS.min(self.disks.len().saturating_sub(self.disk_off)) {
                    if Self::card(i).contains(x, y) {
                        self.disk = Some(self.disk_off + i);
                        return true;
                    }
                }
            }
            Step::Language => {
                for (i, l) in [Language::PtBr, Language::En].iter().enumerate() {
                    if Self::card(i).contains(x, y) {
                        self.lang = *l;
                        self.set(host, "language", l.code());
                        return true;
                    }
                }
            }
            Step::Keyboard => {
                for (i, k) in ["us", "br-abnt2"].iter().enumerate() {
                    if Self::card(i).contains(x, y) {
                        self.layout = k;
                        self.set(host, "layout", k);
                        return true;
                    }
                }
            }
            Step::Time => {
                for i in 0..ZONES.len() {
                    if Self::zone_rect(i).contains(x, y) {
                        self.zone = i;
                        self.set(host, "utc-offset", &ZONES[i].1.to_string());
                        return true;
                    }
                }
            }
            Step::Confirm if Self::ack_rect().contains(x, y) => {
                self.ack = !self.ack;
                return true;
            }
            _ => {}
        }
        false
    }

    /// Lê o que o filho escreveu; `true` se algo mudou.
    fn pump(&mut self, host: &mut dyn Host) -> bool {
        let mut changed = false;
        let out = host.pty_read();
        if !out.is_empty() {
            let text = String::from_utf8_lossy(&out).into_owned();
            if self.listing {
                self.list_out.push_str(&text);
            } else {
                self.pending.push_str(&text);
                while let Some(i) = self.pending.find('\n') {
                    let line: String = self.pending.drain(..=i).collect();
                    self.progress.line(&line);
                }
            }
            changed = true;
        }
        if (self.listing || self.step == Step::Install) && !host.pty_alive() {
            // Última leitura: o que chegou junto com o fim.
            let rest = host.pty_read();
            if self.listing {
                self.list_out.push_str(&String::from_utf8_lossy(&rest));
                // Só se oferece o que dá para gravar (os protegidos ficam de fora).
                self.disks = parse_disks(&self.list_out).into_iter().filter(|d| d.writable).collect();
                self.listing = false;
                if self.disks.is_empty() && self.status.is_empty() {
                    self.status = "nenhum disco gravável encontrado".into();
                }
                // O primeiro disco já vem marcado.
                self.disk = if self.disks.is_empty() { None } else { Some(0) };
                changed = true;
            } else if self.step == Step::Install {
                self.pending.push_str(&String::from_utf8_lossy(&rest));
                let tail = std::mem::take(&mut self.pending);
                for l in tail.lines() {
                    self.progress.line(l);
                }
                if self.progress.done.is_some() {
                    self.step = Step::Done;
                    host.log("installer: instalação concluída");
                } else if self.progress.error.is_none() {
                    self.progress.error = Some("o instalador terminou sem concluir".into());
                }
                changed = true;
            }
        }
        if self.step == Step::Install && self.progress.error.is_some() && self.progress.done.is_none() {
            // Falha: o filho pode ainda estar encerrando; a tela já mostra o erro.
            changed = true;
        }
        changed
    }
}

impl Window for Installer {
    fn title(&self) -> String {
        "Instalador do SORAOS".into()
    }

    fn size(&self) -> (u32, u32) {
        (W as u32, H as u32)
    }

    fn tick_ms(&self) -> Option<u32> {
        Some(POLL_MS)
    }

    fn start(&mut self, host: &mut dyn Host) {
        self.selftest = host.args().iter().any(|a| a == "--selftest");
        // Repositório lembrado pelo `update`/`install`, se houver.
        if let Ok(b) = host.read(REPO_FILE) {
            let t = String::from_utf8_lossy(&b).lines().next().unwrap_or("").trim().to_string();
            self.repo_fresh = !t.is_empty();
            self.repo = TextField::new(&t);
        }
        self.lang = host.language();
        self.layout = if host.layout() == "br-abnt2" { "br-abnt2" } else { "us" };
        if let Some(i) = ZONES.iter().position(|z| z.1 == host.utc_offset_min()) {
            self.zone = i;
        }
    }

    fn tick(&mut self, host: &mut dyn Host) -> Flow {
        let mut changed = self.pump(host);
        if self.selftest {
            // Um evento do roteiro por vez, só quando não há nada em andamento.
            while !self.listing && self.step != Step::Install {
                let Some(ev) = self.held.pop_front() else { break };
                match self.handle(ev, host) {
                    Flow::Quit => return Flow::Quit,
                    Flow::Redraw => changed = true,
                    Flow::Idle => {}
                }
            }
            if self.closing && self.held.is_empty() && !self.listing && (self.step == Step::Done || self.progress.error.is_some() || (self.step == Step::Confirm && !self.status.is_empty())) {
                self.selftest_dump(host);
                return Flow::Quit;
            }
        }
        if changed { Flow::Redraw } else { Flow::Idle }
    }

    fn event(&mut self, ev: Input, host: &mut dyn Host) -> Flow {
        if self.selftest {
            if ev == Input::Close {
                self.closing = true;
            } else if !matches!(ev, Input::PointerMove { .. }) {
                self.held.push_back(ev);
            }
            return Flow::Idle;
        }
        self.handle(ev, host)
    }

    fn draw(&mut self, cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, host: &dyn Host) {
        self.draw_page(cv, fonts, t, host);
    }
}

impl Installer {
    /// Resumo do que a tela mostra no fim, para os gates.
    fn selftest_dump(&self, host: &dyn Host) {
        host.log(&format!("installer: passo {:?}", self.step));
        if !self.status.is_empty() {
            host.log(&format!("installer: aviso {}", self.status));
        }
        if let Some(d) = &self.progress.done {
            host.log(&format!("installer: {d}"));
        }
        if let Some(e) = &self.progress.error {
            host.log(&format!("installer: erro {e}"));
        }
    }

    fn handle(&mut self, ev: Input, host: &mut dyn Host) -> Flow {
        match ev {
            Input::Close => {
                if self.step == Step::Install && self.progress.error.is_none() {
                    // No meio da gravação não se fecha: o disco ficaria sem controle e sem o fim.
                    self.status = "aguarde: a instalação está em andamento".into();
                    Flow::Redraw
                } else {
                    host.pty_close_input();
                    Flow::Quit
                }
            }
            Input::PointerMove { x, y } => {
                let hot = [Self::back_rect(), Self::next_rect()].iter().position(|r| r.contains(x, y));
                if hot != self.hot {
                    self.hot = hot;
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            Input::PointerDown { x, y, button: 1 } => {
                if self.step == Step::Done && Self::next_rect().contains(x, y) {
                    return Flow::Quit;
                }
                if self.click(x, y, host) { Flow::Redraw } else { Flow::Idle }
            }
            Input::Key { code, ch, ctrl: false, alt: false, .. } => {
                if self.step == Step::Source {
                    if code == hid::ENTER {
                        self.go_next(host);
                        return Flow::Redraw;
                    }
                    if self.repo_fresh && (ch.is_some() || code == hid::BACKSPACE || code == hid::DELETE) {
                        self.repo_fresh = false;
                        self.repo = TextField::new("");
                        if ch.is_none() {
                            return Flow::Redraw;
                        }
                    }
                    return if self.repo.key(&ev) { Flow::Redraw } else { Flow::Idle };
                }
                match code {
                    hid::ENTER if self.step == Step::Done => Flow::Quit,
                    hid::ENTER => {
                        self.go_next(host);
                        Flow::Redraw
                    }
                    hid::DOWN | hid::UP if self.step == Step::Disk && !self.disks.is_empty() => {
                        let cur = self.disk.unwrap_or(0);
                        let next = if code == hid::DOWN { (cur + 1).min(self.disks.len() - 1) } else { cur.saturating_sub(1) };
                        self.disk = Some(next);
                        if next < self.disk_off {
                            self.disk_off = next;
                        } else if next >= self.disk_off + ROWS {
                            self.disk_off = next + 1 - ROWS;
                        }
                        Flow::Redraw
                    }
                    hid::ESC if self.step != Step::Install => {
                        self.go_back();
                        Flow::Redraw
                    }
                    _ => Flow::Idle,
                }
            }
            _ => Flow::Idle,
        }
    }

    fn draw_page(&mut self, cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, host: &dyn Host) {
        cv.fill_rect(cv.bounds(), t.surface);
        cv.fill_rect(Rect::new(0, 0, SIDE, H), t.surface2);
        fonts.draw_in(cv, Rect::new(18, 18, SIDE - 30, 32), Align::Left, Weight::SemiBold, 18.0, "Instalar", t.text);
        let current = match self.step {
            Step::Install | Step::Done => STEPS.len(),
            s => STEPS.iter().position(|p| p.0 == s).unwrap_or(0),
        };
        for (i, (_, label)) in STEPS.iter().enumerate() {
            let r = Rect::new(10, 64 + i as i32 * 44, SIDE - 20, 38);
            let active = i == current;
            if active {
                cv.fill_rrect(r, 9, t.accent_bg);
            }
            let col = if active { t.accent } else if i < current { t.text } else { t.dim };
            let icon = if i < current { Icon::Star } else { Icon::Info };
            icon.draw(cv, r.x + 12, r.y + 10, 18, 1.6, col);
            fonts.draw_in(cv, Rect::new(r.x + 40, r.y, r.w - 44, r.h), Align::Left, Weight::SemiBold, 14.0, label, col);
        }
        let c = Self::content();
        let title = match self.step {
            Step::Source => "De onde instalar",
            Step::Disk => "Escolha o disco",
            Step::Language => "Idioma · Language",
            Step::Keyboard => "Teclado",
            Step::Time => "Fuso horário",
            Step::Confirm => "Confirmar",
            Step::Install => "Instalando",
            Step::Done => "Instalação concluída",
        };
        fonts.draw_in(cv, Rect::new(c.x, c.y, c.w, 32), Align::Left, Weight::SemiBold, 22.0, title, t.text);
        let note = |cv: &mut Canvas, fonts: &mut Fonts, y: i32, s: &str, col| {
            fonts.draw_in(cv, Rect::new(c.x, y, c.w, 20), Align::Left, Weight::Regular, 12.0, s, col);
        };
        let option = |cv: &mut Canvas, fonts: &mut Fonts, r: Rect, name: &str, sub: &str, selected: bool, enabled: bool| {
            cv.fill_rrect(r, 11, if selected { t.accent } else { t.border });
            cv.fill_rrect(r.inset(2), 9, if selected { t.accent_bg } else { t.surface2 });
            let fg = if !enabled { t.dim } else if selected { t.accent } else { t.text };
            fonts.draw_in(cv, Rect::new(r.x + 16, r.y + 8, r.w - 32, 22), Align::Left, Weight::SemiBold, 15.0, name, fg);
            fonts.draw_in(cv, Rect::new(r.x + 16, r.y + 29, r.w - 32, 18), Align::Left, Weight::Regular, 12.0, sub, t.dim);
        };
        match self.step {
            Step::Source => {
                note(cv, fonts, c.y + 44, "Endereço do repositório do SORAOS (a pasta onde está o arquivo os-stable):", t.dim);
                self.repo.draw(cv, fonts, t, Self::repo_rect(), true, "https://exemplo.org/soraos");
                if self.repo_fresh {
                    note(cv, fonts, c.y + 132, "Endereço usado na última atualização; digite para trocar.", t.dim);
                }
                note(cv, fonts, c.y + 152, "Canal:", t.dim);
                for (i, (n, s)) in [("stable", "o recomendado"), ("testing", "novidades")].iter().enumerate() {
                    let r = Self::channel_rect(i);
                    let sel = self.testing == (i == 1);
                    cv.fill_rrect(r, 11, if sel { t.accent } else { t.border });
                    cv.fill_rrect(r.inset(2), 9, if sel { t.accent_bg } else { t.surface2 });
                    fonts.draw_in(cv, Rect::new(r.x + 14, r.y, r.w - 28, r.h), Align::Left, Weight::SemiBold, 14.0, &format!("{n} · {s}"), if sel { t.accent } else { t.text });
                }
                note(cv, fonts, c.y + 250, "O sistema confere a assinatura do repositório antes de gravar qualquer coisa.", t.dim);
            }
            Step::Disk => {
                if self.listing {
                    note(cv, fonts, c.y + 50, "procurando discos…", t.dim);
                } else if self.disks.is_empty() {
                    note(cv, fonts, c.y + 50, "nenhum disco gravável encontrado", t.danger);
                } else {
                    let more = if self.disks.len() > ROWS { format!(" ({} discos; ↑ ↓ para ver os outros)", self.disks.len()) } else { String::new() };
                    note(cv, fonts, c.y + 40, &format!("TODO o conteúdo do disco escolhido será apagado.{more}"), t.danger);
                }
                for (i, d) in self.disks.iter().skip(self.disk_off).take(ROWS).enumerate() {
                    option(cv, fonts, Self::card(i), &d.name, &format!("{} MiB", d.mib), self.disk == Some(self.disk_off + i), true);
                }
            }
            Step::Language => {
                option(cv, fonts, Self::card(0), "Português (Brasil)", "nomes de dias e meses, data por extenso", self.lang == Language::PtBr, true);
                option(cv, fonts, Self::card(1), "English", "day and month names, long date", self.lang == Language::En, true);
                note(cv, fonts, c.y + 60 + 2 * 62 + 6, "Vale já para esta sessão e fica gravado no sistema instalado.", t.dim);
            }
            Step::Keyboard => {
                option(cv, fonts, Self::card(0), "Inglês (EUA)", "QWERTY padrão", self.layout == "us", true);
                option(cv, fonts, Self::card(1), "Português (ABNT2)", "ç, acentos com tecla morta (´ ` ~ ^ ¨)", self.layout == "br-abnt2", true);
                note(cv, fonts, c.y + 60 + 2 * 62 + 6, "Vale já para esta sessão (volte ao campo do repositório para testar).", t.dim);
            }
            Step::Time => {
                for (i, (name, off)) in ZONES.iter().enumerate() {
                    let r = Self::zone_rect(i);
                    let sel = i == self.zone;
                    cv.fill_rrect(r, 8, if sel { t.accent_bg } else { t.surface2 });
                    let col = if sel { t.accent } else { t.text };
                    fonts.draw_in(cv, Rect::new(r.x + 10, r.y, r.w - 90, r.h), Align::Left, Weight::Regular, 13.0, name, col);
                    fonts.draw_in(cv, Rect::new(r.x, r.y, r.w - 10, r.h), Align::Right, Weight::Regular, 12.0, &fmt_offset(*off), t.dim);
                }
            }
            Step::Confirm => {
                let disk = self.disk.and_then(|i| self.disks.get(i));
                let rows = [
                    ("Repositório", format!("{} ({})", self.repo_url(), if self.testing { "testing" } else { "stable" })),
                    ("Disco", disk.map_or("?".into(), |d| format!("{} · {} MiB", d.name, d.mib))),
                    ("Idioma", self.lang.code().to_string()),
                    ("Teclado", (if self.layout == "br-abnt2" { "Português (ABNT2)" } else { "Inglês (EUA)" }).into()),
                    ("Fuso", format!("{} · {}", ZONES[self.zone].0, fmt_offset(ZONES[self.zone].1))),
                ];
                for (i, (k, v)) in rows.iter().enumerate() {
                    let r = Rect::new(c.x, c.y + 50 + i as i32 * 32, c.w, 28);
                    cv.fill_rrect(r, 8, t.surface2);
                    fonts.draw_in(cv, Rect::new(r.x + 12, r.y, 110, r.h), Align::Left, Weight::Regular, 13.0, k, t.dim);
                    fonts.draw_in(cv, Rect::new(r.x + 124, r.y, r.w - 136, r.h), Align::Left, Weight::SemiBold, 13.0, v, t.text);
                }
                let r = Self::ack_rect();
                cv.fill_rrect(r, 10, if self.ack { t.accent } else { t.border });
                cv.fill_rrect(r.inset(2), 8, if self.ack { t.accent_bg } else { t.surface2 });
                let label = if self.ack { "✓ Entendo que o disco será apagado por completo" } else { "☐ Entendo que o disco será apagado por completo" };
                fonts.draw_in(cv, Rect::new(r.x + 14, r.y, r.w - 28, r.h), Align::Left, Weight::SemiBold, 14.0, label, if self.ack { t.accent } else { t.text });
            }
            Step::Install => {
                let p = &self.progress;
                let bar = Rect::new(c.x, c.y + 70, c.w, 22);
                cv.fill_rrect(bar, 11, t.surface3);
                let pct = p.overall() as i32;
                if pct > 0 {
                    cv.fill_rrect(Rect::new(bar.x, bar.y, (bar.w * pct / 100).max(22), bar.h), 11, if p.error.is_some() { t.danger } else { t.accent });
                }
                fonts.draw_in(cv, Rect::new(c.x, c.y + 100, c.w, 24), Align::Left, Weight::SemiBold, 15.0, p.phase.label(), t.text);
                fonts.draw_in(cv, Rect::new(c.x, c.y + 100, c.w, 24), Align::Right, Weight::SemiBold, 15.0, &format!("{pct}%"), t.dim);
                if let Some(e) = &p.error {
                    fonts.draw_in(cv, Rect::new(c.x, c.y + 140, c.w, 60), Align::Left, Weight::Regular, 13.0, e, t.danger);
                    note(cv, fonts, c.y + 210, "Nada foi marcado como sistema neste disco. Volte e tente de novo.", t.dim);
                } else {
                    note(cv, fonts, c.y + 140, "Não desligue nem feche. A janela avisa quando terminar.", t.dim);
                }
            }
            Step::Done => {
                let msg = self.progress.done.clone().unwrap_or_default();
                fonts.draw_in(cv, Rect::new(c.x, c.y + 60, c.w, 60), Align::Left, Weight::Regular, 14.0, &msg, t.text);
                note(cv, fonts, c.y + 130, "Desligue, tire o pendrive de instalação e ligue de novo pelo disco instalado.", t.dim);
            }
        }
        if !self.status.is_empty() {
            note(cv, fonts, c.bottom() - 4, &self.status, t.danger);
        }
        // Botões.
        let back = matches!(self.step, Step::Disk | Step::Language | Step::Keyboard | Step::Time | Step::Confirm) || (self.step == Step::Install && self.progress.error.is_some());
        if back {
            button(cv, fonts, t, Self::back_rect(), "Voltar", ButtonStyle::Normal, self.hot == Some(0), false);
        }
        let (label, style) = match self.step {
            Step::Confirm => ("Instalar", ButtonStyle::Accent),
            Step::Done => ("Fechar", ButtonStyle::Accent),
            _ => ("Avançar", ButtonStyle::Accent),
        };
        if self.step == Step::Done || self.can_next() {
            button(cv, fonts, t, Self::next_rect(), label, style, self.hot == Some(1), false);
        } else if self.step != Step::Install {
            button(cv, fonts, t, Self::next_rect(), label, ButtonStyle::Ghost, false, false);
        }
        let _ = host;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sora_host_common::settings::Prefs;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    /// Host com preferências de verdade e um "filho" por `pty_*` com a saída pronta.
    struct H {
        prefs: RefCell<Prefs>,
        opened: Vec<(String, Vec<String>)>,
        /// Saída de cada filho aberto, em pedaços; o filho vive até entregar todos.
        outputs: VecDeque<Vec<&'static str>>,
        cur: Vec<&'static str>,
        files: Vec<(String, String)>,
        logs: RefCell<Vec<String>>,
        args: Vec<String>,
    }

    impl H {
        fn new(outputs: Vec<Vec<&'static str>>) -> Self {
            Self { prefs: RefCell::new(Prefs::default()), opened: vec![], outputs: outputs.into(), cur: vec![], files: vec![], logs: Default::default(), args: vec![] }
        }
    }

    impl Host for H {
        fn wall_secs(&self) -> u64 {
            1_797_006_605
        }
        fn monotonic_ms(&self) -> u64 {
            0
        }
        fn args(&self) -> Vec<String> {
            self.args.clone()
        }
        fn log(&self, m: &str) {
            self.logs.borrow_mut().push(m.into());
        }
        fn dark(&self) -> bool {
            self.prefs.borrow().dark
        }
        fn layout(&self) -> String {
            self.prefs.borrow().layout.code().into()
        }
        fn utc_offset_min(&self) -> i32 {
            self.prefs.borrow().utc_offset_min
        }
        fn clock_24h(&self) -> bool {
            self.prefs.borrow().clock_24h
        }
        fn language(&self) -> Language {
            self.prefs.borrow().language
        }
        fn set_pref(&mut self, k: &str, v: &str) -> Result<(), String> {
            self.prefs.borrow_mut().set(k, v)
        }
        fn read(&self, path: &str) -> Result<Vec<u8>, String> {
            self.files.iter().find(|(p, _)| p == path).map(|(_, c)| c.clone().into_bytes()).ok_or_else(|| "não existe".into())
        }
        fn pty_open(&mut self, app: &str, args: &[String]) -> Result<(), String> {
            self.opened.push((app.into(), args.to_vec()));
            self.cur = self.outputs.pop_front().ok_or("sem filho")?;
            self.cur.reverse();
            Ok(())
        }
        fn pty_read(&mut self) -> Vec<u8> {
            self.cur.pop().map(|s| s.as_bytes().to_vec()).unwrap_or_default()
        }
        fn pty_alive(&mut self) -> bool {
            !self.cur.is_empty()
        }
    }

    const LIST: &str = "ID  NOME      TAMANHO    GRAVÁVEL\n0   sys           64 MiB  não\n1   nv1          240 MiB  sim\n2   sd2          512 MiB  sim\n";

    fn pump(w: &mut Installer, h: &mut H) {
        for _ in 0..40 {
            w.tick(h);
        }
    }

    fn click(w: &mut Installer, h: &mut H, r: Rect) {
        w.event(Input::PointerDown { x: r.x + r.w / 2, y: r.y + r.h / 2, button: 1 }, h);
    }

    fn key(w: &mut Installer, h: &mut H, code: u32) {
        w.event(Input::Key { code, ch: None, shift: false, ctrl: false, alt: false }, h);
    }

    fn type_text(w: &mut Installer, h: &mut H, s: &str) {
        for c in s.chars() {
            w.event(Input::Key { code: 0, ch: Some(c), shift: false, ctrl: false, alt: false }, h);
        }
    }

    #[test]
    fn parses_disks_and_progress() {
        let d = parse_disks(LIST);
        assert_eq!(d.len(), 3);
        assert_eq!(d[0], Disk { id: 0, name: "sys".into(), mib: 64, writable: false });
        assert_eq!(d[2], Disk { id: 2, name: "sd2".into(), mib: 512, writable: true });
        assert!(parse_disks("lixo\nsem nada").is_empty());
        let mut p = Progress::default();
        let mut last = 0;
        for l in [
            "conferindo o canal stable em http://h/",
            "disco nv1 (240 MiB): TODO o conteúdo será apagado.",
            "baixando bootloader (10 bytes)",
            "baixando kernel (10 bytes)",
            "gravando a tabela de partições e a ESP",
            "baixando e gravando o sistema (100 bytes)",
            "progresso 0%",
            "progresso 50%",
            "progresso 100%",
            "conferindo o que foi gravado",
        ] {
            p.line(l);
            assert!(p.overall() >= last, "a barra andou para trás em {l:?}");
            last = p.overall();
        }
        assert_eq!((p.phase, p.overall(), p.done.is_none()), (Phase::Verifying, 90, true));
        p.line("instalado no disco nv1: geração 6, imagem de 4096 bytes. Reinicie pelo disco nv1 para usar o sistema.");
        assert_eq!(p.overall(), 100);
        let mut e = Progress::default();
        e.line("install: http://h/os-stable: o servidor respondeu HTTP 404");
        assert_eq!(e.error.as_deref(), Some("http://h/os-stable: o servidor respondeu HTTP 404"));
    }

    #[test]
    fn full_wizard_runs_install_with_the_choices() {
        // (o repositório lembrado é trocado pela primeira tecla digitada)
        let mut h = H::new(vec![
            vec![LIST],
            vec![
                "conferindo o canal stable em http://h/soraos/\n",
                "baixando bootloader (1 bytes)\nbaixando kernel (1 bytes)\n",
                "gravando a tabela de partições e a ESP\nbaixando e gravando o sistema (100 bytes)\nprogresso 40%\n",
                "progresso 100%\nconferindo o que foi gravado\n",
                "instalado no disco sd2: geração 6, imagem de 100 bytes. Reinicie pelo disco sd2 para usar o sistema.\n",
            ],
        ]);
        h.files.push((REPO_FILE.into(), "http://h/soraos/\n".into()));
        let mut w = Installer::new();
        w.start(&mut h);
        assert_eq!(w.repo.text, "http://h/soraos/");
        assert_eq!(w.step(), Step::Source);
        // Sem repositório válido não avança.
        w.repo = TextField::new("soraos");
        click(&mut w, &mut h, Installer::next_rect());
        assert_eq!(w.step(), Step::Source);
        w.repo = TextField::new("");
        type_text(&mut w, &mut h, "http://h/soraos/");
        key(&mut w, &mut h, hid::ENTER);
        assert_eq!(w.step(), Step::Disk);
        assert_eq!(h.opened[0], ("install".to_string(), vec!["--list".to_string()]));
        // Lista chega; o primeiro disco gravável vem marcado; o protegido não se escolhe.
        pump(&mut w, &mut h);
        // O protegido (`sys`) nem aparece; o primeiro gravável já vem marcado.
        assert_eq!(w.disks.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["nv1", "sd2"]);
        assert_eq!(w.disk, Some(0));
        click(&mut w, &mut h, Installer::card(1));
        assert_eq!(w.disk, Some(1));
        click(&mut w, &mut h, Installer::next_rect());
        // Idioma, teclado e fuso: valem na hora para a sessão.
        assert_eq!(w.step(), Step::Language);
        click(&mut w, &mut h, Installer::card(1));
        assert_eq!(h.language(), Language::En);
        click(&mut w, &mut h, Installer::next_rect());
        click(&mut w, &mut h, Installer::card(1));
        assert_eq!(h.layout(), "br-abnt2");
        click(&mut w, &mut h, Installer::next_rect());
        assert_eq!(w.step(), Step::Time);
        click(&mut w, &mut h, Installer::zone_rect(10));
        assert_eq!(h.utc_offset_min(), 330);
        click(&mut w, &mut h, Installer::zone_rect(1));
        assert_eq!(h.utc_offset_min(), -180);
        click(&mut w, &mut h, Installer::next_rect());
        // Confirmação: sem marcar, "Instalar" não faz nada.
        assert_eq!(w.step(), Step::Confirm);
        click(&mut w, &mut h, Installer::next_rect());
        key(&mut w, &mut h, hid::ENTER);
        assert_eq!((w.step(), h.opened.len()), (Step::Confirm, 1));
        click(&mut w, &mut h, Installer::ack_rect());
        click(&mut w, &mut h, Installer::next_rect());
        assert_eq!(w.step(), Step::Install);
        let args = &h.opened[1];
        assert_eq!(args.0, "install");
        assert_eq!(
            args.1,
            ["http://h/soraos/", "--disk", "2", "--channel", "stable", "--language", "en", "--layout", "br-abnt2", "--utc-offset", "-180", "--clock-24h", "true", "--theme", "dark", "--yes"]
        );
        // Durante a instalação não se fecha; a barra anda; no fim vai para "concluída".
        assert_eq!(w.event(Input::Close, &mut h), Flow::Redraw);
        let mut seen = vec![];
        for _ in 0..8 {
            w.tick(&mut h);
            seen.push(w.progress().overall());
        }
        assert!(seen.windows(2).all(|p| p[0] <= p[1]), "{seen:?}");
        assert_eq!(w.step(), Step::Done);
        assert!(w.progress().done.as_deref().is_some_and(|d| d.contains("sd2")));
        assert_eq!(w.event(Input::PointerDown { x: Installer::next_rect().x + 5, y: Installer::next_rect().y + 5, button: 1 }, &mut h), Flow::Quit);
        assert!(h.logs.borrow().iter().any(|l| l == "installer: instalação concluída"));
    }

    #[test]
    fn a_failed_install_shows_the_error_and_goes_back_to_confirm() {
        let mut h = H::new(vec![vec![LIST], vec!["conferindo o canal stable em http://h/\n", "install: http://h/os-stable: o servidor respondeu HTTP 404\n"]]);
        let mut w = Installer::new();
        w.start(&mut h);
        type_text(&mut w, &mut h, "http://h/");
        key(&mut w, &mut h, hid::ENTER);
        pump(&mut w, &mut h);
        for _ in 0..4 {
            click(&mut w, &mut h, Installer::next_rect());
        }
        assert_eq!(w.step(), Step::Confirm);
        click(&mut w, &mut h, Installer::ack_rect());
        click(&mut w, &mut h, Installer::next_rect());
        pump(&mut w, &mut h);
        assert_eq!(w.step(), Step::Install);
        assert_eq!(w.progress().error.as_deref(), Some("http://h/os-stable: o servidor respondeu HTTP 404"));
        // Com erro, pode fechar ou voltar.
        click(&mut w, &mut h, Installer::back_rect());
        assert_eq!(w.step(), Step::Confirm);
        assert!(!w.ack, "a confirmação tem de ser dada de novo");
    }

    #[test]
    fn child_that_ends_without_finishing_is_an_error_and_no_disk_blocks_next() {
        let mut h = H::new(vec![vec!["ID  NOME      TAMANHO    GRAVÁVEL\n0   sys           64 MiB  não\n"]]);
        let mut w = Installer::new();
        w.start(&mut h);
        type_text(&mut w, &mut h, "https://h/");
        key(&mut w, &mut h, hid::ENTER);
        pump(&mut w, &mut h);
        assert_eq!(w.disk, None);
        key(&mut w, &mut h, hid::ENTER);
        assert_eq!(w.step(), Step::Disk, "sem disco gravável não se avança");
        // Esc volta.
        key(&mut w, &mut h, hid::ESC);
        assert_eq!(w.step(), Step::Source);
    }

    #[test]
    fn the_remembered_repository_is_replaced_by_the_first_key() {
        let mut h = H::new(vec![]);
        h.files.push((REPO_FILE.into(), "https://velho/\n".into()));
        let mut w = Installer::new();
        w.start(&mut h);
        assert_eq!(w.repo.text, "https://velho/");
        type_text(&mut w, &mut h, "http://novo/");
        assert_eq!(w.repo.text, "http://novo/");
        // Apagar também limpa tudo, uma vez.
        let mut w = Installer::new();
        w.start(&mut h);
        key(&mut w, &mut h, hid::BACKSPACE);
        assert_eq!(w.repo.text, "");
        type_text(&mut w, &mut h, "ab");
        key(&mut w, &mut h, hid::BACKSPACE);
        assert_eq!(w.repo.text, "a");
    }

    #[test]
    fn long_disk_lists_scroll_with_the_arrow_keys() {
        let mut list = String::from("ID  NOME      TAMANHO    GRAVÁVEL\n");
        for i in 0..9 {
            list.push_str(&format!("{i:<3} d{i:<8} {:>6} MiB  sim\n", 100 + i));
        }
        let list: &'static str = Box::leak(list.into_boxed_str());
        let mut h = H::new(vec![vec![list]]);
        let mut w = Installer::new();
        w.start(&mut h);
        type_text(&mut w, &mut h, "http://h/");
        key(&mut w, &mut h, hid::ENTER);
        pump(&mut w, &mut h);
        assert_eq!((w.disks.len(), w.disk, w.disk_off), (9, Some(0), 0));
        for _ in 0..7 {
            key(&mut w, &mut h, hid::DOWN);
        }
        assert_eq!((w.disk, w.disk_off), (Some(7), 3));
        // O cartão visível mais baixo é o disco 7; clicar no primeiro escolhe o disco 3.
        click(&mut w, &mut h, Installer::card(0));
        assert_eq!(w.disk, Some(3));
        for _ in 0..20 {
            key(&mut w, &mut h, hid::DOWN);
        }
        assert_eq!((w.disk, w.disk_off), (Some(8), 4));
        for _ in 0..20 {
            key(&mut w, &mut h, hid::UP);
        }
        assert_eq!((w.disk, w.disk_off), (Some(0), 0));
    }

    #[test]
    fn selftest_holds_events_until_the_disk_list_and_closes_when_done() {
        let mut h = H::new(vec![
            vec!["ID  NOME      TAMANHO    GRAVÁVEL\n", "1   nv1          240 MiB  sim\n"],
            vec!["conferindo o canal stable em http://h/\n", "instalado no disco nv1: geração 6, imagem de 1 bytes. Reinicie pelo disco nv1 para usar o sistema.\n"],
        ]);
        h.args = vec!["--selftest".into()];
        let mut w = Installer::new();
        w.start(&mut h);
        // O roteiro chega todo de uma vez, inclusive o fechar.
        type_text(&mut w, &mut h, "http://h/");
        key(&mut w, &mut h, hid::ENTER);
        click(&mut w, &mut h, Installer::card(0));
        for _ in 0..4 {
            click(&mut w, &mut h, Installer::next_rect());
        }
        click(&mut w, &mut h, Installer::ack_rect());
        click(&mut w, &mut h, Installer::next_rect());
        assert_eq!(w.event(Input::Close, &mut h), Flow::Idle);
        assert_eq!(w.step(), Step::Source, "nada anda fora do tique");
        let mut quit = false;
        for _ in 0..40 {
            if w.tick(&mut h) == Flow::Quit {
                quit = true;
                break;
            }
        }
        assert!(quit);
        assert_eq!(w.step(), Step::Done);
        let logs = h.logs.borrow();
        assert!(logs.iter().any(|l| l == "installer: passo Done"));
        assert!(logs.iter().any(|l| l.starts_with("installer: instalado no disco nv1")));
    }

    #[test]
    fn draws_every_step_in_both_themes() {
        let mut h = H::new(vec![vec![LIST]]);
        let mut w = Installer::new();
        w.start(&mut h);
        type_text(&mut w, &mut h, "http://h/");
        let (wd, ht) = w.size();
        let mut fonts = Fonts::new();
        let mut shots = vec![];
        let mut draw = |w: &mut Installer, h: &H| {
            for dark in [true, false] {
                let theme = if dark { Theme::dark() } else { Theme::light() };
                let mut px = vec![0u8; (wd * ht * 4) as usize];
                let mut cv = Canvas::new(&mut px, wd, ht);
                w.draw(&mut cv, &mut fonts, &theme, h);
                let distinct: std::collections::HashSet<[u8; 4]> = px.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
                assert!(distinct.len() > 8, "passo {:?} tema {dark}", w.step());
                shots.push(px);
            }
        };
        draw(&mut w, &h);
        key(&mut w, &mut h, hid::ENTER);
        pump(&mut w, &mut h);
        for _ in 0..5 {
            draw(&mut w, &h);
            click(&mut w, &mut h, Installer::next_rect());
        }
        draw(&mut w, &h);
        // Instalando e concluída (com e sem erro).
        w.step = Step::Install;
        w.progress.line("baixando e gravando o sistema (1 bytes)");
        w.progress.line("progresso 50%");
        draw(&mut w, &h);
        w.progress.line("install: falhou");
        draw(&mut w, &h);
        w.step = Step::Done;
        w.progress.done = Some("instalado no disco nv1: geração 6".into());
        draw(&mut w, &h);
        assert!(shots.len() >= 18);
    }
}
