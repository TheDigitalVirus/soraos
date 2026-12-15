# Kernel do SORAOS Core

`kernel/` — Rust `no_std`, alvo `x86_64-unknown-none`, boot por
`bootloader 0.11.17` (UEFI e BIOS). Feature nightly usada: `abi_x86_interrupt`.

## Ordem de inicialização (`main.rs`)
1. Serial COM1 → gates `BOOT entry`, `SERIAL hello`
2. Console no framebuffer → `FB console`
3. GDT + TSS (IST p/ #DF) → `GDT load`
4. IDT + `int3` → `INT breakpoint`; SMEP/SMAP ligados no CR4 (se a CPU tiver)
5. `mm::init`: frames (bitmap) → paginação → heap → `BOOT phys-offset`,
   `BOOT memory-map`, `MM frames`, `MM heap`
6. ACPI MADT → `ACPI madt`
7. APIC (8259 off, LAPIC on, timer) → `APIC init`
7a. (dentro de `apic::init`) timer calibrado com o PIT, periódico a `HZ`=100
8. PS/2 + rota IRQ 1 no IOAPIC → `KBD ps2`
9. `sched::init` (tarefa 0 = kmain, `idle`, `kworker`) → `SCHED init`
10. `sti` + `selftest::c2()` → `APIC calibrated`, `APIC timer`, `SCHED sleep`,
    `STACK guard`, `SCHED preempt`, `SCHED reap`, `WQ drain`
11. `selftest::c3()`: PCI → virtio → `BLK rw` (só no disco `SORASCRT`) →
    `sysimg` → `PCI enum`, `VIRTIO blk`, `NET virtio`, `INPUT virtio`, `BLK rw`,
    `FS sysimg mount`, `FS sysimg verify`
12. `selftest::c3b()`: VFS → `VFS sys`, `FS data mount`, `FS data rw`, `FS data persist`
13. `selftest::c4()`: conformance A0 lida de `/sys/conformance/a0/` → `CONF a0`;
    app `/sys/apps/hello` (Rust) → `WASM hello`. Apps rodam na pilha da `kmain`.
14. `selftest::c5()`: `net::init` (+ tarefa `netd`) → `NET up`, `NET dhcp`,
    `NET tcp echo` (ver `network.md`)
15. `selftest::c5c()`: `hello` como processo de ring 3 → `APP task`, `APP ring3`;
    dois apps em loop ao mesmo tempo (fuel calibrado para ~20 ticks) → `APP concurrent`
16. `selftest::c5d()`: processos em ring 3 → `USER ring3`, `USER fault`,
    `USER preempt`, `USER cleanup`
17. `selftest::c5e()`: heap crescente → `MM heap grow`; `CPU smep smap`;
    sondas de leitura/execução numa página de usuário → `CPU user isolation`
18. `gate::done()` → sai do QEMU (código 33 = sucesso)

## Módulos
| Módulo | Responsabilidade |
|---|---|
| `serial` | COM1, `kprint!`/`kprintln!` (serial + fb), lock com IRQs off |
| `gate` | marcadores de teste |
| `qemu` | `isa-debug-exit` |
| `arch::gdt` | GDT, TSS, IST |
| `arch::idt` | exceções e handlers de IRQ |
| `arch::acpi` | RSDP/RSDT/XSDT/MADT (parser próprio) |
| `arch::apic` | 8259 off, LAPIC (timer, EOI), IOAPIC (rotas) |
| `arch::port` | `inb`/`outb`/`io_wait` |
| `mm::frame` | alocador de frames por bitmap (`FRAMES`, `GlobalFrames`) |
| `mm::paging` | `OffsetPageTable` (`MAPPER`), `map_new`, `map_mmio` |
| `mm::heap` | `#[global_allocator]` crescente (16 MiB iniciais, até 1 GiB) |
| `arch::cpu` | SMEP/SMAP (`enable_protections`, `user_access` com `stac`/`clac`) |
| `arch::probe` | sondas de leitura/execução com recuperação de #PF (autotestes) |
| `sched` | escalonador round-robin preemptivo, tabela fixa de 64 tarefas |
| `sched::context` | `switch_context` (naked asm), trampolim, pilha inicial |
| `sched::stack` | slots de pilha com guard page |
| `sched::workqueue` | fila fixa de trabalho adiado + tarefa `kworker` |
| `selftest` | autotestes do boot → gates |
| `fs::sysimg` | imagem de sistema RO verificada por SHA-256 (ver `storage.md`) |
| `fs::vfs` | montagens `/sys` (sysimg) e `/data` (FAT32 via crate `sora-fat32`) |
| (crate) `sora-appvm` | runtime de apps: wasmi + ABI `sora:app` (ver `abi.md`) |
| `net` | smoltcp sobre virtio-net, DHCP, TCP, DNS; tarefa `netd` (ver `network.md`) |
| `apps` | apps como processos de ring 3 rodando `/sys/bin/appvm`: `load`, `spawn`, `wait` |
| `arch::syscall` | entrada `int 0x80` (naked), `enter_user` (iretq para ring 3) |
| `process` | processos em ring 3: espaço de endereçamento, syscalls, falhas, programas de teste |
| `process::elf` | carregador ELF64 PIE estático (realocações `R_X86_64_RELATIVE`, RELA e RELR) |

**Pilha e wasmi:** o wasmi precisa de ~32–64 KiB de pilha (medido em release).
Desde a C5d-2 cada app roda num processo de ring 3 com pilha de usuário de
256 KiB; o autoteste C4 ainda roda a conformance em ring 0, na `kmain`, com o
`sora-appvm` ligado ao kernel (as duas rotas são testadas).
| `drivers::*` | ver `drivers.md` |

## Memória virtual
| Região | Endereço |
|---|---|
| Identidade (bootloader, contexto de boot) | < 4 GiB |
| Heap do kernel (16 MiB iniciais, cresce até 1 GiB) | `0x0000_4444_0000_0000` |
| MMIO (sem cache, bump) | `0x0000_5555_0000_0000` |
| Pilhas de tarefas (slots de 512 KiB; pilha no topo, resto é guard) | `0x0000_6666_0000_0000` |
| Espaço de usuário (por processo; entrada P4 1) | `0x0000_0080_0000_0000` – `0x0000_00FF_FFFF_FFFF` |
| Kernel, pilha, memória física, framebuffer | metade alta (dinâmico, bootloader) |

`dynamic_range_start = 0xFFFF_8000_0000_0000` garante que o bootloader não use
a metade baixa. Novas regiões fixas do kernel vão na metade baixa.

## Interrupções
| Vetor | Origem |
|---|---|
| 0–31 | exceções (#DF usa IST 0) |
| 32 | timer LAPIC (periódico, 100 Hz, calibrado com o PIT) |
| 33 | teclado PS/2 (IRQ ISA 1 → GSI via override → IOAPIC) |
| 40–43 | linhas INTx PCI (virtio), uma por linha distinta |
| 0x80 | syscalls de ring 3 (DPL 3) |
| 0xFF | espúria do LAPIC |

## Proteções da CPU (C5e)
- **SMEP** (kernel não executa página de usuário) e **SMAP** (kernel não lê/escreve
  página de usuário) ligados no boot quando a CPU suporta (CPUID 7).
- Acesso legítimo só dentro de `arch::cpu::user_access` (`stac`/`clac`), usado por
  `copy_from_user`/`copy_to_user`. Nenhuma outra parte do kernel toca em memória
  de usuário pelo endereço de usuário (criação/liberação de processos usam o
  mapeamento físico).
- QEMU: `-cpu qemu64,+smep,+smap` (o `qemu64` padrão não tem os recursos).
- Gate `CPU user isolation`: num espaço de teste (`process::with_test_space`), as
  sondas de `arch::probe` confirmam que leitura e execução são bloqueadas e que a
  leitura com `stac` funciona.

## Processos em ring 3 (C5d-1)
- GDT: código/dados de kernel, dados/código de usuário (RPL 3), TSS.
  TSS mutável: **RSP0** recebe o topo da pilha de kernel da próxima tarefa a
  cada troca (`gdt::set_kernel_stack`); IST 0 continua para #DF.
- Espaço de endereçamento: P4 própria com as entradas do kernel copiadas (sem
  bit de usuário) e a **entrada P4 1** (`0x80_0000_0000..0x100_0000_0000`)
  privada. Código em `USER_CODE` (`0x80_0000_0000`), pilha de 16 KiB abaixo de
  `0xF0_0000_0000`. O kernel precisa ter todas as suas entradas P4 criadas
  antes do primeiro processo (heap, MMIO e pilhas já existem no boot).
- A tarefa do processo começa em ring 0 (`user_entry`) e salta com `iretq`.
  A troca de tarefa carrega o CR3 da próxima (kernel = CR3 da `kmain`).
- Syscalls por `int 0x80`: `rax` = número, `rdi/rsi/rdx` = argumentos.
  0 `exit`, 1 `log(ptr,len)`, 2 `yield`, 3 `getpid`. Ponteiros validados
  página a página (presentes + usuário) antes de copiar.
- #PF/#GP/#UD com CS em ring 3 → `process::fault_current` (só o processo morre).
- `process::kill`, `process::wait`; o `reap` libera pilha e espaço
  (`free_address_space`). Contadores `live_frames`/`live_spaces` para os gates.
- Imagens: `Image::flat` (código à mão, `process::programs`) ou `elf::load`
  (PIE estático em `USER_CODE`; páginas graváveis conforme `PF_W`).
- Heap do processo a partir de `USER_HEAP_START` (`0xA0_0000_0000`, até 256 MiB),
  crescendo pela syscall `mem_grow`. Pilha de tamanho da imagem.
- Entrada/saída de dados: `spawn_image(nome, imagem, Some(entrada))`; o processo
  lê com `input_len`/`input_read` e devolve com `result`; `wait` entrega a saída.
- Syscalls (C5d-2): 4 `ticks`, 5 `mem_grow`, 6 `input_len`, 7 `input_read`, 8 `result`.
- Syscalls de memória (W1): 41 `mem_map(bytes)` → endereço (RW, sem execução, zerada, região `USER_MAP_START` de 1 GiB,
  endereços não reaproveitados), 42 `mem_protect(addr,len,prot)` (R=1, W=2, X=4; **W e X juntos são recusados**: o código
  AOT nasce RW e vira RX depois de copiado), 43 `mem_unmap(addr,len)` (devolve os frames).
- Syscalls (C6): 9 `gfx_create`, 10 `gfx_present` (usa `r10`/`r8`), 11 `gfx_destroy`,
  12 `input_poll` (registro de 20 bytes), 13 `last_error`. Exigem `gfx`/`input` no manifesto
  (conferido pelo kernel); em erro devolvem -1 e a mensagem fica em `last_error`.
- Syscalls (A1c): 14 `clock_monotonic` (ns; resolução por ponteiro), 15 `clock_wall`
  (12 bytes), 16 `random` (≤ 1 MiB). Sem capability.
- Tempo (`time.rs`): TSC calibrado contra o timer no boot (10 ticks); sem TSC
  utilizável, ticks de 10 ms. Relógio de parede = RTC do CMOS (`drivers/rtc.rs`,
  UTC) no boot + monotônico.
- Aleatório (`rng.rs`): semente RDRAND (QEMU `-cpu ...,+rdrand`) + TSC + RTC;
  SHA-256 em modo contador com troca de chave a cada pedido. Sem RDRAND a
  semente é fraca (o boot mostra a fonte).
- Syscalls (A2a): 17 `term_write`, 18 `term_read_line` (bloqueia dormindo; -2 = fim),
  19 `term_size`, 20 `fs` (op, caminho, dados; resposta guardada no processo),
  21 `fs_reply`. Exigem `term`/`fs`. `fs` roda **sem** `PROCS` (o disco dorme).
- Syscalls (A2b): 22 `proc_run` (bloqueia até o filho terminar; o filho usa o
  terminal do pai via `Proc::term_owner`), 23 `proc_list` (resposta lida com 21).
  Apps em `/sys/apps/<nome>`; profundidade ≤ 4.
- Syscall (A2c): 24 `term_read_key` (bloqueia; -2 = fim). O teclado do terminal
  em foco vira `Key` (`host_common::keys::from_hid`, com Shift/Ctrl e teclas
  estendidas E0) numa fila do dono do terminal; `read-line` edita a partir dela.
- Syscalls (A3a): 25 `storage_disks`, 26 `storage_read` (em blocos de 64 setores;
  resposta lida com 21). `storage.rs` nomeia os discos. 81 `storage_write` (I5c): exige
  `storage` + `disk-write`; só discos sem layout SORAOS (`scratch`, `vdN`, `sdN`, `nvN`) aceitam
  (`storage::writable`; USB nunca); grava em blocos de 64 setores e faz flush (virtio, AHCI, NVMe).
- Escalonador: a tarefa `idle` cede a vez logo que uma interrupção deixa outra
  tarefa pronta (`sti; hlt` atômico), em vez de esperar o próximo tique.
- Boot interativo: `qemu::interactive()` lê `opt/soraos/mode` do `fw_cfg`
  (o `cargo xtask qemu` passa `interactive`); depois dos gates o kernel abre
  `/sys/apps/shell` no teclado e desliga o QEMU quando ele termina.
- Pasta pessoal (`fs/home.rs`): `/data/home` no FAT32, regras de `host_common::fs`.
- VFS: o lock do volume de dados cede a vez (`try_lock` + `yield_now`) em vez de
  girar, porque syscalls de processos diferentes podem disputá-lo com
  interrupções desligadas.

### Runtime de apps em ring 3 (C5d-2)
`user/appvm` (binário `appvm`, `no_std`, ELF PIE de `x86_64-unknown-none`)
embute o `sora-appvm`, com heap que cresce via `mem_grow`. O `xtask` compila e
coloca em `/sys/bin/appvm`. `apps::spawn` serializa manifesto (`to_toml`) +
fuel + `.wasm` (`sora_appvm::wire`) como entrada do processo; `apps::wait`
decodifica o `Outcome` (resultado, ticks, anel). Se o runtime morrer sem
resultado, o app falha com `LoadError::Invalid` — o kernel segue.

## Locks (ordem para evitar deadlock)
heap → `MAPPER` → `FRAMES` (o heap cresce mapeando páginas). Por isso,
**quem segura `MAPPER` ou `FRAMES` não pode alocar no heap** (`map_mmio` solta
o `MAPPER` antes do `push`). `MMIO` → `MAPPER`. `PORT` (serial), `CONSOLE` (fb), `SCHED`
e a fila da work queue só com interrupções desligadas; `CONSOLE` usa `try_lock`.
**O handler do timer não pode alocar nem mapear memória** (a tarefa
interrompida pode estar com o lock do heap/`MAPPER`/`FRAMES`).

## Escalonador (C2)
- Round-robin preemptivo: cada tick (10 ms) chama `sched::on_tick` depois do
  EOI; acorda tarefas `Sleeping` e troca para a próxima `Ready`.
- Estados: `Ready`, `Running`, `Sleeping{until}`, `Blocked`, `Dead`, `Reaping`.
- Troca de contexto: registradores callee-saved (`switch_context`) mais o estado SSE/FPU por tarefa (`sched::fpu`,
  `fxsave64` ao sair, `fxrstor64` em `finish_switch`). O kernel segue soft-float; quem usa XMM é o código de ring 3
  (AOT do wasmtime, W1). Cada CPU liga CR0.MP/CR4.OSFXSR/OSXMMEXCPT em `cpu::enable_protections`.
  Tarefa nova começa no trampolim, que liga interrupções e chama a entrada.
- `exit()` marca `Dead`; a `idle` libera a pilha (`reap`) fora de IRQ.
- Pilhas: `KERNEL_STACK` 64 KiB (`spawn`), `APP_STACK` 256 KiB, máx. 508 KiB
  (`spawn_with(nome, pilha, fn(u64), arg)`). Abaixo da pilha, o slot fica sem
  mapeamento (guard); falhas ali são reportadas como estouro da tarefa.
- API: `spawn`, `spawn_with`, `exit`, `yield_now`, `sleep_ticks`, `sleep_if`, `block_if`,
  `wake` (acorda `Blocked` ou `Sleeping`), `current`.
- Estouro de pilha → #DF (IST) → mensagem com a tarefa culpada via CR2.
- Work queue: `workqueue::push(fn(u64), arg)` (seguro em IRQ) → `kworker`.

### Por CPU (C10e-2)
- Tabela global sob o lock `SCHED` (sempre com IF=0); **uma tarefa atual por
  CPU** (`CURRENT[cpu]`, índice de `smp::cpu_index`, pelo APIC id).
- Cada CPU escolhe, em round-robin, uma tarefa `Ready` que não esteja em
  outra CPU (`ON_CPU`) e que possa rodar nela (afinidade); sem nenhuma, roda a
  ociosa dela. Ociosas: a `idle` do BSP e, em cada AP, o próprio fluxo de boot
  (`sched::ap_main`, que liga o timer do LAPIC da AP com a calibração do BSP).
- `ON_CPU[anterior]` só é limpo depois do `switch_context` (`finish_switch`,
  também no início de `task_entry`): até o `rsp` dela estar salvo, nenhuma
  outra CPU a pega. O `reap` só libera tarefas mortas fora de CPU.
- Só o tick do BSP avança `apic::ticks` e acorda quem dorme; IRQs vão sempre
  para o BSP (`route_gsi`).
- `wake` numa tarefa que ainda roda deixa um aviso (`woken`): o próximo
  `block_if`/`sleep_if` volta na hora (senão um `wake` de outra CPU entre o
  teste e o bloqueio se perderia). `sleep_ticks` não consome o aviso.
- `kill` pode atingir uma tarefa rodando em outra CPU: ela fica `Dead` (as
  esperas não a ressuscitam) e sai no próximo tick.
- RSP0 por CPU: `gdt::set_kernel_stack(cpu, topo)` (uma TSS por CPU).
- TLB: desmapear memória do kernel incrementa `paging::tlb_gen`; cada CPU
  recarrega o CR3 ao escalonar quando vê uma geração nova (o slot de pilha de
  uma tarefa morta é reaproveitado por outra). Espaços de processos não
  precisam disso: só são liberados com a tarefa fora de CPU, e a troca já
  carregou outro CR3.
- Processos nascem parados (`sched::spawn_user`) e só começam com
  `sched::start` depois de estarem em `PROCS` (e, no `proc.spawn`, depois de
  receberem as pontas de canal).
- Acesso à configuração PCI (par 0xCF8/0xCFC) é atômico (lock `CFG`).

## Próximas fases
- **C6 ✅:** syscalls 9–13 (gráficos, entrada, `last_error`), compositor `gui.rs`, `input.rs` + tarefa `inputd`. Detalhes em `gui.md`.
- **C10e-2 — escalonador por CPU (implementada):** ver "Por CPU" acima.
  Gates `SMP sched` (4 tarefas de kernel rodam em mais de uma CPU) e
  `SMP apps` (processos de usuário rodaram em mais de uma CPU no boot).
- **C10e-1 — SMP, acordar as CPUs ✅:** `smp.rs`. O BSP pega um
  frame abaixo de 1 MiB, copia o trampolim (`global_asm`, AT&T: modo real →
  GDT temporária → modo protegido → PAE + CR3 do kernel + EFER.LME/NXE + PG/WP
  → 64 bits → pilha própria → `ap_entry`), mapeia a página em identidade
  (somente leitura, executável) e manda INIT + 2 SIPI para cada AP da MADT, uma
  de cada vez. A AP carrega GDT/TSS próprias (`gdt::init_ap`, mesmos
  seletores), a IDT do kernel, SMEP/SMAP e o LAPIC, se anuncia e entra no
  escalonador (C10e-2). Gate `SMP boot` (QEMU com `-smp 4`).
- **C10d — W^X ✅:** `mm/wx.rs` liga `EFER.NXE` e `CR0.WP`
  antes de qualquer mapeamento e, depois do heap, percorre as tabelas do
  bootloader marcando NX em toda folha gravável (o bootloader já mapeia o
  código do kernel sem escrita, respeitando os segmentos ELF). Heap, pilhas e
  MMIO nascem com NX. Processos: só páginas de segmentos `PF_X` são
  executáveis; pilha, heap e dados têm NX; um ELF com página gravável e
  executável é recusado (o `appvm` é ligado com `-z separate-code`). Gates:
  `MM wx` (auditoria das tabelas do kernel + código/dados/heap) e `USER wx`
  (auditoria de um espaço de processo + um programa que executa a pilha → #PF).
- **A4b-1 ✅:** syscalls 35–38 (`wm_windows`, `wm_focus`, `wm_screen`, `wm_desktop`); o compositor ganhou id global por janela, o nome do app dono e a área de trabalho (ver `gui.md`).
- **Locks (correção na A4a):** todo lock usado por tarefas do kernel
  (interrupções ligadas) **e** por syscalls (desligadas) é um `sync::IrqMutex`,
  que desliga as interrupções enquanto está preso: heap, `FRAMES`, `MAPPER`,
  `MMIO`, `PROCS`, `JOBS`, `RNG`, `SYSIMG`, `RAMDISK`. Com um spinlock comum,
  uma tarefa interrompida segurando o lock nunca mais roda enquanto a syscall
  gira esperando — o kernel trava em silêncio (foi o que travava o boot BIOS
  em pontos aleatórios). Locks segurados durante uma espera (disco, USB,
  `/data`) usam `try_lock` + `sched::yield_now`. O `dma::wait_for` tem também
  um limite de voltas, porque dentro de uma syscall os tiques podem não andar.
- **A4a (implementada):** hub de canais no kernel (`process::IPC`, regras de `host_common::ipc`), syscalls 28–34 (`proc_spawn`, `proc_wait`, `ipc_*`); as pontas de um processo fecham em `set_exit`.
- **I0 ✅:** syscalls 77 (`proc_kill`, filho) e 78 (`proc_kill_pid`, exige `proc-admin`; só apps, nunca o chamador nem serviços); o `wait` de um app morto por `kill` devolve `o app foi encerrado`.
- **I6 ✅:** syscall 80 (`update_image`: `op` 0 check, 1 begin, 2 write, 3 commit; exige `update`); `kernel/src/update.rs` guarda a imagem recebida (≤ 64 MiB) e o tamanho/SHA-256 do último índice conferido.
- **I4b ✅:** syscall 79 (`pkg`: `op` 0 index, 1 install, 2 list, 3 remove; exige `pkg`; dados ≤ 16 MiB) sobre `kernel/src/pkg.rs` (`sora_pkg::store::Repo` no VFS). `apps::app_dir` resolve `/sys/apps` e depois `/data/apps` em `proc.run`, `proc.spawn` e `proc.list-apps`; código nativo (`.cwasm`) continua só em `/sys`.
- **C11c ✅:** hubs USB 2/1.1 no `xhci.rs`.
- **C11b ✅:** teclado USB (`xhci.rs` + `inputd`). Detalhes em `drivers.md` e `hardware.md`.
- **C11a:** `hw.rs` (modo hardware: sem gates, `/sys` do ramdisk, `/data` na memória, shell), `qemu::boot()` decide o modo (sem `fw_cfg` = PC de verdade), serial opcional (sem COM1 não trava). Detalhes em `hardware.md`.
- **C10c-2 ✅:** mass storage USB no `xhci.rs` e na camada de blocos.
- **C10c-1 ✅:** `drivers/xhci.rs` (controladora USB, enumeração). Detalhes em `drivers.md`.
- **C10b ✅:** `drivers/nvme.rs` (NVMe somente leitura) e `drivers/dma.rs` (DMA sem bounce, `wait_for`). Detalhes em `drivers.md`.
- **C10a ✅:** `drivers/ahci.rs` (SATA somente leitura) e `drivers/block.rs` (numeração única de discos usada pelo `storage`). Detalhes em `drivers.md`.
- **C6b ✅:** syscall 27 `input_wait` (mesmo registro de 20 bytes; dorme um tique por volta até o prazo); `inputd` lê o `virtio-tablet`; cursor, foco, arrasto e `×` no compositor. Detalhes em `gui.md`.

## Handles (H1)
Um handle é um número opaco por processo (`época << 32 | índice + 1`) para um objeto do kernel, com direitos `READ`, `WRITE`, `DUP`, `TRANSFER`. `handle_dup` só reduz direitos e exige `DUP`; fechar invalida o número para sempre. Erros: `-9` handle inválido, `-13` sem o direito, `-1` argumento inválido, `-24` tabela cheia. Syscalls 44–49 na tabela de `process/syscall.rs`. Objetos: `Blob` (teste) e `File` (arquivo da pasta pessoal, aberto por `handle_open` com a capability `fs`; leitura/escrita por deslocamento). IPC vem no passo 3.
