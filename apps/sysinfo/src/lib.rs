//! Mostra o que o subconjunto WASI da ABI (A1c) entrega ao app: argumentos,
//! ambiente, relógios e aleatório. Roda igual nas duas edições:
//! `cargo xtask run-app sysinfo -- um dois`.

use sora_sdk::{App, env, log, random, time};

struct SysInfo;

/// Data civil (UTC) a partir de segundos Unix (`civil_from_days`, H. Hinnant).
fn civil(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    let (h, mi, s) = ((rem / 3600) as u32, (rem / 60 % 60) as u32, (rem % 60) as u32);
    (y, m, d, h, mi, s)
}

impl App for SysInfo {
    fn run() -> Result<(), String> {
        log::info(&format!("argumentos: {:?}", env::args()));
        log::info(&format!(
            "edição: {}",
            env::edition().unwrap_or_else(|| "?".into())
        ));

        let (secs, _) = time::wall();
        let (y, mo, d, h, mi, s) = civil(secs);
        log::info(&format!(
            "agora (UTC): {y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}"
        ));

        // Mede um laço curto com o relógio monotônico.
        let t0 = time::monotonic_ns();
        let mut acc = 0u64;
        for i in 0..100_000u64 {
            acc = acc.wrapping_mul(31).wrapping_add(i);
        }
        let dt = time::monotonic_ns() - t0;
        log::info(&format!(
            "laço de 100k iterações: {} µs (resolução {} ns, acc {acc:x})",
            dt / 1000,
            time::resolution_ns()
        ));

        let id: String = random::bytes(8).iter().map(|b| format!("{b:02x}")).collect();
        log::info(&format!("id aleatório: {id}"));
        Ok(())
    }
}

sora_sdk::export_app!(SysInfo);
