//! `vibefs` — create, inspect and modify sora-fs disk images on the host.
//! Run `cargo run -p sora-fs --features std --example vibefs -- help`.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(sora_fs::host::cli(&args));
}
