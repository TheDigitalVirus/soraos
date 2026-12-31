//! The screens that stand between a person and the desktop: the first account, the login and
//! the lock. While one is up nothing of the session is on the screen and nothing typed or
//! clicked reaches it.

#![allow(dead_code)]

#[path = "common/raw.rs"]
mod raw;

use raw::Raw;
use sora_gfx::Surface;
use sora_proto::Event;
use sora_wm::keymap::evdev::*;
use sora_wm::*;

// Evdev codes the engine does not name.
const KEY_E: u16 = 18;
const KEY_R: u16 = 19;
const KEY_T: u16 = 20;
const KEY_S: u16 = 31;
const KEY_L: u16 = 38;
const KEY_C: u16 = 46;
const KEY_N: u16 = 49;

/// The colour `Raw::window` fills its windows with.
const WINDOW: u32 = 0xFF30_6070;

fn shows_the_window(r: &Raw) -> bool {
    r.fb.pixels().contains(&WINDOW)
}

/// A desktop of `ana`'s with one window, settled.
fn desk() -> (Raw, ClientId) {
    let mut r = Raw::new();
    r.eng.set_session(Some("ana"), true);
    let c = r.client();
    r.window(c, 1, 400, 300);
    r.wait(400);
    r.take(c);
    r.actions.clear();
    assert!(shows_the_window(&r));
    (r, c)
}

fn lock(r: &mut Raw) {
    r.key(KEY_LEFTMETA, true);
    r.tap(KEY_L);
    r.key(KEY_LEFTMETA, false);
    r.wait(100);
}

fn type_keys(r: &mut Raw, keys: &[u16]) {
    for &k in keys {
        r.tap(k);
    }
}

/// `secret`, as evdev codes.
const SECRET: [u16; 6] = [KEY_S, KEY_E, KEY_C, KEY_R, KEY_E, KEY_T];

fn input_events(events: Vec<Event>) -> Vec<Event> {
    events
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                Event::Key { .. }
                    | Event::PointerEnter { .. }
                    | Event::PointerMotion { .. }
                    | Event::PointerButton { .. }
                    | Event::Scroll { .. }
                    | Event::CloseRequested { .. }
            )
        })
        .collect()
}

#[test]
fn a_locked_screen_shows_and_passes_nothing() {
    let (mut r, c) = desk();
    lock(&mut r);
    assert_eq!(r.eng.gate(), Some(GateKind::Lock));
    assert!(!shows_the_window(&r));
    r.take(c);
    // Typing, clicking where the window is, scrolling, and every shortcut.
    type_keys(&mut r, &SECRET);
    let f = r.info(c, 1).content;
    r.click(f.x + 10, f.y + 10);
    r.eng.pointer_scroll(r.now, 0, 48);
    r.key(KEY_LEFTALT, true);
    r.tap(KEY_F4);
    r.tap(KEY_F1);
    r.tap(KEY_TAB);
    r.key(KEY_LEFTALT, false);
    r.tap(KEY_LEFTMETA);
    // The panel's power button and launcher are not there to click.
    r.click(1280 - 8 - 6 - 19, 800 - 8 - 24);
    r.click(32, 800 - 8 - 24);
    r.wait(400);
    assert_eq!(input_events(r.take(c)), []);
    assert!(!r.eng.menu_open() && !r.eng.launcher_open() && !r.eng.switcher_open());
    assert!(!shows_the_window(&r));
    // A window that draws while the screen is locked is not seen either.
    r.window(c, 2, 200, 100);
    r.wait(400);
    assert!(!shows_the_window(&r));
    assert!(
        !r.actions
            .iter()
            .any(|a| matches!(a, HostAction::Launch { .. }))
    );
}

#[test]
fn the_password_unlocks_only_when_the_host_says_so() {
    let (mut r, c) = desk();
    lock(&mut r);
    type_keys(&mut r, &SECRET);
    r.tap(KEY_ENTER);
    let asked: Vec<HostAction> = std::mem::take(&mut r.actions);
    assert_eq!(
        asked,
        [HostAction::CheckPassword {
            name: "ana".into(),
            password: Password::new("secret")
        }]
    );
    assert!(!format!("{asked:?}").contains("secret"));
    // While it is being checked, nothing more is asked.
    type_keys(&mut r, &SECRET);
    r.tap(KEY_ENTER);
    assert_eq!(r.actions, []);
    r.eng.gate_answer(GateAnswer::Denied);
    r.wait(100);
    assert_eq!(r.eng.gate(), Some(GateKind::Lock));
    assert!(!shows_the_window(&r));
    // The wrong one is gone: the next is what is typed now.
    r.tap(KEY_A);
    r.tap(KEY_ENTER);
    assert_eq!(
        std::mem::take(&mut r.actions),
        [HostAction::CheckPassword {
            name: "ana".into(),
            password: Password::new("a")
        }]
    );
    r.eng.gate_answer(GateAnswer::Accepted);
    r.wait(100);
    assert_eq!(r.eng.gate(), None);
    assert!(shows_the_window(&r));
    r.take(c);
    r.tap(KEY_A);
    assert!(!input_events(r.take(c)).is_empty());
}

#[test]
fn without_a_person_nothing_locks() {
    let mut r = Raw::new();
    let c = r.client();
    r.window(c, 1, 400, 300);
    r.wait(400);
    lock(&mut r);
    assert_eq!(r.eng.gate(), None);
    assert!(shows_the_window(&r));
    // A person whose account has no password could not get back in.
    r.eng.set_session(Some("ana"), false);
    lock(&mut r);
    assert_eq!(r.eng.gate(), None);
    // Nor after signing out: from the bottom of the menu, Shut down, Restart and then the
    // settings (no such app here).
    menu(&mut r, 3);
    assert_eq!(r.actions, []);
}

/// The quick menu at 100 %, opened from the panel, with its keyboard selection moved `up`
/// times from nothing.
fn menu(r: &mut Raw, up: usize) {
    r.click(1280 - 8 - 6 - 19, 800 - 8 - 24);
    r.wait(100);
    assert!(r.eng.menu_open());
    for _ in 0..up {
        r.tap(KEY_UP);
    }
    r.tap(KEY_ENTER);
    r.wait(100);
}

#[test]
fn the_menu_locks_and_signs_out() {
    // From the bottom: Shut down, Restart, Sign out, Lock.
    let (mut r, _) = desk();
    menu(&mut r, 3);
    assert_eq!(std::mem::take(&mut r.actions), [HostAction::SignOut]);
    menu(&mut r, 4);
    assert_eq!(r.eng.gate(), Some(GateKind::Lock));
}

#[test]
fn login_asks_for_the_name_and_the_password() {
    let mut r = Raw::new();
    r.eng.open_gate(GateKind::Login, "");
    r.wait(100);
    type_keys(&mut r, &[KEY_A, KEY_N, KEY_A]);
    r.tap(KEY_ENTER);
    assert_eq!(r.actions, []);
    type_keys(&mut r, &SECRET);
    r.tap(KEY_ENTER);
    assert_eq!(
        std::mem::take(&mut r.actions),
        [HostAction::CheckPassword {
            name: "ana".into(),
            password: Password::new("secret")
        }]
    );
    // The screen stays up when accepted: the host ends, and no desktop flashes by.
    r.eng.gate_answer(GateAnswer::Accepted);
    r.wait(100);
    assert_eq!(r.eng.gate(), Some(GateKind::Login));
}

#[test]
fn the_first_account_needs_the_password_twice() {
    let mut r = Raw::new();
    r.eng.open_gate(GateKind::FirstAccount, "");
    r.wait(100);
    type_keys(&mut r, &[KEY_A, KEY_N, KEY_A]);
    r.tap(KEY_TAB);
    type_keys(&mut r, &SECRET);
    r.tap(KEY_TAB);
    type_keys(&mut r, &SECRET[..5]);
    r.tap(KEY_ENTER);
    assert_eq!(r.actions, []);
    // Both were emptied, and the password field has the keys again.
    type_keys(&mut r, &SECRET);
    r.tap(KEY_ENTER);
    type_keys(&mut r, &SECRET);
    r.tap(KEY_ENTER);
    assert_eq!(
        std::mem::take(&mut r.actions),
        [HostAction::CreateAccount {
            name: "ana".into(),
            password: Password::new("secret")
        }]
    );
    r.eng.gate_answer(GateAnswer::Failed("That name is taken."));
    r.wait(100);
    assert_eq!(r.eng.gate(), Some(GateKind::FirstAccount));
}

/// What was painted change by change is what painting everything gives.
#[test]
fn a_gate_is_painted_the_same_incrementally() {
    let (mut r, _) = desk();
    lock(&mut r);
    let check = |r: &mut Raw| {
        r.wait(100);
        let mut full = Surface::new(1280, 800);
        r.eng.render_full(&mut full.canvas());
        assert!(full.pixels() == r.fb.pixels());
    };
    check(&mut r);
    type_keys(&mut r, &SECRET);
    check(&mut r);
    r.tap(KEY_BACKSPACE);
    check(&mut r);
    r.tap(KEY_ENTER);
    check(&mut r);
    r.eng.gate_answer(GateAnswer::Wait(4));
    check(&mut r);
    type_keys(&mut r, &SECRET);
    r.tap(KEY_ENTER);
    r.eng.gate_answer(GateAnswer::Accepted);
    check(&mut r);
    assert!(shows_the_window(&r));
}

/// The buttons at 100 %: the login card is 340x340, centred on 1280x800.
#[test]
fn the_buttons_are_clicked() {
    let mut r = Raw::new();
    r.eng.open_gate(GateKind::Login, "ana");
    r.wait(100);
    r.click(470 + 271, 230 + 301);
    r.click(470 + 176, 230 + 301);
    assert_eq!(
        std::mem::take(&mut r.actions),
        [HostAction::PowerOff, HostAction::Reboot]
    );
    // With no password yet, the button only leads to its field.
    r.click(640, 230 + 257);
    assert_eq!(r.actions, []);
    type_keys(&mut r, &SECRET);
    // Pressed on the button and let go elsewhere: nothing.
    r.move_to(640, 230 + 257);
    r.button(true);
    r.move_to(10, 10);
    r.button(false);
    assert_eq!(r.actions, []);
    r.click(640, 230 + 257);
    assert_eq!(r.actions.len(), 1);
}

/// Asks with `secret` and leaves the Enter key down.
fn submit_holding_enter(r: &mut Raw) {
    type_keys(r, &SECRET);
    r.key(KEY_ENTER, true);
    assert!(matches!(
        std::mem::take(&mut r.actions)[..],
        [HostAction::CheckPassword { .. }]
    ));
}

#[test]
fn only_a_right_password_opens_the_lock() {
    for answer in [
        GateAnswer::Denied,
        GateAnswer::Wait(3),
        GateAnswer::Failed("Passwords cannot be checked now."),
    ] {
        let (mut r, _) = desk();
        lock(&mut r);
        submit_holding_enter(&mut r);
        r.key(KEY_ENTER, false);
        r.eng.gate_answer(answer);
        r.wait(400);
        assert_eq!(r.eng.gate(), Some(GateKind::Lock), "{answer:?}");
        assert!(!shows_the_window(&r), "{answer:?}");
    }
}

/// A command left on a terminal's line must not run because Enter was held a little long.
#[test]
fn a_key_held_while_unlocking_stays_with_the_lock() {
    let (mut r, c) = desk();
    lock(&mut r);
    submit_holding_enter(&mut r);
    r.eng.gate_answer(GateAnswer::Accepted);
    assert_eq!(r.eng.gate(), None);
    r.take(c);
    let keys = |r: &mut Raw| {
        r.take(c)
            .into_iter()
            .filter(|e| matches!(e, Event::Key { .. }))
            .count()
    };
    r.wait(1500);
    r.key(KEY_ENTER, false);
    assert_eq!(keys(&mut r), 0);
    // The next one is the session's: down and up.
    r.tap(KEY_ENTER);
    assert_eq!(keys(&mut r), 2);
}

#[test]
fn a_key_held_while_locking_types_nothing() {
    let (mut r, _) = desk();
    r.key(KEY_LEFTMETA, true);
    r.key(KEY_L, true);
    r.key(KEY_LEFTMETA, false);
    r.wait(1500);
    r.key(KEY_L, false);
    type_keys(&mut r, &SECRET);
    r.tap(KEY_ENTER);
    assert_eq!(
        std::mem::take(&mut r.actions),
        [HostAction::CheckPassword {
            name: "ana".into(),
            password: Password::new("secret")
        }]
    );
}

/// A window with the button held on it learns that it went up, and nothing after.
#[test]
fn locking_takes_the_pointer_from_the_session() {
    let (mut r, c) = desk();
    let f = r.info(c, 1).content;
    r.move_to(f.x + 10, f.y + 10);
    r.button(true);
    r.take(c);
    lock(&mut r);
    let ups = r
        .take(c)
        .into_iter()
        .filter(|e| matches!(e, Event::PointerButton { pressed: false, .. }))
        .count();
    assert_eq!(ups, 1);
    r.move_to(f.x + 60, f.y + 60);
    r.button(false);
    assert_eq!(input_events(r.take(c)), []);

    // A window being dragged stays where it was.
    let (mut r, c) = desk();
    let f = r.info(c, 1).content;
    r.move_to(f.x + 100, f.y - 10);
    r.button(true);
    r.move_to(f.x + 120, f.y + 10);
    let at = r.info(c, 1).content;
    assert_ne!(at, f);
    lock(&mut r);
    r.move_to(f.x + 200, f.y + 90);
    assert_eq!(r.info(c, 1).content, at);
}

#[test]
fn what_was_open_is_closed_by_the_lock() {
    let (mut r, _) = desk();
    r.click(1280 - 8 - 6 - 19, 800 - 8 - 24);
    r.wait(100);
    assert!(r.eng.menu_open());
    lock(&mut r);
    assert!(!r.eng.menu_open());

    let (mut r, _) = desk();
    r.tap(KEY_LEFTMETA);
    r.wait(400);
    assert!(r.eng.launcher_open());
    lock(&mut r);
    assert_eq!(r.eng.gate(), Some(GateKind::Lock));
    r.wait(400);
    assert!(!r.eng.launcher_open());
}

/// The answer may never come: the machine can be turned off all the same.
#[test]
fn a_wait_for_the_answer_leaves_only_the_power_buttons() {
    let mut r = Raw::new();
    r.eng.open_gate(GateKind::Login, "ana");
    r.wait(100);
    type_keys(&mut r, &SECRET);
    r.tap(KEY_ENTER);
    r.actions.clear();
    // Neither the button nor the field nor the layout.
    r.click(640, 230 + 257);
    r.click(470 + 40, 230 + 301);
    type_keys(&mut r, &SECRET);
    r.tap(KEY_ENTER);
    assert_eq!(r.actions, []);
    r.click(470 + 271, 230 + 301);
    r.click(470 + 176, 230 + 301);
    assert_eq!(
        std::mem::take(&mut r.actions),
        [HostAction::PowerOff, HostAction::Reboot]
    );
    // By the keys too: from the password, Sign in, the layout, Restart.
    type_keys(&mut r, &[KEY_TAB, KEY_TAB, KEY_ENTER]);
    assert_eq!(r.actions, []);
    type_keys(&mut r, &[KEY_TAB, KEY_ENTER]);
    assert_eq!(std::mem::take(&mut r.actions), [HostAction::Reboot]);
}

#[test]
fn shortcuts_and_escape_leave_no_letters() {
    let (mut r, _) = desk();
    lock(&mut r);
    for held in [KEY_LEFTCTRL, KEY_LEFTALT, KEY_LEFTMETA] {
        r.key(held, true);
        r.tap(KEY_A);
        r.key(held, false);
    }
    r.tap(KEY_ENTER);
    assert_eq!(r.actions, []);
    type_keys(&mut r, &SECRET);
    r.tap(KEY_ESC);
    r.tap(KEY_A);
    r.tap(KEY_ENTER);
    assert_eq!(
        std::mem::take(&mut r.actions),
        [HostAction::CheckPassword {
            name: "ana".into(),
            password: Password::new("a")
        }]
    );
}

#[test]
fn a_name_has_a_longest_length() {
    let mut r = Raw::new();
    r.eng.open_gate(GateKind::Login, "");
    r.wait(100);
    type_keys(&mut r, &[KEY_A; 40]);
    r.tap(KEY_TAB);
    type_keys(&mut r, &SECRET);
    r.tap(KEY_ENTER);
    assert!(matches!(
        &r.actions[..],
        [HostAction::CheckPassword { name, .. }] if name.len() == 32
    ));
}
