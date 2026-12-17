# ADR-048 — Camada `arch` e descrição de plataforma (`Platform`)

**Estado:** proposto (a implementar na P1)

## Decisão proposta
- `kernel/src/arch/mod.rs` deixa de ser `pub use aarch64::*` e passa a declarar um contrato: boot e mapa de memória, MMU (4 KiB, W^X, ASID/PCID), troca de contexto e estado FP/vetorial, exceção e syscall, controlador de interrupções, timer de um disparo, CPUs secundárias, recursos de CPU, console de emergência, desligar e reiniciar.
- O núcleo não lê DTB nem ACPI. Uma estrutura `Platform` (memória, CPUs, controlador de interrupções, ECAM do PCI, framebuffer, linha de comando, dispositivos MMIO) é produzida por `sora-fdt` no arm64 e por `sora-acpi` (novo) mais o mapa de memória UEFI no x86_64, a partir de um `BootInfo` próprio e versionado.
- Seis arquivos fora de `arch/aarch64/` citam arquitetura hoje (`proc/usercopy.rs`, `drivers/fw_cfg.rs`, `sync/irqwatch.rs`, `console/pl011.rs`, `mm/mmio.rs`, `arch/mod.rs`) e passam a usar o contrato.
- Syscalls: números e estruturas únicos em `sora-abi`; só a convenção de registradores muda (arm64 `svc #0`; x86_64 `syscall`/`sysret`).
