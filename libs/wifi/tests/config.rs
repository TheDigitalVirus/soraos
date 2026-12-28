//! Which network to join.

use sora_wifi::config::parse;

#[test]
fn the_file_and_the_boot_arguments_name_the_network() {
    let c = parse("# home\nssid = My Home\nkey=secret pass\n", "").unwrap();
    assert_eq!(c.ssid, b"My Home");
    assert_eq!(c.key.as_deref(), Some(&b"secret pass"[..]));
    let c = parse("", "quiet wifi.ssid=My%20Home wifi.key=a%25b%2 x=1").unwrap();
    assert_eq!(c.ssid, b"My Home");
    assert_eq!(c.key.as_deref(), Some(&b"a%b%2"[..]));
    // Another network from the command line does not take the file's passphrase.
    let c = parse("ssid = a\nkey = 12345678\n", "wifi.ssid=b").unwrap();
    assert!(c.ssid == b"b" && c.key.is_none());
    assert!(parse("ssid = a\n", "").unwrap().key.is_none());
    for bad in ["", "key = 12345678\n", "ssid =\n", "ssid = 012345678901234567890123456789012\n"] {
        assert!(parse(bad, "").is_none(), "{bad:?}");
    }
    let long = format!("ssid = a\nkey = {}\n", "x".repeat(65));
    assert!(parse(&long, "").is_none());
}
