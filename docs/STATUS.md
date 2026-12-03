# STATUS — onde o SORAOS está

*Atualize este arquivo ao fim de toda tarefa.* Última atualização: 2026-12-03.

## Fase atual
| Trilha | Fase | Situação |
|---|---|---|
| A — ABI/apps | A0 ✅ | próximo: **A1** (`sora:gfx`, `sora:input`, WASI mínimo) |
| L — Linux Edition | L0 ✅ | próximo: **L1** (compositor Smithay + Vulkan) |
| C — Core | C0–C5d-1 ✅ | próximo: **C5d-2** (ELF + runtime WASM em ring 3) |

## Verificado
| O quê | Onde | Resultado |
|---|---|---|
| `cargo test -p sora-host-common -p sorad` (11 testes, conformance A0) | nuvem + máquina do usuário | ✅ |
| `cargo xtask run-app hello` | máquina do usuário | ✅ |
| `cargo xtask gates all` — C0 + C1 + C2 (20) | máquina do usuário | ✅ |
| `cargo xtask test` — C0–C5c (40 gates, 26 testes do host) | máquina do usuário | ✅ |
| `cargo xtask test` — C0–C5d-1 (44 gates) | máquina do usuário | ✅ |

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

## Próximos passos
2. Decisão do usuário: **fortalecer a fundação do Core antes dos detalhes**,
   na ordem C5b ✅ → C5c ✅ → C5d-1 (ring 3 básico) → **C5d-2**: carregador
   ELF, binário de usuário em Rust (`no_std`, alocador próprio via syscall de
   memória) rodando o `sora-appvm`, com syscalls para ler o `.wasm` e registrar logs.
   Também na fila: heap crescente, SMP.
3. Depois: **A1** (`sora:gfx`, `sora:input`, WASI) e **L1** (compositor).

## Problemas conhecidos / dívidas
- virtio: INTx compartilhado (sem MSI-X); bounce buffer em todo I/O (uma cópia extra);
  um disco = uma requisição por vez (o lock é mantido durante o I/O).
- Rede: sem IPv6.
- `BLK` é um `Mutex<Vec<_>>`: um I/O longo segura o lock (ok com preempção, mas serializa).
- Escalonador: sem prioridades; quantum = 1 tick (10 ms); só 1 CPU.
- Heap fixo de 16 MiB, sem crescimento.
- Teclado: só fila de scancodes; virtio-input só inicializado (eventos com `sora:input`).
- PS/2 ausente em hardware real faz o gate `KBD ps2` falhar (ok no QEMU).
- Calibração depende do PIT; máquinas sem PIT precisarão de HPET/TSC.
- `sysimg` ainda sem assinatura (C9).
- FAT32: só nomes 8.3, sem cache, API de arquivo inteiro; `DATA` serializa todo acesso a `/data`.
- `appvm`: só mundos planos (ADR-008). Apps WASM ainda rodam em ring 0
  (isolamento só pelo sandbox WASM) — ring 3 para eles é a C5d-2.
- Processos: sem ELF; syscalls com IF desligado; entradas P4 do kernel criadas
  depois de um processo não aparecem nele; sem SMAP/SMEP.
