# Linux Edition

## `linux/sorad` (L0 ✅)
Runtime de apps sobre Linux (funciona em qualquer distro, modo desenvolvimento).
- wasmtime 51 com component model, `consume_fuel` (padrão 1e9).
- `bindgen!` sobre `wit/sora-app`, imports `trappable` (capability negada = trap).
- `Runtime::run_bytes(manifest, wasm)` / `run_path(dir|wasm)`.
- CLI: `sorad run <dir-do-app | arquivo.wasm> [--fuel N] [--frames DIR] [-- args...]`.
- storage (A3a, ADR-014): `src/storage_host.rs` — imagens de `--disk`
  (`Runtime::disks`), abertas só para leitura.
- read-key/ANSI (A2c, ADR-013): `crossterm` (modo cru só durante `read-key`;
  no Windows liga o VT no início do `sorad`); `Runtime::term_keys` para testes.
- proc (A2b, ADR-012): `src/proc_host.rs` — o filho roda numa `Store` nova dentro
  da chamada do pai (`run_inner`), herdando entrada/saída do terminal; apps em
  `Runtime::apps_dirs` (`$SORA_APPS`).
- term/fs (A2a, ADR-011): `src/term_fs.rs` — stdout/stdin e `DiskFs` na pasta
  pessoal (`--home DIR`, `$SORA_HOME`, padrão `~/.local/share/soraos/home`; Windows: `%LOCALAPPDATA%\soraos\home`).
- WASI (A1c, ADR-010): subconjunto plano implementado à mão em `src/wasi_host.rs`
  (sem `wasmtime-wasi`); `exit` vira trap `AppExit` convertido em resultado.
  Códigos de saída: 0 ok, 1 app retornou erro, 2 uso, 3 erro de host/trap.
- wasmtime usa seu próprio tipo de erro: feature `anyhow` habilitada e
  conversão explícita (`map_err(anyhow::Error::from)`) antes de `.context()`.

## Próximas fases
| Fase | Entrega |
|---|---|
| L1 | compositor Rust (Smithay) com Vulkan, servindo `sora:gfx`/`sora:input` |
| L2 | imagem própria: kernel Linux + initramfs + rootfs RO, boot direto no `sorad` |
| L3 | atualizações A/B assinadas (ed25519) + dm-verity |
| L4 | `wasi:webgpu` via wgpu/Vulkan; testes em hardware real |
| L5 | (opcional) Flatpak/contêiner para apps Linux, fora da plataforma oficial |
