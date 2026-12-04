# Drivers

## Core (`core/kernel/src/drivers/`)
| Driver | Arquivo | Fase | Estado |
|---|---|---|---|
| Serial COM1 (16550) | `serial.rs` (raiz) | C0 | ✅ |
| Console framebuffer | `drivers/fb.rs` | C1 | ✅ |
| PS/2 (8042) + teclado | `drivers/ps2.rs` | C1 | ✅ |
| LAPIC/IOAPIC | `arch/apic.rs` | C1 | ✅ |
| PIT (só calibração do LAPIC) | `arch/apic.rs` | C2 | ✅ |
| PCI (enumeração, portas 0xCF8/0xCFC) | `drivers/pci.rs` | C3a | ✅ |
| virtio HAL (DMA contíguo + bounce buffers) | `drivers/virtio/hal.rs` | C3a | ✅ |
| virtio-blk (+ `read_sectors`/`write_sectors`, I/O por IRQ) | `drivers/virtio/mod.rs` | C3a/C5b | ✅ / ⏳ IRQ |
| virtio-net (smoltcp via `net::device`) | `drivers/virtio/mod.rs`, `net/device.rs` | C3a/C5/C5b | ✅ / ⏳ IRQ |
| IRQs virtio (INTx → IOAPIC, ISR lido sem lock) | `drivers/virtio/irq.rs` | C5b | ⏳ `VIRTIO irq`, `NET irq` |
| virtio-input (só init; eventos com `sora:input`) | `drivers/virtio/mod.rs` | C3a | ✅ |
| virtio-gpu 2D | — | C6 | detectada, sem driver |
| AHCI/SATA (somente leitura, polling; `IDENTIFY` + `READ DMA EXT`) | `drivers/ahci.rs` | C10a | ✅ |
| NVMe (somente leitura, polling; `Identify` + `Read`, 1 par de filas) | `drivers/nvme.rs` | C10b | ✅ |
| xHCI (USB): controladora, anéis, enumeração das portas raiz | `drivers/xhci.rs` | C10c-1 | ✅ |
| Teclado USB (HID boot protocol, endpoint de interrupção) | `drivers/xhci.rs`, `input.rs` | C11b | ✅ |
| Hubs USB 2/1.1 (route string, TT) | `drivers/xhci.rs` | C11c | implementada |
| Memória de DMA sem bounce + espera com prazo | `drivers/dma.rs` | C10b | ✅ |
| Camada de blocos (virtio + SATA + NVMe numa numeração só) | `drivers/block.rs` | C10a/b | ✅ |
| USB mass storage (bulk-only + SCSI, somente leitura) | `drivers/xhci.rs` | C10c-2 | ✅ |
| Hubs USB 3 (SuperSpeed), UAS, hotplug, xHCI com interrupções, EHCI/UHCI | — | depois | planejado (essencial p/ resgate em hardware real) |
| virtio-gpu 3D (Venus) | — | C8 | spike |

### Detalhes
- **fb:** usa o framebuffer do bootloader (RGB/BGR/U8). Fonte noto-sans-mono
  16 px com Latin-1. Rolagem por `copy_within`. É só console de diagnóstico.
- **ps2:** todos os laços com limite (`SPINS`). Self-test do controlador (0xAA→0x55)
  e da porta 1 (0xAB→0x00). IRQ enfileira scancodes (set 1, tradução do 8042
  ligada) numa fila SPSC lock-free; `read_scancode()` consome.
  Decodificação/layout entra com `sora:input` (A1/C6).
- **apic:** 8259 remapeado (0x20/0x28) e mascarado. LAPIC: SVR=0x1FF, timer
  periódico div 16 a 100 Hz, calibrado medindo 10 ms no canal 2 do PIT (modo 0). IOAPIC: respeita
  polaridade/disparo dos overrides da MADT; destino = LAPIC atual.

- **pci:** mecanismo #1 por portas (funciona sem ECAM, ex.: QEMU `pc`).
  Reaproveita os tipos `PciRoot`/`ConfigurationAccess` do `virtio-drivers`.
  Varre os 256 barramentos.
- **virtio:** crate `virtio-drivers` 0.13, transporte PCI moderno. O probe liga
  `MEMORY_SPACE | BUS_MASTER`.
- **IRQs virtio (C5b):** o `virtio-drivers` não programa MSI-X, então usamos a
  linha INTx do registrador PCI 0x3C, roteada pelo IOAPIC (vetores 40–43, uma
  por linha distinta) com polaridade/disparo do override da MADT (sem override:
  borda/ativo alto, que nunca causa tempestade). O handler lê o **ISR** de cada
  dispositivo da linha direto pelo MMIO (lock-free; a leitura desarma o nível),
  marca pendência e acorda a tarefa que espera (`irq::wait`). Discos usam a API
  não bloqueante (`*_blocks_nb`) e dormem até a IRQ, com prazo de 1 tick como
  reserva — se o roteamento falhar, tudo continua por polling. `lock_blk()` cede
  a CPU em vez de girar. HAL: DMA em frames
  contíguos (`alloc_contiguous`), `share`/`unshare` com bounce buffers (heap
  não é contíguo fisicamente), MMIO via `map_mmio`.

- **AHCI (C10a):** controladora 01:06:01, registradores na BAR5. Reset da
  controladora (`GHC.HR`), `AE` ligado, interrupções desligadas — cada comando
  é esperado por polling cedendo a CPU (prazo 5 s). Por porta com disco: uma
  página de DMA (lista de comandos, FIS recebidos, tabela com 1 PRD) e um
  buffer de 64 KiB; leituras maiores viram vários `READ DMA EXT` de até 128
  setores. Não existe caminho de escrita (resgate nunca escreve no disco do
  usuário). Porta sem nada (`DET = 0`) não espera o prazo do link. Testado no
  QEMU (`ich9-ahci`); hardware real pode precisar de COMRESET e mais tolerância.

- **NVMe (C10b):** controladora 01:08:02, registradores na BAR0. Desliga
  (`CC.EN = 0`, espera `CSTS.RDY` no prazo de `CAP.TO`), fila de administração
  de 16 entradas, liga; `Identify` da controladora (modelo, série, `MDTS`) e
  dos namespaces 1..16 (só setor de 512 B); cria um par de filas de E/S (id 1)
  sem interrupção. Leituras por um buffer de 64 KiB: PRP1, PRP2 (2 páginas) ou
  uma lista de PRPs fixa; respeita `MDTS`. Não existe comando de escrita.

- **xHCI (C10c-1):** controladora 0C:03:30, BAR0. Pede a posse ao firmware
  (USB Legacy Support), para, `HCRST`, até 8 slots, DCBAA (+ scratchpad se
  pedido), anel de comandos (256 TRBs com Link) e anel de eventos de um
  segmento lido por polling (interrupção desligada; INTx desligado no PCI).
  Portas raiz: reset nas USB 2 (USB 3 habilita no treino do link), `Enable
  Slot`, contexto de entrada (slot + EP0, MPS por velocidade), `Address
  Device`; transferências de controle (Setup/Data/Status) para os descritores
  de dispositivo, configuração e strings. Acha a interface mass storage
  bulk-only (8/6/0x50) e seus endpoints. Hubs ainda não.
- **USB mass storage (C10c-2):** `Configure Endpoint` com os dois endpoints
  bulk (contexto de slot copiado do contexto do dispositivo), depois
  `SET_CONFIGURATION`. Comandos SCSI em CBW/CSW (LUN 0): `INQUIRY`, `READ
  CAPACITY(10)` (com `TEST UNIT READY` até ficar pronto), `READ(10)` de até 128
  setores. O buffer bulk tem 64 KiB alinhados a 64 KiB, então cada fase de
  dados é um TRB só (nunca cruza a fronteira de 64 KiB). Sem recuperação de
  STALL ainda (um erro devolve falha da leitura). Nenhum comando de escrita.
- **Teclado USB (C11b):** interface 3/1/1 e endpoint de interrupção IN;
  `Configure Endpoint` (tipo 7, intervalo convertido de `bInterval` conforme a
  velocidade, ESIT = MPS), `SET_CONFIGURATION`, `SET_PROTOCOL(boot)`,
  `SET_IDLE(0)`. Oito TRBs ficam sempre na fila; cada conclusão guarda o
  relatório e devolve o TRB. Eventos do teclado que chegam no meio de um
  comando ou leitura de disco são separados em `handle_async` (nunca
  descartados). O `inputd` chama `poll_keyboard` (que não espera o lock) a cada
  tique, compara relatórios (`keys::hid_boot_diff`) e repete a tecla segurada.
- **Hubs (C11c):** dispositivo (ou interface) de classe 9 → `SET_CONFIGURATION`,
  descritor de hub (0x29), `Configure Endpoint` só com o contexto de slot
  (Hub = 1, número de portas, TTT), `SET_FEATURE(PORT_POWER)` em todas as
  portas, espera `bPwrOn2PwrGood`, e para cada porta conectada
  `SET_FEATURE(PORT_RESET)` até `C_PORT_RESET`, limpa as mudanças e lê a
  velocidade. Os dispositivos atrás entram na mesma fila da enumeração com
  route string (um nibble por hub, até 5) e, se low/full-speed atrás de um hub
  high-speed, o TT (slot e porta do hub). Hub SuperSpeed: recusado com aviso.

### Regras para drivers do Core
- Nada de espera infinita em hardware.
- MMIO sempre via `mm::paging::map_mmio` (sem cache).
- Handler de IRQ: mínimo de trabalho, sem alocação, termina com `apic::eoi()`.
- Cada driver novo traz um gate (ex.: `BLK rw`, `NET dhcp`).

## Linux Edition
Usa os drivers do Linux. Nada a implementar além do compositor/serviços (ver
`linux-edition.md`).
