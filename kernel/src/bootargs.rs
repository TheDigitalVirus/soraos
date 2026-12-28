//! Kernel command line (from the platform; on aarch64 `/chosen/bootargs`, set with QEMU
//! `-append`).
//! Whitespace-separated `flag` or `key=value` tokens.

use crate::sync::Once;

static ARGS: Once<&'static str> = Once::new();

pub fn init(args: &'static str) {
    let _ = ARGS.set(args);
}

pub fn get() -> &'static str {
    ARGS.get().copied().unwrap_or("")
}

/// The command line as others may see it: the log, the first process and `INFO_CMDLINE`. A
/// Wi-Fi passphrase given here (`wifi.key=`) is left out.
pub struct Public;

impl core::fmt::Display for Public {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for (i, token) in public().enumerate() {
            let space = if i > 0 { " " } else { "" };
            write!(f, "{space}{token}")?;
        }
        Ok(())
    }
}

/// The tokens of [`Public`].
pub fn public() -> impl Iterator<Item = &'static str> {
    get().split_whitespace().map(hidden)
}

fn hidden(token: &str) -> &str {
    if token.starts_with("wifi.key=") {
        "wifi.key=***"
    } else {
        token
    }
}

#[cfg(feature = "selftest")]
crate::ktest!(
    fn boot_arguments_hide_the_wifi_key() {
        assert_eq!(hidden("wifi.key=segredo"), "wifi.key=***");
        assert_eq!(hidden("wifi.ssid=casa"), "wifi.ssid=casa");
    }
);

/// True if `name` appears as a flag or as the key of `name=value`.
pub fn has(name: &str) -> bool {
    get()
        .split_whitespace()
        .any(|t| t == name || t.split_once('=').is_some_and(|(k, _)| k == name))
}

/// Value of `name=value`.
pub fn value(name: &str) -> Option<&'static str> {
    get().split_whitespace().find_map(|t| {
        t.split_once('=')
            .filter(|(k, _)| *k == name)
            .map(|(_, v)| v)
    })
}
