# Projetos de referência

Ficam fora do repositório (em `Documents\GitHub\rust\`). Todos MIT (KPIO: MIT/Apache).
Regra: **ler e portar à mão**, nunca copiar em bloco; manter crédito no cabeçalho.

| Projeto | Tamanho | Usar para | Não usar para |
|---|---|---|---|
| **MOROS** (`moros`, `moros-trunk`) | ~30 mil linhas | `src/sys/` (gdt, idt, mem, pci, ata, net), smoltcp, `src/usr/` → apps WASM (A2) | — (bootloader 0.9, BIOS-only) |
| **KPIO** (`kernel-performed-illegal-operation`) | ~235 mil | `kernel/src/wasm` (wasmi), `runtime/wasi*`, `plans/PHASE_10..13` (preempção, Ring 3, CoW, IPC), `storage/` FAT32, `interrupts/workqueue.rs` | Vulkan (placeholder), Servo (vazio), JIT próprio |
| **KnoxOS** (`knoxos`) | ~454 mil | ideias: crate `abi/`, gates seriais, "live path", `// SAFETY:` obrigatório | importar código; GUI no kernel; "gates" de ENOSYS |
| **bootloader** (`bootloader/examples/basic`) | — | esqueleto do Core (C0) | — |

## Mapa por fase do Core
| Fase | Onde olhar |
|---|---|
| C2 | KPIO `plans/PHASE_10_PREEMPTIVE_USERSPACE_PLAN.md`, `PHASE_11_KERNEL_HARDENING_PLAN.md`, `kernel/src/scheduler/`, `interrupts/workqueue.rs` |
| C3 | MOROS `src/sys/pci.rs`; crate `virtio-drivers`; KPIO `storage/src/fs/fat32.rs` |
| C4 | KPIO `kernel/src/wasm/` |
| C5 | MOROS `src/sys/net/` (smoltcp) |
| C10 | KnoxOS `kernel/src/arch/smp/` (trampolim AP, per-CPU GS) — só leitura |
