//! The network on the desktop: an item of the panel and what it opens, with the cable's state
//! and the Wi-Fi networks heard. The host says how things are ([`Engine::set_network`]); the
//! engine only asks for a new search and for the network settings. Without a network device
//! nothing of it is there. Which network to join is not chosen here yet (`wifi.conf`), so
//! none of them can be clicked.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sora_gfx::{Color, GlyphCache, Point, Rect, Size, Surface, draw_text};
use sora_ui::{Icon, IconCache, Scale};

use crate::HostAction;
use crate::engine::Engine;
use crate::look::Look;
use crate::shell::{PanelHit, baseline, style, text_centered};

/// The wired interface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cable {
    /// The machine has none.
    #[default]
    Absent,
    /// No link, or no address yet.
    Down,
    /// Connected, with this IPv4 address.
    Up([u8; 4]),
}

/// A Wi-Fi network that was heard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiNetwork {
    /// Its name. It came from the air: the engine takes out what a name must not do.
    pub name: String,
    /// Whether joining it takes a password.
    pub secured: bool,
    /// dBm.
    pub signal: i8,
    /// The one joined.
    pub connected: bool,
}

/// The Wi-Fi device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wifi {
    /// There is one.
    pub present: bool,
    /// It stopped working.
    pub failed: bool,
    /// A search is under way.
    pub scanning: bool,
    /// Joined to a network.
    pub connected: bool,
    /// The IPv4 address, when the network interface is the Wi-Fi one.
    pub address: Option<[u8; 4]>,
    /// What the last search heard, the strongest first.
    pub networks: Vec<WifiNetwork>,
}

/// What the machine has of a network.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetworkStatus {
    /// The wired interface.
    pub cable: Cable,
    /// The Wi-Fi device.
    pub wifi: Wifi,
}

impl NetworkStatus {
    /// Whether there is anything to show.
    pub(crate) fn any(&self) -> bool {
        self.cable != Cable::Absent || self.wifi.present
    }

    pub(crate) fn icon(&self) -> Icon {
        match self.cable {
            Cable::Up(_) => Icon::Network,
            _ if self.wifi.connected => Icon::Wifi,
            _ if self.wifi.present => Icon::Wifi,
            _ => Icon::Network,
        }
    }

    pub(crate) fn connected(&self) -> bool {
        matches!(self.cable, Cable::Up(_)) || self.wifi.connected
    }
}

/// A name as it can be drawn: no control characters, none that reorder the text.
fn shown_name(name: &str) -> String {
    let bad = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    name.chars()
        .take(32)
        .map(|c| if bad(c) { '\u{fffd}' } else { c })
        .collect()
}

/// What can be clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NetAction {
    Search,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Title,
    Cable,
    Separator,
    Wifi,
    Network(usize),
    /// How many are not shown.
    More(usize),
    Note,
    Action(NetAction),
}

impl Row {
    fn height(self) -> i32 {
        match self {
            Row::Title => 32,
            Row::Cable | Row::Wifi => 40,
            Row::Separator => 11,
            Row::Network(_) => 30,
            Row::More(_) | Row::Note => 24,
            Row::Action(_) => 36,
        }
    }
}

const WIDTH: i32 = 300;
const PAD: i32 = 6;
/// Networks listed at most.
const LISTED: usize = 8;

/// The rows for `status`, listing at most `listed` networks.
fn rows(status: &NetworkStatus, listed: usize) -> Vec<Row> {
    let mut rows = alloc::vec![Row::Title, Row::Cable, Row::Separator, Row::Wifi];
    let n = status.wifi.networks.len();
    rows.extend((0..n.min(listed)).map(Row::Network));
    if n > listed {
        rows.push(Row::More(n - listed));
    }
    if n > 0 && !status.wifi.connected {
        rows.push(Row::Note);
    }
    rows.push(Row::Separator);
    if status.wifi.present && !status.wifi.failed {
        rows.push(Row::Action(NetAction::Search));
    }
    rows.push(Row::Action(NetAction::Settings));
    rows
}

pub(crate) struct NetPopup {
    pub open: bool,
    pub rect: Rect,
    pub hover: Option<NetAction>,
    pub sel: Option<NetAction>,
    pub cache: Surface<'static>,
    pub dirty: bool,
    /// The rows as placed, and their scale.
    rows: Vec<Row>,
    s: Scale,
}

impl NetPopup {
    pub fn new() -> NetPopup {
        NetPopup {
            open: false,
            rect: Rect::EMPTY,
            hover: None,
            sel: None,
            cache: Surface::new(0, 0),
            dirty: true,
            rows: Vec::new(),
            s: Scale::ONE,
        }
    }

    /// Opens above `anchor` (screen rect), centred on it, with as many networks as fit.
    pub fn place(&mut self, status: &NetworkStatus, anchor: Rect, screen: Size, s: Scale) {
        self.s = s;
        let m = s.px(4);
        let room = anchor.y - s.px(10) - m - 2 * s.px(PAD);
        let height = |rows: &[Row]| rows.iter().map(|r| s.px(r.height())).sum::<i32>();
        let mut listed = LISTED;
        self.rows = rows(status, listed);
        while listed > 0 && height(&self.rows) > room {
            listed -= 1;
            self.rows = rows(status, listed);
        }
        let size = Size::new(s.px(WIDTH), height(&self.rows) + 2 * s.px(PAD));
        let x = anchor.x + anchor.w / 2 - size.w / 2;
        let x = x.clamp(m, (screen.w - size.w - m).max(m));
        self.rect = Rect::new(x, anchor.y - s.px(10) - size.h, size.w, size.h);
        self.dirty = true;
    }

    /// Each row with where it is (popup-local).
    fn layout(&self) -> impl Iterator<Item = (Row, Rect)> + '_ {
        let mut y = self.s.px(PAD);
        self.rows.iter().map(move |&row| {
            let h = self.s.px(row.height());
            let r = Rect::new(self.s.px(PAD), y, self.rect.w - 2 * self.s.px(PAD), h);
            y += h;
            (row, r)
        })
    }

    /// `None`: not on the popup; `Some(None)`: on it, on nothing to click.
    pub fn hit(&self, p: Point) -> Option<Option<NetAction>> {
        if !self.open || !self.rect.contains(p) {
            return None;
        }
        let l = Point::new(p.x - self.rect.x, p.y - self.rect.y);
        Some(self.layout().find_map(|(row, r)| match row {
            Row::Action(a) if r.contains(l) => Some(a),
            _ => None,
        }))
    }

    /// Moves the keyboard selection.
    pub fn nav(&mut self) {
        let search = self.rows.contains(&Row::Action(NetAction::Search));
        self.sel = Some(match self.sel {
            Some(NetAction::Search) => NetAction::Settings,
            _ if search => NetAction::Search,
            _ => NetAction::Settings,
        });
        self.dirty = true;
    }
}

/// Four bars, as many lit as the signal is strong.
fn bars(c: &mut sora_gfx::Canvas<'_>, look: &Look, r: Rect, signal: i8) {
    let colors = look.ui.colors;
    let lit = match signal {
        -55.. => 4,
        -67.. => 3,
        -78.. => 2,
        _ => 1,
    };
    let (w, gap) = (look.px(3), look.px(2));
    let bottom = r.y + (r.h + look.px(13)) / 2;
    for k in 0..4 {
        let h = look.px(4 + 3 * k);
        let color = if k < lit {
            colors.accent
        } else {
            colors.border_strong
        };
        c.fill_rect(Rect::new(r.x + k * (w + gap), bottom - h, w, h), color);
    }
}

pub(crate) fn render_popup(
    p: &mut NetPopup,
    status: &NetworkStatus,
    look: &Look,
    g: &mut GlyphCache,
    icons: &mut IconCache,
) {
    p.dirty = false;
    let size = p.rect.size();
    let mut cache = core::mem::replace(&mut p.cache, Surface::new(0, 0));
    if cache.size() != size {
        cache = Surface::new(size.w, size.h);
    }
    let (px, pxf) = (|v: i32| look.px(v), |v: f32| look.pxf(v));
    let colors = look.ui.colors;
    let lw = look.line;
    let mut c = cache.canvas();
    c.clear(Color::TRANSPARENT);
    let full = Rect::new(0, 0, size.w, size.h);
    c.fill_rounded_rect(full, pxf(14.0), look.popup_bg);
    c.stroke_rounded_rect(full, pxf(14.0), lw as f32, look.popup_border);
    let strong = style(look, 14.0, colors.text);
    let dim = style(look, 12.0, colors.text_dim);
    for (row, r) in p.layout() {
        let icon_at = Rect::new(r.x + px(10), r.y, px(18), r.h);
        let text_x = r.x + px(40);
        // The right-hand text of a row, ending at its edge.
        let right = |c: &mut sora_gfx::Canvas<'_>, g: &mut GlyphCache, s: &str| {
            let box_ = Rect::new(r.x + px(110), r.y, r.w - px(120), r.h);
            let w = (sora_gfx::measure(&dim, s) as i32).min(box_.w);
            text_centered(
                c,
                g,
                &dim,
                Rect::new(box_.right() - w - px(1), box_.y, w + px(1), box_.h),
                s,
            );
        };
        match row {
            Row::Title => {
                draw_text(
                    &mut c,
                    g,
                    &strong,
                    Point::new(r.x + px(10), baseline(&strong, r.y, r.h)),
                    "Network",
                );
            }
            Row::Separator => {
                c.fill_rect(
                    Rect::new(r.x + px(8), r.y + (r.h - lw + 1) / 2, r.w - px(16), lw),
                    look.border,
                );
            }
            Row::Cable => {
                icons.draw_centered(&mut c, Icon::Network, icon_at, px(18), colors.text_dim);
                draw_text(
                    &mut c,
                    g,
                    &strong,
                    Point::new(text_x, baseline(&strong, r.y, r.h)),
                    "Cable",
                );
                let state = match status.cable {
                    Cable::Absent => String::from("No adapter"),
                    Cable::Down => String::from("Not connected"),
                    Cable::Up([a, b, x, d]) => format!("Connected \u{b7} {a}.{b}.{x}.{d}"),
                };
                right(&mut c, g, &state);
            }
            Row::Wifi => {
                icons.draw_centered(&mut c, Icon::Wifi, icon_at, px(18), colors.text_dim);
                draw_text(
                    &mut c,
                    g,
                    &strong,
                    Point::new(text_x, baseline(&strong, r.y, r.h)),
                    "Wi-Fi",
                );
                let w = &status.wifi;
                let state = match (w.present, w.failed, w.scanning, w.networks.len()) {
                    (true, false, ..) if w.connected => match w.address {
                        Some([a, b, x, d]) => format!("Connected \u{b7} {a}.{b}.{x}.{d}"),
                        None => String::from("Connected"),
                    },
                    (false, ..) => String::from("No adapter"),
                    (_, true, ..) => String::from("Not working"),
                    (_, _, true, _) => String::from("Searching\u{2026}"),
                    (.., 0) => String::from("No networks found"),
                    (.., 1) => String::from("1 network"),
                    (.., n) => format!("{n} networks"),
                };
                right(&mut c, g, &state);
            }
            Row::Network(k) => {
                let Some(n) = status.wifi.networks.get(k) else {
                    continue;
                };
                bars(&mut c, look, icon_at, n.signal);
                let name = if n.connected { colors.accent } else { colors.text };
                let s = style(look, 13.5, name);
                sora_gfx::draw_text_elided(
                    &mut c,
                    g,
                    &s,
                    Point::new(text_x, baseline(&s, r.y, r.h)),
                    &n.name,
                    (r.right() - px(36) - text_x) as f32,
                );
                if n.secured {
                    let lock = Rect::new(r.right() - px(28), r.y, px(16), r.h);
                    icons.draw_centered(&mut c, Icon::Lock, lock, px(14), colors.text_dim);
                }
            }
            Row::More(n) => {
                draw_text(
                    &mut c,
                    g,
                    &dim,
                    Point::new(text_x, baseline(&dim, r.y, r.h)),
                    &format!("and {n} more"),
                );
            }
            Row::Note => {
                let s = style(look, 11.5, colors.text_disabled);
                draw_text(
                    &mut c,
                    g,
                    &s,
                    Point::new(r.x + px(10), baseline(&s, r.y, r.h)),
                    "To join one, name it in /data/etc/wifi.conf",
                );
            }
            Row::Action(a) => {
                if p.hover == Some(a) || p.sel == Some(a) {
                    c.fill_rounded_rect(r, pxf(9.0), look.btn_hover);
                }
                let (icon, label) = match a {
                    NetAction::Search => (Icon::Refresh, "Search again"),
                    NetAction::Settings => (Icon::Settings, "Network settings\u{2026}"),
                };
                icons.draw_centered(&mut c, icon, icon_at, px(18), colors.text_dim);
                draw_text(
                    &mut c,
                    g,
                    &strong,
                    Point::new(text_x, baseline(&strong, r.y, r.h)),
                    label,
                );
            }
        }
    }
    p.cache = cache;
}

impl Engine {
    /// How the network is: the host says so when it changes.
    pub fn set_network(&mut self, mut status: NetworkStatus) {
        for n in &mut status.wifi.networks {
            n.name = shown_name(&n.name);
        }
        if status == self.network {
            return;
        }
        let shown = status.any();
        self.network = status;
        if self.panel.network != shown {
            self.panel.network = shown;
            self.close_menu();
            self.relayout_panel();
            self.dirty_panel();
        } else {
            self.dirty_panel_item(PanelHit::Network);
            if self.net_popup.open {
                self.place_net_popup();
            }
        }
        self.refresh_pointer();
    }

    /// Whether the panel's network popup is open.
    pub fn network_open(&self) -> bool {
        self.net_popup.open
    }

    fn place_net_popup(&mut self) {
        let anchor = self
            .panel
            .network_rect()
            .translate(self.panel.rect.x, self.panel.rect.y);
        if self.net_popup.open {
            self.damage
                .add(self.net_popup.rect.outset(self.overlay_reach()));
        }
        self.net_popup
            .place(&self.network, anchor, self.screen, self.look.s);
        self.damage
            .add(self.net_popup.rect.outset(self.overlay_reach()));
    }

    /// Opens the popup and has the networks searched for again.
    pub(crate) fn open_network(&mut self) {
        self.close_launcher();
        self.close_menu();
        self.place_net_popup();
        self.net_popup.open = true;
        self.net_popup.hover = None;
        self.net_popup.sel = None;
        self.search_wifi();
        self.dirty_panel();
        self.refresh_pointer();
    }

    pub(crate) fn close_network(&mut self) {
        if self.net_popup.open {
            self.net_popup.open = false;
            self.damage
                .add(self.net_popup.rect.outset(self.overlay_reach()));
            self.dirty_panel();
        }
    }

    fn search_wifi(&mut self) {
        let w = &self.network.wifi;
        if w.present && !w.failed && !w.scanning {
            self.actions.push_back(HostAction::ScanWifi);
        }
    }

    pub(crate) fn network_activate(&mut self, action: NetAction) {
        match action {
            NetAction::Search => self.search_wifi(),
            NetAction::Settings => {
                self.close_network();
                self.actions.push_back(HostAction::NetworkSettings);
            }
        }
    }
}
