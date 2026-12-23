# ADR-047 — Política de toolchain e crates de terceiros

**Estado:** aceito (17/12/2026)

## Contexto
O vibeOS exige zero crates e Rust estável. O usuário aceita nightly e crates de terceiros caso a caso, para partes grandes e difíceis.

## Decisão
1. Padrão continua sendo zero crates e Rust estável.
2. Um crate só entra com ADR próprio que mostre: reescrever é grande e difícil; o crate é mantido; é `no_std` onde roda no sistema; cabe no orçamento de tamanho e RAM (gates `PERF`); versão fixada.
3. Nightly ou `build-std` só onde um alvo ou crate exigir, com ADR.
4. Avaliados em 17/12:
   - `ovmf-prebuilt`: **aceito**, só no `xtask` (firmware do QEMU x86_64).
   - `bootloader`, `bootloader_api`: **rejeitados**. O SORAOS escreve o próprio `BOOTX64.EFI` (alvo `x86_64-unknown-uefi`, estável). Sem BIOS legado.
   - `smoltcp`: **rejeitado**. Fica `sora-net` (IPv4 própria). Reavaliar se faltar IPv6.
   - `wasmtime`, `rustls`: fora do núcleo; `sora-tls` cobre TLS 1.3.
5. **Userspace x86_64 (23/12/2026): nightly, para ter ponto flutuante em hardware.** Decisão do usuário: não aceitar gráficos bem mais lentos (o `x86_64-unknown-none`, estável, é soft-float).
   - Alvo `x86_64-unknown-sora`: o `xtask` o deriva do `x86_64-unknown-none` do toolchain em uso (SSE e SSE2 ligados, ABI soft-float e modelo de código de kernel fora, red zone permitida, relocação estática), em `target/user-x86/`. Derivado, não versionado como arquivo, para o formato acompanhar o toolchain. Sem AVX: o kernel salva o estado com `fxsave64`.
   - Toolchain fixado em `nightly-2026-12-01` com `rust-src` (`build-std` de `core` e `alloc`); `SORA_NIGHTLY` troca. Só o userspace x86_64 o usa: kernel, loader, `xtask` e userspace arm64 seguem no estável.
   - Efeito: o gate x86_64 do `cargo xtask test` exige o nightly instalado (`rustup toolchain install nightly-2026-12-01 --profile minimal --component rust-src`).
   - Até haver imagem de sistema no x86_64, o único programa é o `probes/fpcheck`, que o `xtask` embute no kernel de autoteste (feature `user-probe`).
