use sora_users::Uid;
use sora_users::accounts::{Accounts, Shadow};
use sora_users::auth::{Gate, Reply, Request};
use sora_users::password::{Block, Params, PasswordHash};

const SEC: u64 = 1_000_000_000;

fn cheap() -> Params {
    Params::new(8, 1, 1).unwrap()
}

fn machine() -> (Accounts, Shadow, Uid, Uid) {
    let mut accounts = Accounts::new();
    let ana = accounts.add("ana", "Ana", false).unwrap();
    let bia = accounts.add("bia", "Bia", false).unwrap();
    let mut shadow = Shadow::default();
    let mut memory = vec![Block::ZERO; cheap().blocks()];
    for name in ["ana", "bia"] {
        let password = format!("{name}-password");
        let hash = PasswordHash::new(password.as_bytes(), cheap(), [7; 16], &mut memory).unwrap();
        shadow.set(name, hash);
    }
    (accounts, shadow, ana, bia)
}

struct World {
    accounts: Accounts,
    shadow: Shadow,
    gate: Gate,
    memory: Vec<Block>,
}

impl World {
    fn new() -> (World, Uid, Uid) {
        let (accounts, shadow, ana, bia) = machine();
        let gate = Gate::new(cheap());
        let memory = vec![Block::ZERO; cheap().blocks()];
        let world = World {
            accounts,
            shadow,
            gate,
            memory,
        };
        (world, ana, bia)
    }

    fn ask(&mut self, caller: Uid, request: Request, now: u64) -> Reply {
        self.gate.handle(
            caller,
            request,
            now,
            [9; 16],
            &self.accounts,
            &mut self.shadow,
            &mut self.memory,
        )
    }
}

fn check(name: &'static str, password: &'static str) -> Request<'static> {
    Request::Check {
        name,
        password: password.as_bytes(),
    }
}

fn set(name: &'static str, old: &'static str, new: &'static str) -> Request<'static> {
    Request::SetPassword {
        name,
        old: old.as_bytes(),
        new: new.as_bytes(),
    }
}

#[test]
fn a_wrong_password_and_a_wrong_name_get_the_same_answer() {
    let (mut w, _, _) = World::new();
    assert_eq!(
        w.ask(Uid::ROOT, check("ana", "ana-password"), 0),
        Reply::Done
    );
    assert_eq!(w.ask(Uid::ROOT, check("ana", "nope"), 0), Reply::Denied);
    assert_eq!(w.ask(Uid::ROOT, check("zed", "nope"), 0), Reply::Denied);
}

#[test]
fn the_wait_doubles_up_to_thirty_seconds_and_holds_only_that_name() {
    let (mut w, ana, bia) = World::new();
    let mut now = 0;
    for wait in [1, 2, 4, 8, 16, 30, 30] {
        assert_eq!(w.ask(ana, check("ana", "nope"), now), Reply::Denied);
        // Even the right one has to wait.
        let early = w.ask(ana, check("ana", "ana-password"), now + wait * SEC - 1);
        assert_eq!(early, Reply::Wait(1));
        assert_eq!(w.ask(bia, check("bia", "bia-password"), now), Reply::Done);
        now += wait * SEC;
    }
    assert_eq!(w.ask(ana, check("ana", "ana-password"), now), Reply::Done);
    // A right answer starts over.
    assert_eq!(w.ask(ana, check("ana", "nope"), now), Reply::Denied);
    assert_eq!(
        w.ask(ana, check("ana", "ana-password"), now + SEC),
        Reply::Done
    );
}

#[test]
fn a_name_that_does_not_exist_waits_like_one_that_does() {
    let (mut w, ana, _) = World::new();
    assert_eq!(w.ask(ana, check("zed", "nope"), 0), Reply::Denied);
    assert_eq!(w.ask(ana, check("zed", "nope"), 0), Reply::Wait(1));
}

#[test]
fn a_person_changes_only_their_own_password_and_with_the_old_one() {
    let (mut w, ana, _) = World::new();
    assert_eq!(
        w.ask(ana, set("bia", "bia-password", "stolen1"), 0),
        Reply::Forbidden
    );
    assert_eq!(
        w.ask(ana, set("ana", "nope", "new-password"), 0),
        Reply::Denied
    );
    assert_eq!(
        w.ask(ana, set("ana", "ana-password", "new-password"), SEC),
        Reply::Changed
    );
    assert_eq!(w.ask(ana, check("ana", "ana-password"), SEC), Reply::Denied);
    assert_eq!(
        w.ask(ana, check("ana", "new-password"), 2 * SEC),
        Reply::Done
    );
}

#[test]
fn root_sets_any_password_without_the_old_one() {
    let (mut w, ana, _) = World::new();
    assert_eq!(
        w.ask(Uid::ROOT, set("ana", "", "given-by-root"), 0),
        Reply::Changed
    );
    assert_eq!(w.ask(ana, check("ana", "given-by-root"), 0), Reply::Done);
    assert_eq!(
        w.ask(Uid::ROOT, set("zed", "", "anything1"), 0),
        Reply::Denied
    );
}

#[test]
fn a_new_password_too_short_or_too_long_is_refused() {
    let (mut w, ana, _) = World::new();
    let long = [b'a'; 129];
    for new in [&b""[..], b"abc", &long] {
        let request = Request::SetPassword {
            name: "ana",
            old: b"ana-password",
            new,
        };
        assert_eq!(w.ask(ana, request, 0), Reply::Unfit);
    }
    assert_eq!(w.ask(ana, check("ana", "ana-password"), 0), Reply::Done);
}

#[test]
fn guessing_many_names_does_not_forget_a_wait_that_is_running() {
    let (mut w, ana, _) = World::new();
    assert_eq!(w.ask(ana, check("ana", "nope"), 0), Reply::Denied);
    for i in 0..1000 {
        let name = format!("guess{i}");
        let request = Request::Check {
            name: &name,
            password: b"nope",
        };
        w.ask(ana, request, 0);
    }
    assert_eq!(w.ask(ana, check("ana", "ana-password"), 0), Reply::Wait(1));
}

#[test]
fn a_request_travels_and_nothing_else_is_read() {
    let mut buf = [0; 600];
    for request in [check("ana", "secret"), set("ana", "old", "new-one")] {
        let n = request.encode(&mut buf).unwrap();
        assert_eq!(Request::decode(&buf[..n]), Some(request.clone()));
        assert_eq!(Request::decode(&buf[..n - 1]), None);
        assert_eq!(Request::decode(&buf[..n + 1]), None);
    }
    for reply in [
        Reply::Done,
        Reply::Denied,
        Reply::Wait(30),
        Reply::Changed,
        Reply::Forbidden,
    ] {
        assert_eq!(Reply::decode(&reply.encode()), Some(reply));
    }
    assert_eq!(Reply::decode(&[99, 0, 0, 0, 0]), None);
}
