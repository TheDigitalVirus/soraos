# ADR-048 — Camada `arch` e descrição de plataforma (`Platform`)

**Estado:** proposto (a implementar na P1)

## Decisão proposta
- `kernel/src/arch/mod.rs` deixa de ser `pub use aarch64::*` e passa a declarar um contrato: boot e mapa de memória, MMU (4 KiB, W^X, ASID/PCID), troca de contexto e estado FP/vetorial, exceção e syscall, controlador de interrupções, timer de um disparo, CPUs secundárias, recursos de CPU, console de emergência, desligar e reiniciar.
- O núcleo não lê DTB nem ACPI. Uma estrutura `Platform` (memória, CPUs, controlador de interrupções, ECAM do PCI, framebuffer, linha de comando, dispositivos MMIO) é produzida por `sora-fdt` no arm64 e por `sora-acpi` (novo) mais o mapa de memória UEFI no x86_64, a partir de um `BootInfo` próprio e versionado.
- Seis arquivos fora de `arch/aarch64/` citam arquitetura hoje (`proc/usercopy.rs`, `drivers/fw_cfg.rs`, `sync/irqwatch.rs`, `console/pl011.rs`, `mm/mmio.rs`, `arch/mod.rs`) e passam a usar o contrato.
- Syscalls: números e estruturas únicos em `sora-abi`; só a convenção de registradores muda (arm64 `svc #0`; x86_64 `syscall`/`sysret`).

## Andamento (17/12/2026)
- **P1.1 feito:** crate `libs/platform` (`sora-platform`), puro, `no_std`, sem alocador, com capacidades fixas, testado no host (`cargo test -p sora-platform`). Define `Platform` (RAM, reservas, CPUs, janelas ECAM do PCI, initrd, linha de comando) e `from_fdt`. Ainda **não** é usado pelo kernel.
- **Próximos passos:** (P1.2) o kernel constrói o `Platform` no boot (`kernel/src/platform.rs`) e o consome em `mm`, `smp`, `bootargs` e `fs/initrd` (**feitos**) e em `drivers/pci/host` (**pendente**: precisa do desenho de roteamento de interrupções e MSI, junto com a P1.3) no lugar de `dtb::get()`; (P1.3) controlador de interrupções e dispositivos MMIO entram no `Platform`; (P1.4) contrato `arch` em `arch/mod.rs`; (P1.5) `BOOTX64.EFI` próprio: **P1.5a feita** (`boot/x86_64` + `libs/boot` + `cargo xtask boot-x86`, gate `BOOT x86_64`: mapa de memória, GOP, RSDP, `ExitBootServices`, saída em COM1); **P1.5b feita**: o loader lê `\sora\kernel` (ELF estático em 16 MiB, `kernel-x64`, alvo `x86_64-unknown-none`), entrega um `BootInfo` versionado (`libs/boot::info`: mapa de memória classificado, framebuffer, RSDP) em `rdi`, e o kernel o valida e imprime `kernel: ok` na COM1. P1.5c: o kernel converte o `BootInfo` em `Platform` e o gate entra no `cargo xtask test`.
