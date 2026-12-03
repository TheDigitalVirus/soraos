# STATUS — onde o SORAOS está

*Atualize este arquivo ao fim de toda tarefa.* Última atualização: 2026-12-03.

## Fase atual
| Trilha | Fase | Situação |
|---|---|---|
| A — ABI/apps | A0 ✅ | próximo: **A1** (`sora:gfx`, `sora:input`, WASI mínimo) |
| L — Linux Edition | L0 ✅ | próximo: **L1** (compositor Smithay + Vulkan) |
| C — Core | C0 ✅, C1 ✅, **C2 implementada, aguardando gates** | próximo: verificar C2 → **C3** (PCI, virtio, FS) |

## Verificado
| O quê | Onde | Resultado |
|---|---|---|
| `cargo test -p sora-host-common -p sorad` (11 testes, conformance A0) | nuvem + máquina do usuário | ✅ |
| `cargo xtask run-app hello` | máquina do usuário | ✅ |
| `cargo xtask gates all` — gates C0 + C1 (13) | máquina do usuário | ✅ |
| Kernel C2: clippy (tipos/APIs) | nuvem (stable + `RUSTC_BOOTSTRAP`) | ✅ |
| `cargo xtask gates all` — gates C2 (+7 = 20) | máquina do usuário | ⏳ pendente |

## Gates do Core (`core/gates.txt`)
| Gate | Fase | Status |
|---|---|---|
| `BOOT entry`, `SERIAL hello`, `BOOT phys-offset`, `BOOT memory-map` | C0 | ✅ |
| `FB console`, `GDT load`, `INT breakpoint`, `MM frames`, `MM heap` | C1 | ✅ |
| `ACPI madt`, `APIC init`, `APIC timer`, `KBD ps2` | C1 | ✅ |
| `APIC calibrated`, `SCHED init`, `SCHED sleep` | C2 | ⏳ |
| `STACK guard`, `SCHED preempt`, `SCHED reap`, `WQ drain` | C2 | ⏳ |

## Próximos passos
1. Usuário roda `cargo xtask gates all`; corrigir o que falhar.
2. **C3:** PCI (enumeração), crate `virtio-drivers` (blk, net, input, gpu 2D),
   `sysimg` somente leitura + FAT32 gravável, VFS mínimo. Referências em
   `docs/references.md`.
3. **A1 + L1** podem começar em paralelo.

## Problemas conhecidos / dívidas
- Escalonador: sem prioridades; quantum = 1 tick (10 ms); só 1 CPU.
- `map_mmio` assume que remapeamentos da mesma página pedem o mesmo tamanho.
- Heap fixo de 16 MiB, sem crescimento.
- Teclado: só fila de scancodes; sem decodificação/layout (vem com `sora:input`).
- PS/2 ausente em hardware real faz o gate `KBD ps2` falhar (ok no QEMU) —
  tornar condicional ao flag "8042" do FADT quando houver USB (C10).
- Calibração depende do PIT; máquinas sem PIT (raras, recentes) precisarão de HPET/TSC.
