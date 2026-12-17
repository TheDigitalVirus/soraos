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
5. Em aberto para a P2: o userspace x86_64 com ponto flutuante em hardware pode exigir alvo próprio (nightly + `build-std`). O arm64 segue estável.
