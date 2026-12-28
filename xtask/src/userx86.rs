//! The x86_64 userspace (ADR-047): the target `x86_64-unknown-sora`, which is
//! `x86_64-unknown-none` with hardware floating point, and the pinned nightly that builds it.
//! Nothing else of SORAOS uses nightly.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The pinned toolchain; `SORA_NIGHTLY` overrides it.
const NIGHTLY: &str = "nightly-2026-12-01";
pub const TARGET: &str = "x86_64-unknown-sora";

fn toolchain() -> String {
    std::env::var("SORA_NIGHTLY").unwrap_or_else(|_| NIGHTLY.into())
}

/// `rustup run <nightly> <tool>`, free of what the outer `cargo xtask` set.
fn nightly(tool: &str) -> Command {
    let mut c = Command::new("rustup");
    c.args(["run", &toolchain(), tool]);
    for var in ["CARGO", "RUSTC", "RUSTDOC", "RUSTUP_TOOLCHAIN"] {
        c.env_remove(var);
    }
    c
}

/// The output of a `rustc` query on the nightly, which must be installed with `rust-src`
/// (`build-std` compiles `core` and `alloc` from it).
fn rustc(args: &[&str]) -> Result<String, String> {
    let tc = toolchain();
    let install = format!(
        "the x86_64 userspace needs it: `rustup toolchain install {tc} --profile minimal \
         --component rust-src`"
    );
    let out = nightly("rustc")
        .args(args)
        .output()
        .map_err(|e| format!("rustup: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "rustc of {tc} failed: {}\n{install}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The target: what `x86_64-unknown-none` is in this toolchain, with SSE2 instead of the
/// soft-float ABI, for user space (no kernel code model, red zone allowed) and linked at a
/// fixed address. Derived rather than checked in, so the format follows the toolchain.
fn target_spec(base: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut features = false;
    for line in base.lines() {
        // Top-level keys only: two spaces of indentation.
        let key = line
            .strip_prefix("  \"")
            .and_then(|r| r.split('"').next())
            .unwrap_or("");
        match key {
            "features" => {
                out.push_str("  \"features\": \"+sse,+sse2\",\n");
                out.push_str("  \"relocation-model\": \"static\",\n");
                features = true;
            }
            "rustc-abi"
            | "code-model"
            | "disable-redzone"
            | "position-independent-executables"
            | "static-position-independent-executables" => {}
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    if !features {
        return Err("no `features` in the target spec of x86_64-unknown-none".into());
    }
    Ok(out)
}

/// Builds `packages` for the x86_64 userspace; returns their stripped executables, in order.
pub fn build(root: &Path, packages: &[&str], release: bool) -> Result<Vec<PathBuf>, String> {
    let sysroot = rustc(&["--print", "sysroot"])?;
    let library = Path::new(sysroot.trim()).join("lib/rustlib/src/rust/library/Cargo.toml");
    if !library.exists() {
        return Err(format!(
            "no rust-src: `rustup component add rust-src --toolchain {}`",
            toolchain()
        ));
    }
    let base = rustc(&[
        "-Zunstable-options",
        "--print",
        "target-spec-json",
        "--target",
        "x86_64-unknown-none",
    ])?;
    let spec = target_spec(&base)?;
    let dir = root.join("target/user-x86");
    let spec_path = dir.join(format!("{TARGET}.json"));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // Unchanged, it is left alone: a rewrite would rebuild everything.
    if std::fs::read_to_string(&spec_path).ok().as_ref() != Some(&spec) {
        std::fs::write(&spec_path, &spec).map_err(|e| format!("{}: {e}", spec_path.display()))?;
    }
    let mut c = nightly("cargo");
    c.current_dir(root)
        // No libc: `compiler_builtins` provides `memcpy` and the rest.
        .args(["build", "-Zbuild-std=core,alloc", "-Zjson-target-spec"])
        .arg("-Zbuild-std-features=compiler-builtins-mem")
        .arg("--target")
        .arg(&spec_path)
        .arg("--target-dir")
        .arg(&dir);
    for package in packages {
        c.args(["-p", package]);
    }
    if release {
        c.arg("--release");
    }
    let st = c.status().map_err(|e| format!("cargo: {e}"))?;
    if !st.success() {
        return Err(format!("userland build for {TARGET} failed"));
    }
    let bin = dir
        .join(TARGET)
        .join(if release { "release" } else { "debug" });
    packages
        .iter()
        .map(|package| {
            let elf = std::fs::read(bin.join(package)).map_err(|e| format!("{package}: {e}"))?;
            let stripped =
                crate::userland::strip_elf(&elf).map_err(|e| format!("{package}: {e}"))?;
            let out = bin.join(format!("{package}.stripped"));
            std::fs::write(&out, &stripped).map_err(|e| format!("{}: {e}", out.display()))?;
            Ok(out)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::target_spec;

    #[test]
    fn the_spec_turns_soft_float_into_sse2() {
        let base = "{\n  \"arch\": \"x86_64\",\n  \"code-model\": \"kernel\",\n  \
                    \"features\": \"-sse,+soft-float\",\n  \"rustc-abi\": \"softfloat\",\n  \
                    \"target-pointer-width\": 64\n}";
        assert_eq!(
            target_spec(base).unwrap(),
            "{\n  \"arch\": \"x86_64\",\n  \"features\": \"+sse,+sse2\",\n  \
             \"relocation-model\": \"static\",\n  \"target-pointer-width\": 64\n}\n"
        );
        assert!(target_spec("{\n}").is_err());
    }
}
