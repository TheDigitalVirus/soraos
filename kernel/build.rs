// Hands the linker script to rust-lld. Only the kernel binary is linked with it.
fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").expect("CARGO_CFG_TARGET_ARCH");
    let script = match arch.as_str() {
        "aarch64" => "linker.ld",
        // Links, but does not boot yet.
        _ => "linker-x86_64.ld",
    };
    println!("cargo:rustc-link-arg-bins=-T{dir}/{script}");
    println!("cargo:rustc-link-arg-bins=--no-dynamic-linker");
    if arch != "aarch64" {
        println!("cargo:rustc-link-arg-bins=--entry=0");
    }
    println!("cargo:rerun-if-changed={script}");
    println!("cargo:rerun-if-changed=build.rs");
}
