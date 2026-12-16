//! Arquivos: navegador da árvore do sistema (`/`, `/bin`, `/data`), com a pasta pessoal em
//! `/data/home`. Barra lateral (Lugares/Locais), histórico, caminho editável, filtro, colunas
//! ordenáveis (Nome/Tamanho/Tipo/Modificado) e barra de estado com o espaço do volume.
//! Só a pasta pessoal é gravável; o resto é somente leitura (ADR-026).

use sora_ui::kit::{Align, Canvas, Color, Fonts, Icon, Rect, Theme, Weight};

use crate::host::{Host, VEntry, Volume};
use crate::input::{Input, hid};
use crate::widgets::{Glyph, TextField, clamp_scroll, glyph, icon_button, scroll_to_row, scrollbar};
use crate::{Flow, Window};

const W: i32 = 760;
const H: i32 = 500;
const BAR_H: i32 = 48;
const SIDE_W: i32 = 176;
const HEAD_H: i32 = 26;
const ROW_H: i32 = 28;
const STATUS_H: i32 = 30;
const DOUBLE_MS: u64 = 500;
/// Pasta pessoal na árvore do sistema.
pub const HOME: &str = "/data/home";

/// Junta `dir` e `name` na árvore (`/` não duplica).
pub fn join(dir: &str, name: &str) -> String {
    if dir == "/" { format!("/{name}") } else { format!("{dir}/{name}") }
}

/// Pasta acima (`/a/b` → `/a`; a raiz continua raiz).
pub fn parent(dir: &str) -> String {
    match dir.rsplit_once('/') {
        Some(("", _)) | None => "/".to_string(),
        Some((p, _)) => p.to_string(),
    }
}

/// Caminho relativo à pasta pessoal (`/data/home/a` → `a`), se estiver dentro dela.
pub fn home_rel(path: &str) -> Option<String> {
    if path == HOME {
        return Some(String::new());
    }
    path.strip_prefix(HOME).and_then(|r| r.strip_prefix('/')).map(str::to_string)
}

pub fn fmt_size(b: u64) -> String {
    const KIB: u64 = 1024;
    if b < KIB {
        format!("{b} B")
    } else if b < KIB * KIB {
        format!("{} KB", b / KIB)
    } else if b < KIB * KIB * KIB {
        let mb = b as f64 / (KIB * KIB) as f64;
        if mb < 10.0 { format!("{mb:.1} MB") } else { format!("{} MB", mb as u64) }
    } else {
        format!("{:.1} GB", b as f64 / (KIB * KIB * KIB) as f64)
    }
}

/// Qual app abre o arquivo.
pub fn opener(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).as_deref() {
        Some("bmp" | "ppm" | "pbm" | "pgm") => "photos",
        _ => "editor",
    }
}

/// Texto da coluna Tipo.
pub fn kind_of(dir: &str, e: &VEntry) -> &'static str {
    if e.is_dir {
        return "Pasta";
    }
    if dir == "/bin" {
        return "Programa";
    }
    match e.name.rsplit_once('.').map(|(_, x)| x.to_ascii_lowercase()).as_deref() {
        Some("bmp" | "ppm" | "pbm" | "pgm" | "png" | "jpg") => "Imagem",
        Some("txt" | "md" | "rs" | "toml" | "log" | "csv" | "json" | "wit" | "wat") => "Texto",
        _ => "Arquivo",
    }
}

/// “Hoje, 13:02”, “Ontem, 09:15” ou “05/12/2026”; `—` sem data.
pub fn fmt_mtime(mtime: u64, now: u64, offset_min: i32, h24: bool) -> String {
    if mtime == 0 {
        return "—".into();
    }
    let off = i64::from(offset_min) * 60;
    let (y, mo, d, h, mi, ..) = crate::host::civil(mtime as i64 + off);
    let today = (now as i64 + off).div_euclid(86_400);
    let day = (mtime as i64 + off).div_euclid(86_400);
    let hm = if h24 {
        format!("{h:02}:{mi:02}")
    } else {
        format!("{}:{mi:02} {}", if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 { "AM" } else { "PM" })
    };
    match today - day {
        0 => format!("Hoje, {hm}"),
        1 => format!("Ontem, {hm}"),
        _ => format!("{d:02}/{mo:02}/{y}"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SortKey {
    Name,
    Size,
    Kind,
    Modified,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Focus {
    List,
    Path,
    Filter,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Prompt {
    NewDir,
    Rename(String),
}

#[derive(Clone, Debug)]
struct Row {
    e: VEntry,
    /// Itens dentro (só pastas).
    items: Option<usize>,
}

pub struct Files {
    dir: String,
    rows: Vec<Row>,
    /// Índices de `rows` visíveis (após filtro e ordem).
    view: Vec<usize>,
    sel: Option<String>,
    scroll: i32,
    hot: Option<usize>,
    last_click: Option<(usize, u64)>,
    back: Vec<String>,
    fwd: Vec<String>,
    sort: SortKey,
    asc: bool,
    focus: Focus,
    path_field: TextField,
    filter: TextField,
    prompt: Option<(Prompt, TextField)>,
    confirm_delete: bool,
    volume: Option<Volume>,
    status: String,
    status_err: bool,
    mouse: (i32, i32),
    now: u64,
    offset_min: i32,
    h24: bool,
}

impl Default for Files {
    fn default() -> Self {
        Self::new()
    }
}

impl Files {
    pub fn new() -> Self {
        Self {
            dir: HOME.into(),
            rows: Vec::new(),
            view: Vec::new(),
            sel: None,
            scroll: 0,
            hot: None,
            last_click: None,
            back: Vec::new(),
            fwd: Vec::new(),
            sort: SortKey::Name,
            asc: true,
            focus: Focus::List,
            path_field: TextField::default(),
            filter: TextField::default(),
            prompt: None,
            confirm_delete: false,
            volume: None,
            status: String::new(),
            status_err: false,
            mouse: (-1, -1),
            now: 0,
            offset_min: 0,
            h24: true,
        }
    }

    pub fn dir(&self) -> &str {
        &self.dir
    }

    /// Nomes visíveis, na ordem da tela.
    pub fn names(&self) -> Vec<&str> {
        self.view.iter().map(|&i| self.rows[i].e.name.as_str()).collect()
    }

    fn writable(&self) -> bool {
        home_rel(&self.dir).is_some()
    }

    fn say(&mut self, msg: impl Into<String>, err: bool) {
        self.status = msg.into();
        self.status_err = err;
    }

    fn list_rect() -> Rect {
        Rect::new(SIDE_W, BAR_H + HEAD_H, W - SIDE_W, H - BAR_H - HEAD_H - STATUS_H)
    }

    fn reload(&mut self, host: &dyn Host) {
        match host.vfs_list(&self.dir) {
            Ok(v) => {
                self.rows = v
                    .into_iter()
                    .map(|e| {
                        let items = (e.is_dir && self.rows_cap_ok()).then(|| host.vfs_list(&join(&self.dir, &e.name)).map_or(0, |c| c.len()));
                        Row { e, items }
                    })
                    .collect();
                self.say("", false);
            }
            Err(e) => {
                self.rows.clear();
                self.say(format!("Não foi possível abrir a pasta: {e}"), true);
            }
        }
        self.volume = host.vfs_volume(&self.dir).ok();
        self.confirm_delete = false;
        self.now = host.wall_secs();
        self.offset_min = host.utc_offset_min();
        self.h24 = host.clock_24h();
        self.path_field = TextField::new(&self.dir);
        self.resort();
    }

    fn rows_cap_ok(&self) -> bool {
        true
    }

    fn resort(&mut self) {
        let needle = self.filter.text.to_lowercase();
        let mut idx: Vec<usize> = (0..self.rows.len())
            .filter(|&i| needle.is_empty() || self.rows[i].e.name.to_lowercase().contains(&needle))
            .collect();
        let dir = self.dir.clone();
        let (key, asc) = (self.sort, self.asc);
        idx.sort_by(|&a, &b| {
            let (ra, rb) = (&self.rows[a], &self.rows[b]);
            let by = match key {
                SortKey::Name => ra.e.name.to_lowercase().cmp(&rb.e.name.to_lowercase()),
                SortKey::Size => ra.items.map_or(ra.e.size, |n| n as u64).cmp(&rb.items.map_or(rb.e.size, |n| n as u64)),
                SortKey::Kind => kind_of(&dir, &ra.e).cmp(kind_of(&dir, &rb.e)),
                SortKey::Modified => ra.e.mtime.cmp(&rb.e.mtime),
            };
            let by = if asc { by } else { by.reverse() };
            rb.e.is_dir.cmp(&ra.e.is_dir).then(by).then_with(|| ra.e.name.cmp(&rb.e.name))
        });
        self.view = idx;
        let n = self.view.len();
        if self.status.is_empty() || !self.status_err {
            self.status = if n == 1 { "1 item".into() } else { format!("{n} itens") };
        }
        self.scroll = clamp_scroll(self.scroll, n as i32 * ROW_H, Self::list_rect().h);
    }

    fn sel_index(&self) -> Option<usize> {
        let s = self.sel.as_ref()?;
        self.view.iter().position(|&i| &self.rows[i].e.name == s)
    }

    fn select_at(&mut self, i: usize) {
        self.sel = self.view.get(i).map(|&r| self.rows[r].e.name.clone());
        self.confirm_delete = false;
        self.scroll = scroll_to_row(self.scroll, i as i32, ROW_H, Self::list_rect().h);
    }

    fn navigate(&mut self, dir: String, host: &dyn Host, record: bool) {
        if record && dir != self.dir {
            self.back.push(self.dir.clone());
            self.fwd.clear();
        }
        let prev = std::mem::replace(&mut self.dir, dir);
        self.sel = None;
        self.scroll = 0;
        self.filter = TextField::default();
        self.reload(host);
        if self.status_err && self.rows.is_empty() {
            // Destino inexistente: volta para onde estava.
            let msg = self.status.clone();
            self.dir = prev;
            if record {
                self.back.pop();
            }
            self.reload(host);
            self.say(msg, true);
            return;
        }
        host.log(&format!("arquivos: pasta {} ({} itens)", self.dir, self.rows.len()));
    }

    /// Lugares: cria a pasta se ainda não existir.
    fn go_place(&mut self, path: &str, host: &mut dyn Host) {
        if let Some(rel) = home_rel(path)
            && !rel.is_empty()
            && host.vfs_list(path).is_err()
        {
            let _ = host.mkdir(&rel);
        }
        self.navigate(path.to_string(), host, true);
    }

    fn go_back(&mut self, host: &dyn Host) {
        if let Some(p) = self.back.pop() {
            self.fwd.push(self.dir.clone());
            self.navigate(p, host, false);
        }
    }

    fn go_forward(&mut self, host: &dyn Host) {
        if let Some(p) = self.fwd.pop() {
            self.back.push(self.dir.clone());
            self.navigate(p, host, false);
        }
    }

    fn go_up(&mut self, host: &dyn Host) {
        if self.dir != "/" {
            let from = self.dir.rsplit('/').next().unwrap_or("").to_string();
            self.navigate(parent(&self.dir), host, true);
            self.sel = Some(from);
        }
    }

    fn open_selected(&mut self, host: &mut dyn Host) {
        let Some(name) = self.sel.clone() else { return };
        let Some(row) = self.rows.iter().find(|r| r.e.name == name).cloned() else { return };
        let path = join(&self.dir, &name);
        if row.e.is_dir {
            self.navigate(path, host, true);
        } else if let Some(rel) = home_rel(&path) {
            let app = opener(&name);
            match host.spawn(app, std::slice::from_ref(&rel)) {
                Ok(()) => {
                    host.log(&format!("arquivos: abriu {rel} em {app}"));
                    self.say(format!("Aberto em {app}: {name}"), false);
                }
                Err(err) => self.say(format!("Não foi possível abrir: {err}"), true),
            }
        } else {
            self.say("Só dá para abrir arquivos da pasta pessoal.", true);
        }
    }

    fn delete_selected(&mut self, host: &mut dyn Host) {
        let Some(name) = self.sel.clone() else { return };
        let Some(rel) = home_rel(&join(&self.dir, &name)) else {
            self.say("Somente leitura: só a pasta pessoal pode ser alterada.", true);
            return;
        };
        if !self.confirm_delete {
            self.confirm_delete = true;
            self.say(format!("Excluir “{name}”? Aperte Excluir de novo para confirmar."), false);
            return;
        }
        match host.remove(&rel) {
            Ok(()) => {
                host.log(&format!("arquivos: excluiu {rel}"));
                self.sel = None;
                self.reload(host);
                self.say(format!("Excluído: {name}"), false);
            }
            Err(err) => {
                self.confirm_delete = false;
                self.say(format!("Não foi possível excluir: {err}"), true);
            }
        }
    }

    fn start_prompt(&mut self, p: Prompt) {
        if !self.writable() {
            self.say("Somente leitura: só a pasta pessoal pode ser alterada.", true);
            return;
        }
        let text = if let Prompt::Rename(n) = &p { n.clone() } else { String::new() };
        self.prompt = Some((p, TextField::new(&text)));
        self.confirm_delete = false;
    }

    fn finish_prompt(&mut self, host: &mut dyn Host) {
        let Some((kind, f)) = self.prompt.take() else { return };
        let name = f.text.trim().to_string();
        if name.is_empty() {
            return;
        }
        let path = join(&self.dir, &name);
        let Some(rel) = home_rel(&path) else { return };
        let res = match &kind {
            Prompt::NewDir => host.mkdir(&rel).map(|()| format!("arquivos: criou {rel}")),
            Prompt::Rename(old) => {
                if *old == name {
                    return;
                }
                host.vfs_rename(&join(&self.dir, old), &path).map(|()| format!("arquivos: renomeou {old} para {name}"))
            }
        };
        match res {
            Ok(log) => {
                host.log(&log);
                self.reload(host);
                self.sel = Some(name);
                if let Some(i) = self.sel_index() {
                    self.select_at(i);
                }
            }
            Err(e) => {
                let what = if kind == Prompt::NewDir { "criar a pasta" } else { "renomear" };
                host.log(&format!("arquivos: erro ao {what}: {e}"));
                self.say(format!("Não foi possível {what}: {e}"), true);
                self.prompt = Some((kind, f));
            }
        }
    }

    fn set_sort(&mut self, k: SortKey) {
        if self.sort == k {
            self.asc = !self.asc;
        } else {
            self.sort = k;
            self.asc = true;
        }
        self.resort();
    }

    // --- geometria ---------------------------------------------------------------------------

    fn tb_back() -> Rect {
        Rect::new(10, 8, 32, 32)
    }
    fn tb_fwd() -> Rect {
        Rect::new(44, 8, 32, 32)
    }
    fn tb_up() -> Rect {
        Rect::new(78, 8, 32, 32)
    }
    fn tb_refresh() -> Rect {
        Rect::new(W - 42, 8, 32, 32)
    }
    fn tb_new() -> Rect {
        Rect::new(W - 76, 8, 32, 32)
    }
    fn tb_filter() -> Rect {
        Rect::new(W - 76 - 8 - 150, 8, 150, 32)
    }
    fn tb_path() -> Rect {
        Rect::new(118, 8, Self::tb_filter().x - 8 - 118, 32)
    }
    fn side_items() -> Vec<(i32, &'static str, &'static str, Icon)> {
        // (y, rótulo, caminho, ícone); y = 0 marca cabeçalho de seção.
        vec![
            (0, "LUGARES", "", Icon::Home),
            (1, "Início", HOME, Icon::Home),
            (2, "Documentos", "/data/home/Documents", Icon::Document),
            (3, "Downloads", "/data/home/Downloads", Icon::Download),
            (4, "Imagens", "/data/home/Pictures", Icon::Image),
            (5, "Música", "/data/home/Music", Icon::Music),
            (6, "LOCAIS", "", Icon::Home),
            (7, "Disco de dados", "/data", Icon::Storage),
            (8, "Sistema", "/", Icon::Cpu),
            (9, "Programas", "/bin", Icon::Grid),
        ]
    }
    fn side_rect(slot: i32) -> Rect {
        let y = BAR_H + 10 + slot * 30 + if slot >= 6 { 8 } else { 0 };
        Rect::new(8, y, SIDE_W - 16, 28)
    }
    fn side_at(x: i32, y: i32) -> Option<&'static str> {
        Self::side_items().into_iter().find(|(s, _, p, _)| !p.is_empty() && Self::side_rect(*s).contains(x, y)).map(|(_, _, p, _)| p)
    }
    fn col_x() -> (i32, i32, i32, i32) {
        let l = Self::list_rect();
        // Nome | Tamanho | Tipo | Modificado
        (l.x + 12, l.right() - 330, l.right() - 230, l.right() - 130)
    }
    fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        let l = Self::list_rect();
        if !l.contains(x, y) {
            return None;
        }
        let i = ((y - l.y + self.scroll) / ROW_H) as usize;
        (i < self.view.len()).then_some(i)
    }
    fn header_at(x: i32, y: i32) -> Option<SortKey> {
        if y < BAR_H || y >= BAR_H + HEAD_H || x < SIDE_W {
            return None;
        }
        let (n, s, k, m) = Self::col_x();
        Some(if x >= m - 6 { SortKey::Modified } else if x >= k - 6 { SortKey::Kind } else if x >= s - 6 { SortKey::Size } else { let _ = n; SortKey::Name })
    }
}

impl Window for Files {
    fn title(&self) -> String {
        "Arquivos".into()
    }

    fn size(&self) -> (u32, u32) {
        (W as u32, H as u32)
    }

    fn start(&mut self, host: &mut dyn Host) {
        let target = host.args().first().cloned().filter(|a| a.starts_with('/')).unwrap_or_else(|| HOME.to_string());
        self.navigate(target, host, false);
    }

    fn event(&mut self, ev: Input, host: &mut dyn Host) -> Flow {
        match ev {
            Input::Close => Flow::Quit,
            Input::PointerMove { x, y } => {
                self.mouse = (x, y);
                self.hot = self.row_at(x, y);
                Flow::Redraw
            }
            Input::PointerDown { x, y, button: 1 } => {
                self.confirm_delete = false;
                if self.prompt.is_some() {
                    return Flow::Redraw;
                }
                self.focus = Focus::List;
                if Self::tb_back().contains(x, y) {
                    self.go_back(host);
                } else if Self::tb_fwd().contains(x, y) {
                    self.go_forward(host);
                } else if Self::tb_up().contains(x, y) {
                    self.go_up(host);
                } else if Self::tb_refresh().contains(x, y) {
                    self.reload(host);
                } else if Self::tb_new().contains(x, y) {
                    self.start_prompt(Prompt::NewDir);
                } else if Self::tb_path().contains(x, y) {
                    self.focus = Focus::Path;
                } else if Self::tb_filter().contains(x, y) {
                    self.focus = Focus::Filter;
                } else if let Some(p) = Self::side_at(x, y) {
                    self.go_place(p, host);
                } else if let Some(k) = Self::header_at(x, y) {
                    self.set_sort(k);
                } else if let Some(i) = self.row_at(x, y) {
                    let now = host.monotonic_ms();
                    let double = self.last_click.is_some_and(|(r, t)| r == i && now.saturating_sub(t) <= DOUBLE_MS);
                    self.select_at(i);
                    self.last_click = Some((i, now));
                    if double {
                        self.last_click = None;
                        self.open_selected(host);
                    }
                }
                Flow::Redraw
            }
            Input::Key { code, ctrl, alt, .. } => {
                if self.prompt.is_some() {
                    match code {
                        hid::ESC => self.prompt = None,
                        hid::ENTER | hid::KEYPAD_ENTER => self.finish_prompt(host),
                        _ => {
                            if let Some((_, f)) = &mut self.prompt {
                                f.key(&ev);
                            }
                        }
                    }
                    return Flow::Redraw;
                }
                if self.focus != Focus::List {
                    match code {
                        hid::ESC => {
                            if self.focus == Focus::Filter {
                                self.filter = TextField::default();
                                self.resort();
                            } else {
                                self.path_field = TextField::new(&self.dir);
                            }
                            self.focus = Focus::List;
                        }
                        hid::ENTER | hid::KEYPAD_ENTER => {
                            if self.focus == Focus::Path {
                                let mut p = self.path_field.text.trim().to_string();
                                if p.len() > 1 {
                                    p = p.trim_end_matches('/').to_string();
                                }
                                if p.starts_with('/') {
                                    self.navigate(p, host, true);
                                } else {
                                    self.say("Digite um caminho absoluto, como /data/home.", true);
                                }
                            }
                            self.focus = Focus::List;
                        }
                        _ => {
                            let f = if self.focus == Focus::Path { &mut self.path_field } else { &mut self.filter };
                            f.key(&ev);
                            if self.focus == Focus::Filter {
                                self.resort();
                            }
                        }
                    }
                    return Flow::Redraw;
                }
                if ctrl && !alt {
                    match code {
                        hid::N => self.start_prompt(Prompt::NewDir),
                        hid::F => self.focus = Focus::Filter,
                        hid::L => self.focus = Focus::Path,
                        _ => return Flow::Idle,
                    }
                    return Flow::Redraw;
                }
                if alt {
                    match code {
                        hid::LEFT => self.go_back(host),
                        hid::RIGHT => self.go_forward(host),
                        hid::UP => self.go_up(host),
                        _ => return Flow::Idle,
                    }
                    return Flow::Redraw;
                }
                let n = self.view.len();
                let cur = self.sel_index();
                let last = n.saturating_sub(1);
                match code {
                    hid::ESC => return Flow::Quit,
                    hid::UP => self.select_at(cur.map_or(last, |i| i.saturating_sub(1))),
                    hid::DOWN => self.select_at(cur.map_or(0, |i| (i + 1).min(last))),
                    hid::HOME => self.select_at(0),
                    hid::END => self.select_at(last),
                    hid::PAGE_UP => self.select_at(cur.unwrap_or(0).saturating_sub(8)),
                    hid::PAGE_DOWN => self.select_at((cur.unwrap_or(0) + 8).min(last)),
                    hid::ENTER | hid::KEYPAD_ENTER => self.open_selected(host),
                    hid::BACKSPACE => self.go_up(host),
                    hid::DELETE => self.delete_selected(host),
                    hid::F5 => self.reload(host),
                    hid::F2 => {
                        if let Some(n) = self.sel.clone() {
                            self.start_prompt(Prompt::Rename(n));
                        }
                    }
                    _ => return Flow::Idle,
                }
                Flow::Redraw
            }
            _ => Flow::Idle,
        }
    }

    fn draw(&mut self, cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, _host: &dyn Host) {
        let (mx, my) = self.mouse;
        cv.fill_rect(cv.bounds(), t.surface);

        // Barra de ferramentas.
        let can_back = !self.back.is_empty();
        let can_fwd = !self.fwd.is_empty();
        icon_button(cv, t, Self::tb_back(), Glyph::Left, Self::tb_back().contains(mx, my), can_back);
        icon_button(cv, t, Self::tb_fwd(), Glyph::Right, Self::tb_fwd().contains(mx, my), can_fwd);
        icon_button(cv, t, Self::tb_up(), Glyph::Up, Self::tb_up().contains(mx, my), self.dir != "/");
        self.path_field.draw(cv, fonts, t, Self::tb_path(), self.focus == Focus::Path, "Caminho");
        self.filter.draw(cv, fonts, t, Self::tb_filter(), self.focus == Focus::Filter, "Filtrar");
        icon_button(cv, t, Self::tb_new(), Glyph::Plus, Self::tb_new().contains(mx, my), self.writable());
        icon_button(cv, t, Self::tb_refresh(), Glyph::Refresh, Self::tb_refresh().contains(mx, my), true);
        cv.fill_rect(Rect::new(0, BAR_H - 1, W, 1), t.border);

        // Barra lateral.
        let side = Rect::new(0, BAR_H, SIDE_W, H - BAR_H - STATUS_H);
        cv.fill_rect(side, t.surface2.mix(t.surface, 0.5));
        cv.fill_rect(Rect::new(SIDE_W - 1, BAR_H, 1, side.h), t.border);
        for (slot, label, path, icon) in Self::side_items() {
            let r = Self::side_rect(slot);
            if path.is_empty() {
                fonts.draw_in(cv, Rect::new(r.x + 8, r.y, r.w, r.h), Align::Left, Weight::SemiBold, 11.0, label, t.dim);
                continue;
            }
            let in_home = self.dir == HOME || self.dir.starts_with(&format!("{HOME}/"));
            let active = if path == "/" || path == HOME || path.starts_with(&format!("{HOME}/")) {
                self.dir == path
            } else {
                !in_home && (self.dir == path || self.dir.starts_with(&format!("{path}/")))
            };
            if active {
                cv.fill_rrect(r, 8, t.accent_bg);
            } else if r.contains(mx, my) {
                cv.fill_rrect(r, 8, t.surface3);
            }
            icon.draw(cv, r.x + 8, r.y + 5, 18, 1.5, if active { t.accent } else { t.dim });
            fonts.draw_in(cv, Rect::new(r.x + 34, r.y, r.w - 36, r.h), Align::Left, Weight::Regular, 14.0, label, t.text);
        }

        // Cabeçalho das colunas.
        let (cn, cs, ck, cm) = Self::col_x();
        let hy = BAR_H;
        let heads = [(cn, "Nome", SortKey::Name), (cs, "Tamanho", SortKey::Size), (ck, "Tipo", SortKey::Kind), (cm, "Modificado", SortKey::Modified)];
        for (x, label, key) in heads {
            fonts.draw_in(cv, Rect::new(x, hy, 120, HEAD_H), Align::Left, Weight::SemiBold, 12.0, label, t.dim);
            if self.sort == key {
                let w = fonts.measure(Weight::SemiBold, 12.0, label);
                glyph(cv, if self.asc { Glyph::Up } else { Glyph::Down }, Rect::new(x + w + 2, hy + 4, 18, 18), t.dim);
            }
        }
        cv.fill_rect(Rect::new(SIDE_W, hy + HEAD_H - 1, W - SIDE_W, 1), t.border);

        // Linhas.
        let l = Self::list_rect();
        let old = cv.set_clip(l);
        if self.view.is_empty() {
            let msg = if self.status_err { "—" } else if self.filter.text.is_empty() { "Pasta vazia" } else { "Nada encontrado" };
            fonts.draw_in(cv, Rect::new(l.x, l.y + 40, l.w, 24), Align::Center, Weight::Regular, 15.0, msg, t.dim);
        }
        for (vi, &ri) in self.view.iter().enumerate() {
            let row = &self.rows[ri];
            let r = Rect::new(l.x + 4, l.y + vi as i32 * ROW_H - self.scroll, l.w - 12, ROW_H - 2);
            if r.bottom() < l.y || r.y > l.bottom() {
                continue;
            }
            if self.sel.as_deref() == Some(row.e.name.as_str()) {
                cv.fill_rrect(r, 7, t.accent_bg);
            } else if self.hot == Some(vi) {
                cv.fill_rrect(r, 7, t.surface2);
            }
            let (icon, ic) = if row.e.is_dir { (Icon::Folder, t.accent) } else { (Icon::Document, t.dim) };
            icon.draw(cv, cn - 4, r.y + 4, 18, 1.5, ic);
            let name = fonts.fit(Weight::Regular, 14.0, &row.e.name, cs - cn - 40);
            fonts.draw_in(cv, Rect::new(cn + 22, r.y, cs - cn - 22, r.h), Align::Left, Weight::Regular, 14.0, &name, t.text);
            let size = match row.items {
                Some(0) => "Vazia".to_string(),
                Some(1) => "1 item".to_string(),
                Some(n) => format!("{n} itens"),
                None if row.e.is_dir => String::new(),
                None => fmt_size(row.e.size),
            };
            fonts.draw_in(cv, Rect::new(cs, r.y, ck - cs, r.h), Align::Left, Weight::Regular, 13.0, &size, t.dim);
            fonts.draw_in(cv, Rect::new(ck, r.y, cm - ck, r.h), Align::Left, Weight::Regular, 13.0, kind_of(&self.dir, &row.e), t.dim);
            let when = fmt_mtime(row.e.mtime, self.now, self.offset_min, self.h24);
            fonts.draw_in(cv, Rect::new(cm, r.y, W - cm - 8, r.h), Align::Left, Weight::Regular, 13.0, &when, t.dim);
        }
        cv.restore_clip(old);
        scrollbar(cv, t, l, self.view.len() as i32 * ROW_H, self.scroll);

        // Barra de estado.
        let sb = Rect::new(0, H - STATUS_H, W, STATUS_H);
        cv.fill_rect(sb, t.surface2);
        cv.fill_rect(Rect::new(0, sb.y, W, 1), t.border);
        let col = if self.status_err { t.danger } else { t.dim };
        let msg = fonts.fit(Weight::Regular, 12.0, &self.status, W / 2 - 24);
        fonts.draw_in(cv, Rect::new(12, sb.y, W / 2 - 12, sb.h), Align::Left, Weight::Regular, 12.0, &msg, col);
        if let Some(v) = self.volume {
            let text = if v.read_only {
                format!("Somente leitura · {}", fmt_size(v.total))
            } else {
                format!("{} livres de {}", fmt_size(v.free), fmt_size(v.total))
            };
            let tw = fonts.measure(Weight::Regular, 12.0, &text);
            let bar = Rect::new(W - 12 - 90, sb.y + 11, 90, 8);
            let mut x = bar.x - 10 - tw;
            if v.read_only {
                glyph(cv, Glyph::Lock, Rect::new(x - 22, sb.y + 4, 20, 22), t.dim);
            } else {
                cv.fill_rrect(bar, 4, t.border);
                let used = v.total.saturating_sub(v.free);
                let w = if v.total == 0 { 0 } else { (u128::from(used as u64) * bar.w as u128 / u128::from(v.total)) as i32 };
                if w > 0 {
                    cv.fill_rrect(Rect::new(bar.x, bar.y, w.max(6), bar.h), 4, t.accent);
                }
            }
            if v.read_only {
                x = W - 12 - tw;
            }
            fonts.draw_in(cv, Rect::new(x, sb.y, tw + 2, sb.h), Align::Left, Weight::Regular, 12.0, &text, t.dim);
        }

        // Pergunta (nova pasta / renomear).
        if let Some((kind, f)) = &self.prompt {
            let box_r = Rect::new(SIDE_W + 60, BAR_H + 60, W - SIDE_W - 120, 84);
            cv.shadow(box_r, 12, 18, 6, Color::rgba(0, 0, 0, 120));
            cv.fill_rrect(box_r, 12, t.surface2);
            let title = if *kind == Prompt::NewDir { "Nome da nova pasta (Enter cria, Esc cancela)" } else { "Novo nome (Enter renomeia, Esc cancela)" };
            fonts.draw_in(cv, Rect::new(box_r.x + 14, box_r.y + 8, box_r.w - 28, 22), Align::Left, Weight::SemiBold, 13.0, title, t.dim);
            f.draw(cv, fonts, t, Rect::new(box_r.x + 14, box_r.y + 36, box_r.w - 28, 34), true, "ex.: fotos");
        }
    }
}

#[cfg(test)]
mod tests_support {
    pub use super::tests::{Mem, sample};
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::DirEntry;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    /// Árvore em memória: chaves são caminhos absolutos; `None` = pasta.
    #[derive(Default)]
    pub struct Mem {
        mono: Cell<u64>,
        pub fs: BTreeMap<String, Option<Vec<u8>>>,
        spawned: Vec<(String, Vec<String>)>,
        logs: RefCell<Vec<String>>,
    }
    impl Mem {
        fn abs(p: &str) -> String {
            if p.is_empty() { HOME.to_string() } else { format!("{HOME}/{p}") }
        }
    }
    impl Host for Mem {
        fn wall_secs(&self) -> u64 {
            1_000_000
        }
        fn monotonic_ms(&self) -> u64 {
            self.mono.get()
        }
        fn log(&self, m: &str) {
            self.logs.borrow_mut().push(m.into());
        }
        fn list(&self, _: &str) -> Result<Vec<DirEntry>, String> {
            Err("n/a".into())
        }
        fn vfs_list(&self, p: &str) -> Result<Vec<VEntry>, String> {
            if p != "/" && !matches!(self.fs.get(p), Some(None)) {
                return Err(format!("não existe: {p}"));
            }
            let pre = if p == "/" { "/".to_string() } else { format!("{p}/") };
            Ok(self
                .fs
                .iter()
                .filter_map(|(k, v)| {
                    let rest = k.strip_prefix(&pre)?;
                    (!rest.is_empty() && !rest.contains('/')).then(|| VEntry { name: rest.into(), is_dir: v.is_none(), size: v.as_ref().map_or(0, |d| d.len() as u64), mtime: 999_000 })
                })
                .collect())
        }
        fn vfs_volume(&self, p: &str) -> Result<Volume, String> {
            Ok(Volume { total: 256 << 20, free: 200 << 20, read_only: !p.starts_with(HOME) })
        }
        fn vfs_rename(&mut self, a: &str, b: &str) -> Result<(), String> {
            let v = self.fs.remove(a).ok_or("não existe")?;
            self.fs.insert(b.into(), v);
            Ok(())
        }
        fn mkdir(&mut self, p: &str) -> Result<(), String> {
            let a = Self::abs(p);
            if self.fs.contains_key(&a) {
                return Err(format!("já existe: {p}"));
            }
            self.fs.insert(a, None);
            Ok(())
        }
        fn remove(&mut self, p: &str) -> Result<(), String> {
            self.fs.remove(&Self::abs(p)).map(|_| ()).ok_or_else(|| "não existe".into())
        }
        fn spawn(&mut self, app: &str, args: &[String]) -> Result<(), String> {
            self.spawned.push((app.into(), args.to_vec()));
            Ok(())
        }
    }

    pub fn sample() -> Mem {
        let mut m = Mem::default();
        for d in ["/data", "/data/home", "/data/home/docs", "/bin"] {
            m.fs.insert(d.into(), None);
        }
        m.fs.insert("/data/home/docs/a.txt".into(), Some(b"abc".to_vec()));
        m.fs.insert("/data/home/foto.bmp".into(), Some(vec![0; 2048]));
        m.fs.insert("/data/home/zeta.txt".into(), Some(vec![]));
        m.fs.insert("/bin/calc".into(), Some(vec![0; 10]));
        m
    }

    fn key(f: &mut Files, h: &mut Mem, code: u32) {
        f.event(Input::Key { code, ch: None, shift: false, ctrl: false, alt: false }, h);
    }

    fn typed(f: &mut Files, h: &mut Mem, s: &str) {
        for c in s.chars() {
            f.event(Input::Key { code: 0x09, ch: Some(c), shift: false, ctrl: false, alt: false }, h);
        }
    }

    #[test]
    fn helpers() {
        assert_eq!(join("/", "a"), "/a");
        assert_eq!(join("/a", "b"), "/a/b");
        assert_eq!(parent("/a/b"), "/a");
        assert_eq!(parent("/a"), "/");
        assert_eq!(parent("/"), "/");
        assert_eq!(home_rel("/data/home"), Some(String::new()));
        assert_eq!(home_rel("/data/home/a/b"), Some("a/b".into()));
        assert_eq!(home_rel("/data/homem"), None);
        assert_eq!(home_rel("/bin"), None);
        assert_eq!(fmt_size(10), "10 B");
        assert_eq!(fmt_size(420 * 1024), "420 KB");
        assert_eq!(fmt_size(11 << 20), "11 MB");
        assert_eq!(opener("x.bmp"), "photos");
        assert_eq!(opener("x.txt"), "editor");
        assert_eq!(fmt_mtime(0, 100, 0, true), "—");
        assert_eq!(fmt_mtime(1_000_000, 1_000_100, 0, true), "Hoje, 13:46");
        assert_eq!(fmt_mtime(1_000_000, 1_000_000 + 86_400, 0, true), "Ontem, 13:46");
        assert_eq!(fmt_mtime(1_000_000, 1_000_000 + 5 * 86_400, 0, true), "12/01/1970");
    }

    #[test]
    fn browse_open_and_up() {
        let (mut f, mut h) = (Files::new(), sample());
        f.start(&mut h);
        assert_eq!(f.dir(), HOME);
        assert_eq!(f.names(), ["docs", "foto.bmp", "zeta.txt"], "pastas primeiro, depois por nome");
        key(&mut f, &mut h, hid::DOWN);
        key(&mut f, &mut h, hid::ENTER); // entra em docs
        assert_eq!((f.dir(), f.names()), ("/data/home/docs", vec!["a.txt"]));
        key(&mut f, &mut h, hid::DOWN);
        key(&mut f, &mut h, hid::ENTER); // abre a.txt
        assert_eq!(h.spawned, [("editor".to_string(), vec!["docs/a.txt".to_string()])]);
        key(&mut f, &mut h, hid::BACKSPACE);
        assert_eq!(f.dir(), HOME);
        assert_eq!(f.sel.as_deref(), Some("docs"), "volta com a pasta de onde veio selecionada");
        // Histórico.
        f.event(Input::Key { code: hid::LEFT, ch: None, shift: false, ctrl: false, alt: true }, &mut h);
        assert_eq!(f.dir(), "/data/home/docs");
        f.event(Input::Key { code: hid::RIGHT, ch: None, shift: false, ctrl: false, alt: true }, &mut h);
        assert_eq!(f.dir(), HOME);
    }

    #[test]
    fn places_system_and_readonly() {
        let (mut f, mut h) = (Files::new(), sample());
        f.start(&mut h);
        let r = Files::side_rect(9);
        f.event(Input::PointerDown { x: r.x + 4, y: r.y + 4, button: 1 }, &mut h);
        assert_eq!((f.dir(), f.names()), ("/bin", vec!["calc"]));
        assert!(!f.writable() && f.volume.is_some_and(|v| v.read_only));
        // Somente leitura: criar/excluir/abrir fora da pasta pessoal avisa.
        key(&mut f, &mut h, hid::DOWN);
        key(&mut f, &mut h, hid::DELETE);
        assert!(f.status_err && h.fs.contains_key("/bin/calc"));
        key(&mut f, &mut h, hid::ENTER);
        assert!(h.spawned.is_empty() && f.status_err);
        f.event(Input::Key { code: hid::N, ch: None, shift: false, ctrl: true, alt: false }, &mut h);
        assert!(f.prompt.is_none());
        // Lugar que não existe ainda é criado na pasta pessoal.
        let r = Files::side_rect(2);
        f.event(Input::PointerDown { x: r.x + 4, y: r.y + 4, button: 1 }, &mut h);
        assert_eq!(f.dir(), "/data/home/Documents");
        assert!(h.fs.contains_key("/data/home/Documents"));
    }

    #[test]
    fn path_filter_and_sort() {
        let (mut f, mut h) = (Files::new(), sample());
        f.start(&mut h);
        f.event(Input::PointerDown { x: Files::tb_path().x + 4, y: 20, button: 1 }, &mut h);
        f.path_field = TextField::new("/bin");
        key(&mut f, &mut h, hid::ENTER);
        assert_eq!(f.dir(), "/bin");
        f.path_field = TextField::new("/nao/existe");
        f.focus = Focus::Path;
        key(&mut f, &mut h, hid::ENTER);
        assert_eq!(f.dir(), "/bin", "destino inexistente não tira o usuário da pasta");
        assert!(f.status_err);
        f.navigate(HOME.into(), &h, true);
        f.focus = Focus::Filter;
        typed(&mut f, &mut h, "TXT");
        assert_eq!(f.names(), ["zeta.txt"]);
        key(&mut f, &mut h, hid::ESC);
        assert_eq!(f.names().len(), 3);
        // Ordenar por tamanho (clicar no cabeçalho): crescente e depois decrescente.
        let (_, cs, ..) = Files::col_x();
        f.event(Input::PointerDown { x: cs + 4, y: BAR_H + 4, button: 1 }, &mut h);
        assert_eq!(f.names(), ["docs", "zeta.txt", "foto.bmp"]);
        f.event(Input::PointerDown { x: cs + 4, y: BAR_H + 4, button: 1 }, &mut h);
        assert_eq!(f.names(), ["docs", "foto.bmp", "zeta.txt"]);
    }

    #[test]
    fn create_rename_delete() {
        let (mut f, mut h) = (Files::new(), sample());
        f.start(&mut h);
        f.event(Input::PointerDown { x: Files::tb_new().x + 3, y: Files::tb_new().y + 3, button: 1 }, &mut h);
        typed(&mut f, &mut h, "fotos");
        key(&mut f, &mut h, hid::ENTER);
        assert!(h.fs.contains_key("/data/home/fotos"));
        assert_eq!(f.sel.as_deref(), Some("fotos"));
        assert!(h.logs.borrow().iter().any(|l| l == "arquivos: criou fotos"));
        // Nome repetido: erro e o campo continua aberto.
        f.event(Input::Key { code: hid::N, ch: None, shift: false, ctrl: true, alt: false }, &mut h);
        typed(&mut f, &mut h, "fotos");
        key(&mut f, &mut h, hid::ENTER);
        assert!(f.status_err && f.prompt.is_some());
        key(&mut f, &mut h, hid::ESC);
        // Renomear com F2 (nome longo com espaço e acento).
        f.sel = Some("zeta.txt".into());
        key(&mut f, &mut h, hid::F2);
        for _ in 0..8 {
            key(&mut f, &mut h, hid::BACKSPACE);
        }
        typed(&mut f, &mut h, "Relatório final.txt");
        key(&mut f, &mut h, hid::ENTER);
        assert!(h.fs.contains_key("/data/home/Relatório final.txt") && !h.fs.contains_key("/data/home/zeta.txt"));
        // Exclusão: precisa de duas vezes.
        key(&mut f, &mut h, hid::DELETE);
        assert!(h.fs.contains_key("/data/home/Relatório final.txt"));
        key(&mut f, &mut h, hid::DELETE);
        assert!(!h.fs.contains_key("/data/home/Relatório final.txt"));
        // Mexer na seleção cancela a confirmação.
        f.sel = Some("foto.bmp".into());
        key(&mut f, &mut h, hid::DELETE);
        key(&mut f, &mut h, hid::UP);
        key(&mut f, &mut h, hid::DELETE);
        assert!(h.fs.contains_key("/data/home/foto.bmp"));
    }

    #[test]
    fn double_click_opens_single_selects() {
        let (mut f, mut h) = (Files::new(), sample());
        f.start(&mut h);
        let r = Files::list_rect();
        let (x, y) = (r.x + 50, r.y + 2);
        f.event(Input::PointerDown { x, y, button: 1 }, &mut h);
        assert_eq!(f.dir(), HOME);
        h.mono.set(200);
        f.event(Input::PointerDown { x, y, button: 1 }, &mut h);
        assert_eq!(f.dir(), "/data/home/docs");
    }

    #[test]
    fn draws_every_state() {
        let mut h = sample();
        let mut f = Files::new();
        f.start(&mut h);
        f.prompt = Some((Prompt::NewDir, TextField::new("abc")));
        let (w, hh) = f.size();
        let mut px = vec![0u8; (w * hh * 4) as usize];
        let mut fonts = Fonts::new();
        for dark in [true, false] {
            let t = if dark { Theme::dark() } else { Theme::light() };
            let mut cv = Canvas::new(&mut px, w, hh);
            f.draw(&mut cv, &mut fonts, &t, &h);
        }
        let distinct: std::collections::HashSet<[u8; 4]> = px.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
        assert!(distinct.len() > 8);
        f.prompt = None;
        f.navigate("/bin".into(), &h, true);
        let mut cv = Canvas::new(&mut px, w, hh);
        f.draw(&mut cv, &mut fonts, &Theme::dark(), &h);
    }
}

#[cfg(test)]
mod glue_flow {
    use super::tests_support::*;
    use super::*;
    use crate::input::InputState;

    /// Mesma tradução de teclas que o app WASM faz (HID → `Input`), com o roteiro do gate do Core.
    #[test]
    fn ctrl_n_then_typed_name_creates_folder() {
        let (mut f, mut h) = (Files::new(), sample());
        f.start(&mut h);
        let mut st = InputState::default();
        let codes: [(u32, bool); 16] = [
            (0xE0, true), (0x11, true), (0x11, false), (0xE0, false),
            (0x09, true), (0x09, false), (0x12, true), (0x12, false), (0x17, true), (0x17, false),
            (0x12, true), (0x12, false), (0x16, true), (0x16, false), (0x28, true), (0x28, false),
        ];
        for (c, down) in codes {
            for i in st.key(c, down) {
                f.event(i, &mut h);
            }
        }
        assert!(h.fs.contains_key("/data/home/fotos"), "status: {:?}", f.status);
    }
}
