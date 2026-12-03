# STATUS — onde o SORAOS está

*Atualize este arquivo ao fim de toda tarefa.* Última atualização: 2026-12-03.

## Fase atual
| Trilha | Fase | Situação |
|---|---|---|
| A — ABI/apps | A0 ✅ | próximo: **A1** (`sora:gfx`, `sora:input`, WASI mínimo) |
| L — Linux Edition | L0 ✅ | próximo: **L1** (compositor Smithay + Vulkan) |
| C — Core | C0–C2 ✅, **C3a implementada, aguardando gates** | próximo: verificar C3a → **C3b** (VFS + FAT32) |

## Verificado
| O quê | Onde | Resultado |
|---|---|---|
| `cargo test -p sora-host-common -p sorad` (11 testes, conformance A0) | nuvem + máquina do usuário | ✅ |
| `cargo xtask run-app hello` | máquina do usuário | ✅ |
| `cargo xtask gates all` — C0 + C1 + C2 (20) | máquina do usuário | ✅ |
| `cargo test -p xtask` (sysimg ida e volta) | nuvem | ✅ |
| Kernel C3a: clippy | nuvem (stable + `RUSTC_BOOTSTRAP`) | ✅ |
| `cargo xtask gates all` — C3a (+7 = 27) | máquina do usuário | ⏳ pendente |

## Gates do Core (`core/gates.txt`)
| Gate | Fase | Status |
|---|---|---|
| `BOOT entry`, `SERIAL hello`, `BOOT phys-offset`, `BOOT memory-map` | C0 | ✅ |
| `FB console`, `GDT load`, `INT breakpoint`, `MM frames`, `MM heap` | C1 | ✅ |
| `ACPI madt`, `APIC init`, `APIC timer`, `KBD ps2` | C1 | ✅ |
| `APIC calibrated`, `SCHED init`, `SCHED sleep` | C2 | ✅ |
| `STACK guard`, `SCHED preempt`, `SCHED reap`, `WQ drain` | C2 | ✅ |
| `PCI enum`, `VIRTIO blk`, `NET virtio`, `INPUT virtio` | C3a | ⏳ |
| `BLK rw`, `FS sysimg mount`, `FS sysimg verify` | C3a | ⏳ |

## Próximos passos
1. Usuário roda `cargo xtask test` (inclui `gates all`); corrigir o que falhar.
2. **C3b:** VFS mínimo (`/sys` → sysimg, `/data` → FAT32) + FAT32 com escrita
   num disco de dados marcado. Referência: KPIO `storage/src/fs/fat32.rs`.
3. Depois: **C4** (wasmi + ABI → `CONF a0`) — a prova da tese das duas edições.
4. **A1 + L1** podem começar em paralelo.

## Problemas conhecidos / dívidas
- virtio em polling (sem IRQ); bounce buffer em todo I/O (uma cópia extra).
- `BLK` é um `Mutex<Vec<_>>`: um I/O longo segura o lock (ok com preempção, mas serializa).
- Escalonador: sem prioridades; quantum = 1 tick (10 ms); só 1 CPU.
- Heap fixo de 16 MiB, sem crescimento.
- Teclado: só fila de scancodes; virtio-input só inicializado (eventos com `sora:input`).
- PS/2 ausente em hardware real faz o gate `KBD ps2` falhar (ok no QEMU).
- Calibração depende do PIT; máquinas sem PIT precisarão de HPET/TSC.
- `sysimg` ainda sem assinatura (C9).
