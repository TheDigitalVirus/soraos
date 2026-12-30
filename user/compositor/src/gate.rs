//! The host's half of the login, first-account and lock screens (`sora_wm`'s gate): passwords
//! go to `authd`, the first account is made by `/bin/useradd`, and neither is waited for in
//! the frame loop.
//!
//! **Greeter** (`GREETER=first|login`, set by init, which runs it as root): the screen alone,
//! no programs. Once somebody is in, their name is written to the channel init gave it and the
//! compositor ends; init starts that person's desktop.

use alloc::string::String;
use alloc::vec::Vec;

use sora_rt::abi::{obj, signals};
use sora_rt::channel::Channel;
use sora_rt::env;
use sora_rt::process::{self, Command, Process};
use sora_rt::time::{Duration, Instant};
use sora_rt::{AsHandle, Handle, println};
use sora_users::accounts::name_ok;
use sora_users::auth::{PASSWORD_MAX, PASSWORD_MIN, Reply, Request};
use sora_wm::{Engine, GateAnswer, GateKind, Password};

/// What is being waited for.
enum Waiting {
    /// `/bin/useradd` making the first account.
    Account(Process),
    /// `authd`'s answer.
    Reply(Channel),
}

#[derive(Default)]
pub struct Gatekeeper {
    /// The channel to init: only a greeter has one.
    handoff: Option<Channel>,
    pending: Option<Pending>,
    /// The screen last said on the console.
    said: Option<GateKind>,
}

struct Pending {
    name: String,
    password: Password,
    on: Waiting,
    /// When to stop waiting.
    until: Instant,
}

impl Pending {
    fn new(name: String, password: Password, on: Waiting) -> Pending {
        Pending {
            name,
            password,
            on,
            until: Instant::now() + PATIENCE,
        }
    }
}

/// How long an answer may take: a check is a fraction of a second, seconds under emulation.
const PATIENCE: Duration = Duration::from_secs(60);

const CANNOT_CHECK: GateAnswer = GateAnswer::Failed("Passwords cannot be checked now.");
const CANNOT_CREATE: GateAnswer = GateAnswer::Failed("The account could not be created.");

impl Gatekeeper {
    /// Puts up what init asked for. A greeter gets the screen and the channel back to init; a
    /// person's desktop learns whose it is.
    pub fn start(eng: &mut Engine) -> Gatekeeper {
        let mut g = Gatekeeper::default();
        let name = env::var("USER").unwrap_or_default();
        let kind = match env::var("GREETER").as_deref() {
            Some("first") => Some(GateKind::FirstAccount),
            Some("login") => Some(GateKind::Login),
            _ => None,
        };
        if let Some(kind) = kind {
            g.handoff =
                process::take_startup_handle_of_type(obj::CHANNEL).map(Channel::from_handle);
            eng.open_gate(kind, &name);
        } else if process::whoami().is_ok_and(|me| me.uid != 0) && !name.is_empty() {
            eng.set_session(Some(&name), env::var("LOCKABLE").is_some());
        }
        g
    }

    pub fn is_greeter(&self) -> bool {
        self.handoff.is_some()
    }

    /// Says on the console which screen is up, when it changes.
    pub fn say(&mut self, eng: &Engine) {
        let now = eng.gate();
        if now != self.said {
            self.said = now;
            println!(
                "compositor: {}",
                match now {
                    Some(GateKind::FirstAccount) => "greeter: first account",
                    Some(GateKind::Login) => "greeter: login",
                    Some(GateKind::Lock) => "locked",
                    None => "unlocked",
                }
            );
        }
    }

    pub fn check(&mut self, eng: &mut Engine, name: String, password: Password) {
        let request = Request::Check {
            name: &name,
            password: password.bytes(),
        };
        match authd::send(authd::SERVICE, &request) {
            Ok(c) => {
                self.pending = Some(Pending::new(name, password, Waiting::Reply(c)));
            }
            Err(e) => {
                println!("compositor: cannot ask authd: {e}");
                eng.gate_answer(CANNOT_CHECK);
            }
        }
    }

    /// The first account: the account, then its password.
    pub fn create(&mut self, eng: &mut Engine, name: String, password: Password) {
        if !self.is_greeter() {
            return;
        }
        if !name_ok(&name) {
            eng.gate_answer(GateAnswer::Failed(
                "Name: small letters, digits, - and _, a letter first.",
            ));
            return;
        }
        if !(PASSWORD_MIN..=PASSWORD_MAX).contains(&password.bytes().len()) {
            eng.gate_answer(GateAnswer::Failed("Use at least 6 characters."));
            return;
        }
        // Left without a password by a power cut: only the password is missing.
        match authd::accounts(authd::DIR) {
            Ok(a) if a.user(&name).is_some() => self.set_password(eng, name, password),
            Ok(_) => match Command::new("/bin/useradd")
                .args(["-a", name.as_str()])
                .spawn()
            {
                Ok(p) => {
                    self.pending = Some(Pending::new(name, password, Waiting::Account(p)));
                }
                Err(e) => {
                    println!("compositor: cannot run useradd: {e}");
                    eng.gate_answer(CANNOT_CREATE);
                }
            },
            Err(e) => {
                println!("compositor: {e}");
                eng.gate_answer(CANNOT_CREATE);
            }
        }
    }

    fn set_password(&mut self, eng: &mut Engine, name: String, password: Password) {
        let request = Request::SetPassword {
            name: &name,
            old: b"",
            new: password.bytes(),
        };
        match authd::send(authd::SERVICE, &request) {
            Ok(c) => {
                self.pending = Some(Pending::new(name, password, Waiting::Reply(c)));
            }
            Err(e) => {
                println!("compositor: cannot ask authd: {e}");
                eng.gate_answer(CANNOT_CHECK);
            }
        }
    }

    /// What to wait on, and for which signals.
    pub fn waiting(&self) -> Option<(&Handle, u32)> {
        match &self.pending.as_ref()?.on {
            Waiting::Account(p) => Some((p.as_handle(), signals::TERMINATED)),
            Waiting::Reply(c) => Some((c.as_handle(), signals::READABLE | signals::PEER_CLOSED)),
        }
    }

    /// When the wait is given up (uptime in ns).
    pub fn deadline(&self) -> Option<u64> {
        self.pending.as_ref().map(|p| p.until.as_nanos())
    }

    /// Gives up a wait that lasted too long at `now` (uptime in ns): an answer that comes later
    /// opens nothing.
    pub fn give_up(&mut self, eng: &mut Engine, now: u64) {
        let Some(p) = self.pending.take_if(|p| p.until.as_nanos() <= now) else {
            return;
        };
        println!("compositor: no answer about the password, gave up");
        eng.gate_answer(match p.on {
            Waiting::Account(_) => CANNOT_CREATE,
            Waiting::Reply(_) => CANNOT_CHECK,
        });
    }

    /// The wait is over. `true`: somebody is in and init was told, so the greeter ends.
    pub fn ready(&mut self, eng: &mut Engine) -> bool {
        let Some(Pending {
            name,
            password,
            on,
            until,
        }) = self.pending.take()
        else {
            return false;
        };
        match on {
            Waiting::Account(p) => {
                match p.try_wait() {
                    Ok(Some(0)) => self.set_password(eng, name, password),
                    Ok(None) => {
                        self.pending = Some(Pending {
                            name,
                            password,
                            on: Waiting::Account(p),
                            until,
                        });
                    }
                    r => {
                        println!("compositor: useradd failed ({r:?})");
                        eng.gate_answer(CANNOT_CREATE);
                    }
                }
                false
            }
            Waiting::Reply(c) => {
                let answer = match authd::receive(&c) {
                    Ok(Reply::Done | Reply::Changed) => GateAnswer::Accepted,
                    Ok(Reply::Denied) => GateAnswer::Denied,
                    Ok(Reply::Wait(s)) => GateAnswer::Wait(s),
                    Ok(Reply::Forbidden | Reply::Unfit) | Err(_) => CANNOT_CHECK,
                };
                if answer != GateAnswer::Accepted {
                    println!("compositor: password refused ({answer:?})");
                }
                eng.gate_answer(answer);
                answer == GateAnswer::Accepted && self.hand_over(&name)
            }
        }
    }

    /// Tells init who is in. `false` on a lock, which only had to open.
    fn hand_over(&mut self, name: &str) -> bool {
        let Some(init) = &self.handoff else {
            return false;
        };
        if let Err(e) = init.write(name.as_bytes(), &mut Vec::new()) {
            println!("compositor: cannot tell init who signed in: {e}");
        }
        true
    }
}
