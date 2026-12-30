//! The screens that stand between a person and the desktop: the first account, the login and
//! the lock. While one is up the engine paints only the wallpaper, this card and the pointer,
//! and everything typed or clicked comes here and nowhere else.
//!
//! The engine checks no password: it asks the host ([`HostAction::CheckPassword`],
//! [`HostAction::CreateAccount`]) and is told the answer ([`Engine::gate_answer`]).

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;

use sora_gfx::{Color, GlyphCache, Point, Rect, Surface, draw_text, draw_text_elided, measure};
use sora_proto::{Key, KeyState, Modifiers};
use sora_ui::Scale;

use crate::HostAction;
use crate::cursor::CursorKind;
use crate::engine::{Engine, Grab};
use crate::keymap::KeyEvent;
use crate::look::{Look, center_in};
use crate::shell::{baseline, style, text_centered};

/// Which screen is up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateKind {
    /// There is no account yet: a name and a password, typed twice.
    FirstAccount,
    /// A name and its password.
    Login,
    /// The password of the person whose session this is.
    Lock,
}

/// What the host found out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateAnswer {
    /// The password is right, or the account was made. A lock opens; the other screens stay
    /// until the host ends.
    Accepted,
    /// A wrong name or password.
    Denied,
    /// Too many wrong ones: not before this many seconds.
    Wait(u32),
    /// Anything else, in words for the person.
    Failed(&'static str),
}

/// The longest password, in bytes.
const PASSWORD_MAX: usize = 128;
const NAME_MAX: usize = 32;

/// A password on its way to whoever checks it. Never shown by `Debug`; erased when dropped.
///
/// The room is for the longest one from the start, so typing never leaves a copy behind.
#[derive(Clone, PartialEq, Eq)]
pub struct Password {
    /// Zero after `len`.
    room: Box<[u8; PASSWORD_MAX]>,
    len: usize,
}

impl Password {
    /// A copy of `text`, cut at the longest password.
    pub fn new(text: &str) -> Password {
        let mut p = Password::empty();
        for c in text.chars() {
            p.push(c);
        }
        p
    }

    fn empty() -> Password {
        Password {
            room: Box::new([0; PASSWORD_MAX]),
            len: 0,
        }
    }

    /// The bytes to check.
    pub fn bytes(&self) -> &[u8] {
        &self.room[..self.len]
    }

    fn push(&mut self, c: char) {
        let mut utf8 = [0; 4];
        let bytes = c.encode_utf8(&mut utf8).as_bytes();
        if let Some(to) = self.room.get_mut(self.len..self.len + bytes.len()) {
            to.copy_from_slice(bytes);
            self.len += bytes.len();
        }
    }

    fn pop(&mut self) {
        while self.len > 0 {
            self.len -= 1;
            let b = core::mem::take(&mut self.room[self.len]);
            // Up to the first byte of the character.
            if b & 0xC0 != 0x80 {
                break;
            }
        }
    }

    fn chars(&self) -> usize {
        self.bytes().iter().filter(|&&b| b & 0xC0 != 0x80).count()
    }

    fn clear(&mut self) {
        self.room.fill(0);
        // The fill is not to be optimised away just before a drop.
        core::hint::black_box(&self.room);
        self.len = 0;
    }
}

impl core::fmt::Debug for Password {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Password(..)")
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Something on the card that takes the keys or a click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    Name,
    Password,
    Confirm,
    Submit,
    Layout,
    Restart,
    PowerOff,
}

impl Item {
    fn is_power(self) -> bool {
        matches!(self, Item::Restart | Item::PowerOff)
    }
}

pub(crate) struct Gate {
    pub kind: GateKind,
    name: String,
    password: Password,
    confirm: Password,
    focus: Item,
    /// The item the button went down on.
    pressed: Option<Item>,
    message: String,
    /// The host has not answered yet.
    busy: bool,
    pub rect: Rect,
    pub cache: Surface<'static>,
    pub dirty: bool,
}

// Logical sizes of the card.
const W: i32 = 340;
const PAD: i32 = 24;
const TITLE_H: i32 = 34;
const SUB_H: i32 = 26;
const LABEL_H: i32 = 18;
const BOX_H: i32 = 36;
const GAP: i32 = 10;
const MESSAGE_H: i32 = 26;
const BUTTON_H: i32 = 38;
const CHIP_H: i32 = 30;

impl Gate {
    fn new(kind: GateKind, name: &str) -> Gate {
        let name: String = name.chars().take(NAME_MAX).collect();
        let focus = if name.is_empty() && kind != GateKind::Lock {
            Item::Name
        } else {
            Item::Password
        };
        Gate {
            kind,
            name,
            password: Password::empty(),
            confirm: Password::empty(),
            focus,
            pressed: None,
            message: String::new(),
            busy: false,
            rect: Rect::EMPTY,
            cache: Surface::new(0, 0),
            dirty: true,
        }
    }

    /// The items of `kind`, in the order Tab goes through them.
    fn items(kind: GateKind) -> &'static [Item] {
        use Item::*;
        match kind {
            GateKind::FirstAccount => &[Name, Password, Confirm, Submit, Layout, Restart, PowerOff],
            GateKind::Login => &[Name, Password, Submit, Layout, Restart, PowerOff],
            GateKind::Lock => &[Password, Submit, Layout],
        }
    }

    fn fields(kind: GateKind) -> i32 {
        Gate::items(kind)
            .iter()
            .filter(|i| matches!(i, Item::Name | Item::Password | Item::Confirm))
            .count() as i32
    }

    fn height(kind: GateKind) -> i32 {
        // The lock shows the name where the others have its field.
        let name = if kind == GateKind::Lock {
            LABEL_H + GAP
        } else {
            0
        };
        2 * PAD
            + TITLE_H
            + SUB_H
            + name
            + Gate::fields(kind) * (LABEL_H + BOX_H + GAP)
            + MESSAGE_H
            + BUTTON_H
            + GAP
            + CHIP_H
    }

    /// Where `item` is on the card (card-local, logical).
    fn place(kind: GateKind, item: Item) -> Rect {
        let top = PAD
            + TITLE_H
            + SUB_H
            + if kind == GateKind::Lock {
                LABEL_H + GAP
            } else {
                0
            };
        let field = |n: i32| {
            Rect::new(
                PAD,
                top + n * (LABEL_H + BOX_H + GAP) + LABEL_H,
                W - 2 * PAD,
                BOX_H,
            )
        };
        let after = top + Gate::fields(kind) * (LABEL_H + BOX_H + GAP) + MESSAGE_H;
        let chips = after + BUTTON_H + GAP;
        match item {
            Item::Name => field(0),
            Item::Password => field(if kind == GateKind::Lock { 0 } else { 1 }),
            Item::Confirm => field(2),
            Item::Submit => Rect::new(PAD, after, W - 2 * PAD, BUTTON_H),
            Item::Layout => Rect::new(PAD, chips, 44, CHIP_H),
            Item::Restart => Rect::new(W - PAD - 84 - 8 - 90, chips, 84, CHIP_H),
            Item::PowerOff => Rect::new(W - PAD - 90, chips, 90, CHIP_H),
        }
    }

    fn scaled(s: Scale, r: Rect) -> Rect {
        Rect::new(s.px(r.x), s.px(r.y), s.px(r.w), s.px(r.h))
    }

    /// The item at `p` (screen pixels).
    fn hit(&self, s: Scale, p: Point) -> Option<Item> {
        let local = Point::new(p.x - self.rect.x, p.y - self.rect.y);
        Gate::items(self.kind)
            .iter()
            .copied()
            .find(|&i| Gate::scaled(s, Gate::place(self.kind, i)).contains(local))
    }

    fn step(&mut self, back: bool) {
        let items = Gate::items(self.kind);
        let n = items.len();
        let at = items.iter().position(|&i| i == self.focus).unwrap_or(0);
        self.focus = items[(at + if back { n - 1 } else { 1 }) % n];
    }
}

impl Engine {
    /// Whose session this is. When the account has a password (`can_return`) the quick menu
    /// offers to sign out and to lock (Logo+L too): without one nobody could get back in.
    /// `None`: nobody's, as root's desktop.
    pub fn set_session(&mut self, name: Option<&str>, can_return: bool) {
        self.menu.open = false;
        self.menu.dirty = true;
        self.menu.signout = name.is_some() && can_return;
        self.menu.lock = name.is_some() && can_return;
        self.user = name.map(String::from);
        self.damage_all();
    }

    /// The screen that is up, if one is.
    pub fn gate(&self) -> Option<GateKind> {
        self.gate.as_ref().map(|g| g.kind)
    }

    /// Puts `kind` up, with `name` already typed. Whatever the desktop was doing with the
    /// pointer and the keys ends here.
    pub fn open_gate(&mut self, kind: GateKind, name: &str) {
        self.let_go_of_buttons();
        self.pointer_leave();
        if let Grab::Resize { win, .. } = self.grab
            && let Some(i) = self.idx(win)
        {
            self.wins[i].resizing = false;
            self.configure(i, true);
        }
        self.grab = Grab::None;
        self.buttons = 0;
        self.logo_alone = false;
        self.kbd.cancel_repeat();
        // Before closing the rest, which looks again at what is under the pointer.
        self.gate = Some(Gate::new(kind, name));
        self.panel.pressed = None;
        self.snap_preview(None);
        self.close_menu();
        self.close_network();
        self.close_launcher();
        self.close_switcher(false);
        self.indicator.until = None;
        self.cursor_to_arrow();
        self.damage_all();
    }

    /// Locks the session, if it is one that can be unlocked.
    pub(crate) fn lock(&mut self) {
        if self.menu.lock
            && let Some(name) = self.user.clone()
        {
            self.open_gate(GateKind::Lock, &name);
        }
    }

    /// The answer to the last [`HostAction::CheckPassword`] or [`HostAction::CreateAccount`].
    pub fn gate_answer(&mut self, answer: GateAnswer) {
        let Some(g) = &mut self.gate else { return };
        if answer == GateAnswer::Accepted {
            if g.kind == GateKind::Lock {
                self.gate = None;
                // Enter, held a little long, is not for the session.
                self.kbd.cancel_repeat();
                self.panel.dirty = true;
                self.damage_all();
                self.refresh_pointer();
            } else {
                g.message = String::from("Starting\u{2026}");
                self.gate_changed();
            }
            return;
        }
        g.message = match answer {
            GateAnswer::Accepted => return,
            GateAnswer::Denied if g.kind == GateKind::Lock => String::from("Wrong password."),
            GateAnswer::Denied => String::from("Wrong name or password."),
            GateAnswer::Wait(s) => format!("Too many tries. Wait {s} s."),
            GateAnswer::Failed(why) => String::from(why),
        };
        g.busy = false;
        g.password.clear();
        g.confirm.clear();
        g.focus = Item::Password;
        self.gate_changed();
    }

    pub(crate) fn gate_changed(&mut self) {
        let reach = self.overlay_reach();
        if let Some(g) = &mut self.gate {
            g.dirty = true;
            self.damage.add(g.rect.outset(reach));
        }
    }

    pub(crate) fn gate_key(&mut self, ev: &KeyEvent) {
        if ev.state == KeyState::Released {
            return;
        }
        let m = ev.mods;
        if m.has(Modifiers::CTRL) || m.has(Modifiers::ALT) || m.has(Modifiers::LOGO) {
            return;
        }
        let Some(g) = &mut self.gate else { return };
        if g.busy {
            // The answer may never come: the machine can be turned off all the same.
            match ev.key {
                Key::Tab => g.step(m.has(Modifiers::SHIFT)),
                Key::Down => g.step(false),
                Key::Up => g.step(true),
                Key::Enter if ev.state == KeyState::Pressed && g.focus.is_power() => {
                    let item = g.focus;
                    self.gate_activate(item);
                }
                _ => return,
            }
            self.gate_changed();
            return;
        }
        match ev.key {
            Key::Tab => g.step(m.has(Modifiers::SHIFT)),
            Key::Down => g.step(false),
            Key::Up => g.step(true),
            Key::Escape => {
                g.password.clear();
                g.confirm.clear();
            }
            Key::Backspace => match g.focus {
                Item::Name => {
                    g.name.pop();
                }
                Item::Password => g.password.pop(),
                Item::Confirm => g.confirm.pop(),
                _ => {}
            },
            Key::Enter => {
                if ev.state == KeyState::Pressed {
                    let item = g.focus;
                    self.gate_activate(item);
                }
            }
            _ => {
                let Some(c) = ev.text.filter(|c| !c.is_control()) else {
                    return;
                };
                match g.focus {
                    Item::Name => {
                        if g.name.len() + c.len_utf8() <= NAME_MAX {
                            g.name.push(c);
                        }
                    }
                    Item::Password => g.password.push(c),
                    Item::Confirm => g.confirm.push(c),
                    item if c == ' ' => self.gate_activate(item),
                    _ => return,
                }
            }
        }
        self.gate_changed();
    }

    /// Enter on an item, or a click on it.
    fn gate_activate(&mut self, item: Item) {
        match item {
            Item::Layout => {
                let l = self.kbd.layout().next();
                self.change_setting(sora_proto::Setting::Layout(l.code().into()));
            }
            Item::Restart => self.actions.push_back(HostAction::Reboot),
            Item::PowerOff => self.actions.push_back(HostAction::PowerOff),
            Item::Name | Item::Password | Item::Confirm | Item::Submit => self.gate_submit(item),
        }
        self.gate_changed();
    }

    /// Asks the host, or moves to the first field still to be filled.
    fn gate_submit(&mut self, from: Item) {
        let Some(g) = &mut self.gate else { return };
        let first = g.kind == GateKind::FirstAccount;
        if g.name.is_empty() {
            g.focus = Item::Name;
        } else if from == Item::Name || g.password.chars() == 0 {
            g.focus = Item::Password;
        } else if first && g.confirm.chars() == 0 {
            g.focus = Item::Confirm;
        } else if first && g.password != g.confirm {
            g.password.clear();
            g.confirm.clear();
            g.focus = Item::Password;
            g.message = String::from("The passwords differ.");
        } else {
            g.busy = true;
            g.message = String::from(if first {
                "Creating the account\u{2026}"
            } else {
                "Checking\u{2026}"
            });
            let name = g.name.clone();
            let password = g.password.clone();
            g.password.clear();
            g.confirm.clear();
            self.actions.push_back(if first {
                HostAction::CreateAccount { name, password }
            } else {
                HostAction::CheckPassword { name, password }
            });
        }
    }

    /// A left button went down (`pressed`) or up while a screen is up.
    pub(crate) fn gate_button(&mut self, pressed: bool) {
        let (s, p) = (self.look.s, self.pointer);
        let Some(g) = &mut self.gate else { return };
        let hit = g.hit(s, p).filter(|i| !g.busy || i.is_power());
        if pressed {
            g.pressed = hit;
            if let Some(i @ (Item::Name | Item::Password | Item::Confirm)) = hit {
                g.focus = i;
                self.gate_changed();
            }
        } else if let Some(i) = g.pressed.take()
            && hit == Some(i)
            && !matches!(i, Item::Name | Item::Password | Item::Confirm)
        {
            self.gate_activate(i);
        }
    }

    pub(crate) fn cursor_to_arrow(&mut self) {
        self.set_cursor(Some(CursorKind::Arrow));
    }

    /// Re-renders the card if it changed.
    pub(crate) fn prepare_gate(&mut self) {
        let look = self.look;
        let layout = self.kbd.layout().short_name();
        let screen = sora_gfx::Rect::new(0, 0, self.screen.w, self.screen.h);
        let Some(g) = &mut self.gate else { return };
        let size = sora_gfx::Size::new(look.px(W), look.px(Gate::height(g.kind)));
        let rect = center_in(size, screen);
        if g.rect != rect {
            g.rect = rect;
            g.dirty = true;
        }
        if g.dirty {
            g.dirty = false;
            render(g, layout, &look, &mut self.glyphs);
        }
    }
}

fn render(g: &mut Gate, layout: &str, look: &Look, glyphs: &mut GlyphCache) {
    let size = g.rect.size();
    if g.cache.size() != size {
        g.cache = Surface::new(size.w, size.h);
    }
    let colors = look.ui.colors;
    let (px, pxf) = (|v: i32| look.px(v), |v: f32| look.pxf(v));
    let line = look.line;
    let kind = g.kind;
    let mut c = g.cache.canvas();
    c.clear(Color::TRANSPARENT);
    let full = Rect::new(0, 0, size.w, size.h);
    c.fill_rounded_rect(full, pxf(18.0), look.popup_bg);
    c.stroke_rounded_rect(full, pxf(18.0), line as f32, look.popup_border);
    let row = |y: i32, h: i32| Rect::new(px(PAD), px(y), px(W - 2 * PAD), px(h));
    let (title, sub, button) = match kind {
        GateKind::FirstAccount => (
            "Welcome to SORAOS",
            "Create the first account.",
            "Create account",
        ),
        GateKind::Login => ("SORAOS", "Sign in.", "Sign in"),
        GateKind::Lock => ("Locked", "Type your password to go back.", "Unlock"),
    };
    text_centered(
        &mut c,
        glyphs,
        &style(look, 21.0, colors.text),
        row(PAD, TITLE_H),
        title,
    );
    text_centered(
        &mut c,
        glyphs,
        &style(look, 13.0, colors.text_dim),
        row(PAD + TITLE_H, SUB_H),
        sub,
    );
    if kind == GateKind::Lock {
        text_centered(
            &mut c,
            glyphs,
            &style(look, 14.0, colors.text),
            row(PAD + TITLE_H + SUB_H, LABEL_H),
            &g.name,
        );
    }
    for &item in Gate::items(kind) {
        let r = Gate::scaled(look.s, Gate::place(kind, item));
        let focused = g.focus == item;
        let ring = if focused { colors.accent } else { look.border };
        match item {
            Item::Name | Item::Password | Item::Confirm => {
                let label = match item {
                    Item::Name => "Name",
                    Item::Password => "Password",
                    _ => "Password again",
                };
                let st = style(look, 12.0, colors.text_dim);
                draw_text(
                    &mut c,
                    glyphs,
                    &st,
                    Point::new(r.x, baseline(&st, r.y - px(LABEL_H), px(LABEL_H))),
                    label,
                );
                c.fill_rounded_rect(r, pxf(9.0), colors.input);
                c.stroke_rounded_rect(
                    r,
                    pxf(9.0),
                    if focused { pxf(1.5) } else { line as f32 },
                    ring,
                );
                let x = r.x + px(12);
                let caret = if item == Item::Name {
                    let st = style(look, 14.0, colors.text);
                    draw_text_elided(
                        &mut c,
                        glyphs,
                        &st,
                        Point::new(x, baseline(&st, r.y, r.h)),
                        &g.name,
                        (r.w - px(24)) as f32,
                    );
                    x + measure(&st, &g.name) as i32 + px(1)
                } else {
                    let secret = if item == Item::Password {
                        &g.password
                    } else {
                        &g.confirm
                    };
                    // As many dots as fit; the rest is typed all the same.
                    let n = (secret.chars() as i32).min((r.w - px(24)) / px(10).max(1));
                    for k in 0..n {
                        let dot = Rect::new(x + k * px(10), r.y + (r.h - px(7)) / 2, px(7), px(7));
                        c.fill_rounded_rect(dot, pxf(3.5), colors.text);
                    }
                    x + n * px(10) + px(1)
                };
                if focused {
                    c.fill_rect(
                        Rect::new(caret, r.y + px(9), px(2).max(1), r.h - px(18)),
                        colors.accent,
                    );
                }
            }
            Item::Submit => {
                c.fill_rounded_rect(r, pxf(10.0), colors.accent);
                if focused {
                    c.stroke_rounded_rect(
                        r.inset(px(3), px(3)),
                        pxf(8.0),
                        pxf(1.5),
                        colors.on_accent,
                    );
                }
                text_centered(
                    &mut c,
                    glyphs,
                    &style(look, 14.0, colors.on_accent),
                    r,
                    button,
                );
            }
            Item::Layout | Item::Restart | Item::PowerOff => {
                c.stroke_rounded_rect(
                    r,
                    pxf(8.0),
                    if focused { pxf(1.5) } else { line as f32 },
                    ring,
                );
                let label = match item {
                    Item::Layout => layout,
                    Item::Restart => "Restart",
                    _ => "Shut down",
                };
                text_centered(
                    &mut c,
                    glyphs,
                    &style(look, 12.0, colors.text_dim),
                    r,
                    label,
                );
            }
        }
    }
    if !g.message.is_empty() {
        let submit = Gate::place(kind, Item::Submit);
        let fg = if g.busy {
            colors.text_dim
        } else {
            colors.danger
        };
        text_centered(
            &mut c,
            glyphs,
            &style(look, 12.5, fg),
            row(submit.y - MESSAGE_H, MESSAGE_H),
            &g.message,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_is_erased_where_it_was() {
        let mut p = Password::new("h\u{e9}llo");
        assert_eq!(p.bytes(), "h\u{e9}llo".as_bytes());
        for left in ["h\u{e9}ll", "h\u{e9}l", "h\u{e9}", "h", "", ""] {
            p.pop();
            assert_eq!(p.bytes(), left.as_bytes());
            assert!(p.room[p.len..].iter().all(|&b| b == 0));
        }
        let mut p = Password::new("secret");
        p.clear();
        assert!(p.bytes().is_empty());
        assert_eq!(*p.room, [0; PASSWORD_MAX]);
    }

    #[test]
    fn a_password_ends_on_a_whole_character() {
        let long = "\u{e9}".repeat(PASSWORD_MAX);
        assert_eq!(Password::new(&long).bytes().len(), PASSWORD_MAX);
        let mut p = Password::new(&"a".repeat(PASSWORD_MAX - 1));
        p.push('\u{e9}');
        assert_eq!(p.bytes().len(), PASSWORD_MAX - 1);
        p.push('a');
        p.push('a');
        assert_eq!(p.bytes().len(), PASSWORD_MAX);
    }
}
