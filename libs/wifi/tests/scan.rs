use sora_wifi::frame::Bss;
use sora_wifi::rsn::Security;
use sora_wifi::scan::{List, MAX_NETWORKS};

fn bss(ssid: &[u8], channel: u8, security: Security) -> Bss {
    Bss {
        bssid: [2, 0, 0, 0, 0, channel],
        ssid: ssid.to_vec(),
        channel,
        capability: 0,
        rates: Vec::new(),
        security,
        rsn: Vec::new(),
    }
}

#[test]
fn one_entry_per_name_and_protection_the_strongest_first() {
    let mut list = List::new();
    list.add(&bss(b"casa", 1, Security::Wpa2), 1, -70);
    list.add(&bss(b"casa", 6, Security::Wpa2), 6, -40);
    list.add(&bss(b"casa", 11, Security::Wpa2), 11, -60);
    list.add(&bss(b"casa", 3, Security::Open), 3, -80);
    // A beacon that does not say its channel was heard where the radio listened.
    list.add(&bss(b"vizinho", 0, Security::Wpa3), 9, -55);
    // Hidden names say nothing.
    list.add(&bss(b"", 1, Security::Wpa2), 1, -20);
    list.add(&bss(&[0; 8], 1, Security::Wpa2), 1, -20);
    let got: Vec<_> = list
        .finish()
        .into_iter()
        .map(|n| (n.ssid, n.channel, n.signal))
        .collect();
    assert_eq!(
        got,
        [
            (b"casa".to_vec(), 6, -40),
            (b"vizinho".to_vec(), 9, -55),
            (b"casa".to_vec(), 3, -80),
        ]
    );
}

#[test]
fn a_full_list_keeps_the_strongest() {
    let mut list = List::new();
    for i in 0..MAX_NETWORKS + 10 {
        let name = format!("n{i}");
        list.add(&bss(name.as_bytes(), 1, Security::Open), 1, -90 + i as i8);
    }
    let got = list.finish();
    assert_eq!(got.len(), MAX_NETWORKS);
    assert_eq!(got[MAX_NETWORKS - 1].signal, -80);
}
