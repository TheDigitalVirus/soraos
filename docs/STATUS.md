# STATUS — onde o SORAOS está

*Atualize este arquivo ao fim de toda tarefa.* Última atualização: 2026-12-03.

## Fase atual
| Trilha | Fase | Situação |
|---|---|---|
| A — ABI/apps | A0 ✅, **A1a implementada** (ABI 0.2.0) | próximo: verificar A1a → **A1b** (gráficos no Core) |
| L — Linux Edition | L0 ✅ | próximo: **L1** (compositor Smithay + Vulkan) |
| C — Core | C0–C5e ✅ | próximo: **C6** (compositor) junto com a A1b |

## Verificado
| O quê | Onde | Resultado |
|---|---|---|
| `cargo test -p sora-host-common -p sorad` (11 testes, conformance A0) | nuvem + máquina do usuário | ✅ |
| `cargo xtask run-app hello` | máquina do usuário | ✅ |
| `cargo xtask gates all` — C0 + C1 + C2 (20) | máquina do usuário | ✅ |
| `cargo xtask test` — C0–C5c (40 gates, 26 testes do host) | máquina do usuário | ✅ |
| `cargo xtask test` — C0–C5d-1 (44 gates) | máquina do usuário | ✅ |
| `cargo test -p sora-appvm -p sora-host-common` (`wire`, `to_toml`) | nuvem | ✅ |
| Carregador ELF sobre o runtime real (PIE estático, 1500 realocações) | nuvem (harness) | ✅ |
| Kernel e `appvm-user` C5d-2: clippy | nuvem | ✅ |
| `cargo xtask test` — C0–C5d-2 (45 gates) | máquina do usuário | ✅ |
| `cargo xtask test` — C0–C5e (48 gates) | máquina do usuário | ✅ |
| Conformance A1 no `sorad` (5) + testes do host (29) | nuvem | ✅ |
| `cargo xtask test` + `run-app gradient` com ABI 0.2.0 | máquina do usuário | ⏳ pendente |

## Gates do Core (`core/gates.txt`)
| Gate | Fase | Status |
|---|---|---|
| `BOOT entry`, `SERIAL hello`, `BOOT phys-offset`, `BOOT memory-map` | C0 | ✅ |
| `FB console`, `GDT load`, `INT breakpoint`, `MM frames`, `MM heap` | C1 | ✅ |
| `ACPI madt`, `APIC init`, `APIC timer`, `KBD ps2` | C1 | ✅ |
| `APIC calibrated`, `SCHED init`, `SCHED sleep` | C2 | ✅ |
| `STACK guard`, `SCHED preempt`, `SCHED reap`, `WQ drain` | C2 | ✅ |
| `PCI enum`, `VIRTIO blk`, `NET virtio`, `INPUT virtio` | C3a | ✅ |
| `BLK rw`, `FS sysimg mount`, `FS sysimg verify` | C3a | ✅ |
| `VFS sys`, `FS data mount`, `FS data rw`, `FS data persist` | C3b | ✅ |
| `CONF a0`, `WASM hello` | C4 | ✅ |
| `NET up`, `NET dhcp`, `NET tcp echo` | C5 | ✅ |
| `VIRTIO irq`, `NET irq` | C5b | ✅ |
| `APP task`, `APP concurrent` | C5c | ✅ |
| `USER ring3`, `USER fault`, `USER preempt`, `USER cleanup` | C5d-1 | ✅ |
| `APP ring3` (e `APP task`/`APP concurrent` agora em ring 3) | C5d-2 | ✅ |
| `MM heap grow`, `CPU smep smap`, `CPU user isolation` | C5e | ✅ |

## Próximos passos
1. Fundação do Core: C5b ✅ → C5c ✅ → C5d-1 ✅ → C5d-2 ✅.
   C5e (heap crescente + SMEP/SMAP) implementada. Ainda na fila da fundação
   (opcional antes da A1): SMP, syscalls com interrupções ligadas.
2. Depois: **A1** (`sora:gfx`, `sora:input`, WASI) e **L1** (compositor).

## Problemas conhecidos / dívidas
- virtio: INTx compartilhado (sem MSI-X); bounce buffer em todo I/O (uma cópia extra);
  um disco = uma requisição por vez (o lock é mantido durante o I/O).
- Rede: sem IPv6.
- `BLK` é um `Mutex<Vec<_>>`: um I/O longo segura o lock (ok com preempção, mas serializa).
- Escalonador: sem prioridades; quantum = 1 tick (10 ms); só 1 CPU.
- Heap: cresce mas nunca devolve páginas ao sistema.
- Teclado: só fila de scancodes; virtio-input só inicializado (eventos com `sora:input`).
- PS/2 ausente em hardware real faz o gate `KBD ps2` falhar (ok no QEMU).
- Calibração depende do PIT; máquinas sem PIT precisarão de HPET/TSC.
- `sysimg` ainda sem assinatura (C9).
- FAT32: só nomes 8.3, sem cache, API de arquivo inteiro; `DATA` serializa todo acesso a `/data`.
- `appvm`: só mundos planos (ADR-008). Apps rodam em ring 3 (C5d-2); a
  conformance da C4 continua em ring 0 por teste.
- Processos: syscalls com IF desligado; `input_read` copia a entrada inteira; entradas P4 do kernel criadas
  depois de um processo não aparecem nele; SMEP/SMAP dependem da CPU (no QEMU, `-cpu qemu64,+smep,+smap`).
