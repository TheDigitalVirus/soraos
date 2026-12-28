//! The network: the panel's item, what it opens, and nothing of it on a machine without a
//! network device.

#![allow(dead_code)]

#[path = "common/raw.rs"]
mod raw;

use raw::Raw;
use sora_wm::keymap::evdev::*;
use sora_wm::*;

/// The panel's item at 100 % on a machine without sound.
const ITEM: (i32, i32) = (1280 - 8 - 6 - 38 - 88 - 44 - 38 + 17, 800 - 8 - 24);

fn network(name: &str, secured: bool, signal: i8) -> WifiNetwork {
    WifiNetwork {
        name: name.into(),
        secured,
        signal,
        connected: false,
    }
}

fn status(networks: Vec<WifiNetwork>) -> NetworkStatus {
    NetworkStatus {
        cable: Cable::Up([10, 0, 2, 15]),
        wifi: Wifi {
            present: true,
            failed: false,
            scanning: false,
            connected: false,
            address: None,
            networks,
        },
    }
}

fn desktop(s: NetworkStatus) -> Raw {
    let mut r = Raw::new();
    r.eng.set_network(s);
    r.wait(300);
    r.actions.clear();
    r
}

fn asked(r: &mut Raw) -> Vec<HostAction> {
    std::mem::take(&mut r.actions)
}

/// Where the popup is: what changed on the screen since `before`, above the panel.
fn changed(before: &[u32], after: &[u32]) -> Option<(i32, i32, i32, i32)> {
    let mut found: Option<(i32, i32, i32, i32)> = None;
    for (i, (a, b)) in before.iter().zip(after).enumerate() {
        let (x, y) = ((i % 1280) as i32, (i / 1280) as i32);
        if a != b && y < 800 - 8 - 52 {
            let f = found.get_or_insert((x, y, x, y));
            *f = (f.0.min(x), f.1.min(y), f.2.max(x), f.3.max(y));
        }
    }
    found
}

#[test]
fn without_a_device_there_is_none_of_it() {
    let mut r = Raw::new();
    r.wait(300);
    let before = r.fb.pixels().to_vec();
    r.eng.set_network(NetworkStatus::default());
    r.click(ITEM.0, ITEM.1);
    r.wait(300);
    assert!(!r.eng.network_open());
    assert!(asked(&mut r).is_empty());
    assert_eq!(changed(&before, r.fb.pixels()), None);
}

#[test]
fn opening_searches_and_the_rows_act() {
    let mut r = desktop(status(vec![
        network("casa", true, -40),
        network("vizinho", true, -70),
        network("cafe", false, -85),
    ]));
    let before = r.fb.pixels().to_vec();
    r.click(ITEM.0, ITEM.1);
    r.wait(300);
    assert!(r.eng.network_open());
    assert_eq!(asked(&mut r), [HostAction::ScanWifi]);
    let (left, _, right, bottom) = changed(&before, r.fb.pixels()).expect("a popup");
    assert!(left < ITEM.0 && right > ITEM.0);
    // The last two rows: search again, then the settings. The popup's shadow reaches past
    // its edge, so take the rows from the panel up.
    let middle = (left + right) / 2;
    let settings = 800 - 8 - 24 - 19 - 10 - 6 - 18;
    assert!(bottom >= settings);
    r.click(middle, settings - 36);
    assert_eq!(asked(&mut r), [HostAction::ScanWifi]);
    assert!(r.eng.network_open());
    r.click(middle, settings);
    assert_eq!(asked(&mut r), [HostAction::NetworkSettings]);
    assert!(!r.eng.network_open());
}

#[test]
fn it_closes_as_menus_do() {
    let mut r = desktop(status(vec![network("casa", true, -40)]));
    let open = |r: &mut Raw| {
        r.click(ITEM.0, ITEM.1);
        assert!(r.eng.network_open());
    };
    open(&mut r);
    r.click(ITEM.0, ITEM.1);
    assert!(!r.eng.network_open());
    open(&mut r);
    r.tap(KEY_ESC);
    assert!(!r.eng.network_open());
    open(&mut r);
    r.click(100, 100);
    assert!(!r.eng.network_open());
    open(&mut r);
    // The launcher takes its place.
    r.click(8 + 6 + 20, ITEM.1);
    assert!(!r.eng.network_open());
}

#[test]
fn a_search_under_way_is_not_asked_for_twice() {
    let mut s = status(Vec::new());
    s.wifi.scanning = true;
    let mut r = desktop(s);
    r.click(ITEM.0, ITEM.1);
    assert!(r.eng.network_open());
    assert!(asked(&mut r).is_empty());
    // What the search heard shows without closing.
    r.wait(300);
    let before = r.fb.pixels().to_vec();
    r.eng.set_network(status(vec![network("casa", true, -40)]));
    r.wait(300);
    assert!(r.eng.network_open());
    assert!(changed(&before, r.fb.pixels()).is_some());
}

#[test]
fn many_networks_and_any_names_on_a_small_scaled_screen() {
    let names = (0..32)
        .map(|i| {
            network(
                &format!("\u{202e}rede\n{i}\0 {}", "x".repeat(200)),
                true,
                -40,
            )
        })
        .collect();
    let mut r = Raw::with(Config {
        screen: sora_gfx::Size::new(1280, 800),
        scale: 200,
        ..Config::default()
    });
    r.eng.set_network(status(names));
    r.wait(300);
    // The item, wherever the scale put it: from the right along the panel.
    let found = (0..1280).rev().step_by(8).find(|&x| {
        r.click(x, 800 - 40);
        r.wait(300);
        let open = r.eng.network_open();
        if !open {
            r.tap(KEY_ESC);
            r.wait(300);
        }
        open
    });
    assert!(found.is_some());
    // The popup fits above the panel: draw it once more in full.
    r.eng.set_network(status(Vec::new()));
    r.wait(300);
}
