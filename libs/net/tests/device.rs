//! The interface moving from one network card to another.

mod common;

use common::*;
use sora_net::wire::eth;
use sora_net::*;

/// The source addresses of the frames put on the wire since the last call.
fn sources(n: &mut Net) -> Vec<MacAddr> {
    n.foreign
        .drain(..)
        .filter_map(|f| eth::parse(&f).map(|e| e.src))
        .collect()
}

#[test]
fn a_dhcp_lease_does_not_move_with_the_card() {
    let mut n = Net::new(1, 7);
    let now = n.now;
    n.s(0).start_dhcp(now);
    n.stop_on_foreign = true;
    n.run_until(S, |n| !n.foreign.is_empty());
    assert!(sources(&mut n).iter().all(|&m| m == mac(1)));

    let now = n.now;
    n.s(0).set_device(mac(9), 1400, true, now);
    let i = n.s(0).info();
    assert_eq!(
        (i.mac, i.mtu, i.addr, i.gateway),
        (mac(9), 1400, None, None)
    );
    n.run_until(S, |n| !n.foreign.is_empty());
    let from = sources(&mut n);
    assert!(
        !from.is_empty() && from.iter().all(|&m| m == mac(9)),
        "{from:?}"
    );
}

#[test]
fn a_static_configuration_moves_with_the_interface() {
    let mut n = Net::new(1, 8);
    let gateway = ip(254);
    n.s(0)
        .configure_static(Some((ip(1), 24)), Some(gateway), &[])
        .unwrap();
    let now = n.now;
    n.s(0).set_device(mac(9), 1500, false, now);
    let i = n.s(0).info();
    assert_eq!(
        (i.addr, i.gateway, i.link_up),
        (Some((ip(1), 24)), Some(gateway), false)
    );
    assert!(i.dhcp.is_none());
}
