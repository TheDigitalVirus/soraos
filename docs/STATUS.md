# STATUS — onde o SORAOS está

*Atualize este arquivo ao fim de toda tarefa.* Última atualização: 2026-12-09.

## Fase atual
| Trilha | Fase | Situação |
|---|---|---|
| A — ABI/apps | A0 ✅, A1 ✅, A1c ✅, A2 ✅, A3 ✅, `input.wait` (C6b) ✅, A4a ✅ (canais + spawn), A4b-1 ✅ (`wm`), A4b-2 ✅ (app `desktop`) — A4 completa; A5 ✅ (`webgpu` + demo `cube`) — trilha A completa | — |
| L — Linux Edition | L0 ✅ | L1–L5 depois do plano v3 |
| C — Core | C10d ✅ (W^X), C10 ✅ (SMP, W^X, fuzzing), C7 ✅ (GPU por software), C9 ✅ (sysimg assinada + A/B), C9b ✅ (atualização pela rede, app `update`), C8a ✅ (sonda Venus: funciona no WSL2); C0–C6 ✅ (+ tempo/RNG, terminal com ANSI, `/data/home`, shell, leitura de discos), C6b ✅ (mouse), C10a ✅ (AHCI/SATA), C10b ✅ (NVMe), C10c-1 ✅ (xHCI), C10c-2 ✅ (pendrive USB), C11a ✅ (boot em PC de verdade), C11b ✅ (teclado USB), C11c ✅ (hubs USB) | depois da A4: C10 (SMP, W^X), C7 + A5 |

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
| `cargo xtask test` + `run-app gradient` com ABI 0.2.0 (A1a) | máquina do usuário | ✅ |
| Conformance A1 no `appvm` headless (5) + host (todos) | nuvem | ✅ |
| Kernel e `appvm-user` C6: clippy | nuvem | ✅ |
| `cargo xtask test` — C0–C6 (54 gates) | máquina do usuário | ✅ |
| Conformance A1c: `sorad` (5) + `appvm` headless (5); clippy kernel/runtime/SDK | nuvem | ✅ |
| `cargo xtask test` — A1c (58 gates) + `run-app sysinfo` | máquina do usuário | ✅ (commit `8a2b49a`) |
| Conformance A2a: `sorad` (4) + `appvm` headless (4); clippy kernel/runtime/SDK/apps | nuvem | ✅ |
| `cargo xtask test` — A2a (63 gates) | máquina do usuário | ✅ (commit `47444ea`) |
| Conformance A2b: `sorad` (2) + `appvm` headless (2); clippy de tudo | nuvem | ✅ |
| `cargo xtask test` — A2b (65 gates) + shell em `cargo xtask qemu` e `run-app shell` | máquina do usuário | ✅ |
| Conformance A2c: `sorad` (2) + `appvm` headless (2); grade ANSI testada no host; clippy | nuvem | ✅ |
| `cargo xtask test` — A2c (68 gates) + `edit` no shell (Core e Linux) | máquina do usuário | ✅ (commit `d4791a4`) |
| Conformance A3a: `sorad` (2) + `appvm` headless (2); `sora-parts` (5); clippy | nuvem | ✅ |
| `cargo xtask test` — A3a (71 gates) + `disks` no shell | máquina do usuário | ✅ (commit `bf28f40`) |
| `sora-fat32` com LFN (11 testes) + imagem `resc`; clippy kernel/apps | nuvem | ✅ |
| `cargo xtask test` — A3b (73 gates) + `rescue` no shell | máquina do usuário | ✅ |
| `sora-ext4` com imagens reais ext4/ext2 (3); clippy kernel/apps | nuvem | ✅ |
| `cargo xtask test` — A3c (75 gates) + `rescue ... 2` no shell | máquina do usuário | ✅ |
| `sora-ntfs` com imagem real (4, inclusive `$ATTRIBUTE_LIST`); clippy kernel/apps | nuvem | ✅ |
| `cargo xtask test` — A3d (77 gates) + `rescue ... 3` | máquina do usuário | ✅ (commit `7dba068`) |
| Conformance `pointer` (`input.wait`): `sorad` + `appvm` headless (6 cada); host 99; clippy kernel/runtime/SDK/paint | nuvem | ✅ |
| `cargo xtask test` — C6b (81 gates) + `paint` com o mouse em `cargo xtask qemu` | máquina do usuário | ✅ |
| Kernel C10a (AHCI + camada de blocos): clippy | nuvem | ✅ |
| `cargo xtask test` — C10a (84 gates; `RESCUE *` pelo SATA) | máquina do usuário | ✅ (depois de trocar `readonly` por `snapshot=on`) |
| Kernel C10b (NVMe): clippy | nuvem | ✅ |
| `cargo xtask test` — C10b (87 gates; A3a pelo NVMe) | máquina do usuário | ✅ (depois de desligar o INTx do AHCI/NVMe: o BIOS travava) |
| Kernel C10c-1 (xHCI): clippy | nuvem | ✅ |
| `cargo xtask test` — C10c-1 (89 gates) | máquina do usuário | ✅ |
| Kernel C10c-2 (mass storage USB): clippy | nuvem | ✅ |
| `cargo xtask test` — C10c-2 (91 gates) | máquina do usuário | ✅ |
| Kernel C11a (ramdisk, modo hardware): clippy | nuvem | ✅ |
| `cargo xtask test` — C11a (92 gates + `gates hw`) | máquina do usuário | ✅ (junto com a C11b) |
| `keys::hid_boot_diff` (host); kernel C11b: clippy | nuvem | ✅ |
| `cargo xtask test` — C11b (93 gates + 10 no perfil hw) | máquina do usuário | ✅ |
| Kernel C11c (hubs USB): clippy | nuvem | ✅ |
| `cargo xtask test` — C11c (94 gates + 10 no perfil hw) | máquina do usuário | ✅ |
| Conformance A4a: `sorad` (2) + `appvm` headless (2); `host_common::ipc` (3); host 107; clippy de tudo | nuvem | ✅ |
| `cargo xtask test` — A4a (95 gates + 10 no perfil hw) | máquina do usuário | ✅ (depois da correção dos locks; BIOS caiu de 112 s para 37 s) |
| Conformance A4b-1: `sorad` (2) + `appvm` headless (2); `host_common::wm`; host 112; clippy de tudo | nuvem | ✅ |
| `cargo xtask test` — A4b-1 (96 gates + 10 no perfil hw) | máquina do usuário | ✅ |
| App `desktop`: clippy; kernel: clippy | nuvem | ✅ |
| `cargo xtask test` — A4b-2 (97 gates + 10 no perfil hw) + ver o desktop em `cargo xtask qemu` | máquina do usuário | ✅ (Terminal e Paint alternando pela barra) |
| Kernel C10d (W^X): clippy | nuvem | ✅ |
| `cargo xtask test` — C10d (99 gates + 10 no perfil hw) | máquina do usuário | ✅ (0 W+X em 530 mil folhas) |
| Trampolim das APs montado e desmontado (16/32/64 bits conferidos); kernel: clippy | nuvem | ✅ |
| `cargo xtask test` — C10e-1 (100 gates + 10 no perfil hw, QEMU `-smp 4`) | máquina do usuário | ✅ UEFI e BIOS 100/100 (3 APs no ar), hw 10/10 |
| Kernel C10e-2 (escalonador por CPU): clippy | nuvem | ✅ |
| `cargo xtask test` — C10e-2 (102 gates + 10 no perfil hw) | máquina do usuário | ✅ (as 4 CPUs rodaram tarefas e processos) |
| C10f: `sora-fuzz` (13 alvos), achados corrigidos, campanha de 45 mil iterações por alvo limpa; host 112 + fuzz 16; kernel: clippy | nuvem | ✅ |
| `cargo xtask test` — C10f (inclui `sora-fuzz`) + `cargo xtask fuzz` | máquina do usuário | ⏳ pendente (junto com a A5) |
| C7 + A5: `sora-gpu` 10 testes, conformance A5 nas duas edições (4), fuzz `gpu`; host 143; kernel e apps: clippy | nuvem | ✅ |
| `cargo xtask test` — C7 + A5 (105 gates + 10 no perfil hw), C10f | máquina do usuário | ✅ |
| C9: `sora-sysimg` 4 testes, `xtask` (imagem + disco A/B verificam), fuzz `sysimg` v2; host 147; kernel e xtask (com bootloader fictício): clippy | nuvem | ✅ |
| `cargo xtask test` — C9 (108 gates + 10 hw + `update-test`) | máquina do usuário | ✅ |
| Boot num PC de verdade pelo pendrive (`soraos-uefi.img`) | máquina do usuário | ⏳ quando quiser (ver `docs/hardware.md`) |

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
| `INPUT translate`, `SYS cap check`, `CONF a1`, `GUI compositor`, `GUI gradient`, `INPUT inputd` | C6 | ✅ |
| `TIME clock`, `RNG seed`, `CONF a1c`, `WASM sysinfo` | A1c | ✅ |
| `TERM keys`, `FS home`, `CONF a2a`, `GUI terminal`, `UTIL coreutils` | A2a | ✅ |
| `CONF a2b`, `SHELL script` | A2b | ✅ |
| `TERM ansi`, `CONF a2c`, `EDIT script` | A2c | ✅ |
| `PARTS gpt`, `CONF a3a`, `DISKS app` | A3a | ✅ |
| `FAT32 lfn`, `RESCUE fat32` | A3b | ✅ |
| `EXT4 read`, `RESCUE ext4` | A3c | ✅ |
| `NTFS read`, `RESCUE ntfs` | A3d | ✅ |
| `INPUT pointer`, `GUI cursor`, `CONF pointer`, `GUI pointer route` | C6b | ✅ |
| `AHCI init`, `AHCI identify`, `AHCI read` | C10a | ✅ |
| `NVME init`, `NVME identify`, `NVME read` | C10b | ✅ |
| `XHCI init`, `USB enum` | C10c-1 | ✅ |
| `USB storage`, `USB read` | C10c-2 | ✅ |
| `FS sysimg ramdisk` (+ `HW *` em `gates-hw.txt`) | C11a | ✅ |
| `USB keyboard` (+ `HW usb keyboard`) | C11b | ✅ |
| `USB hub` | C11c | ✅ |
| `CONF a4a` | A4a | ✅ |
| `CONF a4b` | A4b-1 | ✅ |
| `DESKTOP app` | A4b-2 | ✅ |
| `MM wx`, `USER wx` | C10d | ✅ |
| `SMP boot` | C10e-1 | ✅ |
| `SMP sched`, `SMP apps` | C10e-2 | ✅ |
| `GPU sw-triangle`, `CONF a5`, `GPU demo` | C7 + A5 | ✅ |
| `UPD signature`, `UPD slots`, `UPD install`, `UPD rollback` (update-test) | C9 | ✅ |

## Próximos passos
Plano v3 (`docs/roadmap.md`, seção "Plano v3"; ADR-020): **V0 → W1 → F1 → H1 → V1 → G1**.
1. **V0 (verificação automática): ✅ 2026-12-09.** Nightly `nightly-2026-12-07` fixado no `rust-toolchain.toml`; na nuvem (QEMU 8.2.2, OVMF do sistema via `SORA_OVMF_CODE`/`SORA_OVMF_VARS`) `cargo xtask test` verde: testes do host, gates Full 110/110 e Hardware 10/10 em UEFI e BIOS, `update-test` 11/11 nos dois. Relatório em `target/soraos/report.txt`. Pendente: CI no GitHub Actions (precisa conectar o GitHub).
2. **W1 (plataforma) ✅ 2026-12-10:** wasmtime sem `std` em ring 3 carrega um `.cwasm` compilado no `xtask` (gates `W1 aot`, `W1 traps`; 112/112 em UEFI e BIOS); syscalls `mem_map/protect/unmap`, estado SSE por tarefa, alvo próprio com float em hardware (ADR-022). **Próximo: W1b** — portar a camada de chamadas do `appvm` ao wasmtime, compilar os apps da imagem, combustível, gates `AOT load/reject/perf`.
2b. **W1b ✅ 2026-12-10:** os apps da `sysimg` rodam como `.cwasm` no runtime `appvm-aot` (wasmtime sem `std`, camada `core/appvm/src/rt.rs`, feature `aot`); o kernel só aceita `.cwasm` de `/sys/` (regra 8) e cai no `.wasm`/wasmi caso contrário; combustível via `consume_fuel`. Gates `AOT load`, `AOT reject`, `AOT perf` (gradient 10 ticks nativo vs 23 interpretado); 115/115 Full e 10/10 Hardware em UEFI e BIOS na nuvem (não verificado ainda na máquina do usuário). Imagens servidas pela rede nos testes (`gen3/gen4/alterada`) não levam `.cwasm` (download lento no TCG).
2c. **F1 parte 2 ✅ 2026-12-10:** `/data` em disco agora é vibe-fs (commit atômico; `sync()` + `flush` virtio após cada escrita); FAT32 `SORADATA` continua montável (legado) e é o `/data` na memória. `xtask` cria `data-vibe.img` (o `data.img` antigo fica intocado). Gate `FS powercut` (40 cortes de energia, fsck limpo; 116/116 na nuvem). `/data` na memória também é vibe-fs. NVMe/AHCI são só leitura: o `flush` deles entra com a escrita (ADR-023).
2s. **G1 passo 4, degrau 3b (o que o compositor em ring 3 precisa do kernel) ✅ 2026-12-11:** (1) **objetos pelo IPC:** `ipc_send_object(ponta, handle, máscara)` (59; exige TRANSFER no handle; direitos = handle & máscara) e `ipc_recv_object(ponta, prazo)` (60) passam qualquer objeto do kernel (`Shared`, blob…) entre processos; no `host-common::ipc` a mensagem `Object` é opaca (`Arc<dyn Any>`), o kernel faz o `downcast`. (2) **framebuffer em ring 3:** `fb_map(ptr)` (61) mapeia a tela (leitura e escrita, bit `SHARED_PTE`, nunca liberada; `mem_unmap` e segundo `fb_map` recusados) e devolve largura, altura, bytes por linha, bytes por pixel e formato; só vale para processo de **exibição**, flag `Spawn::display` que só o kernel concede (o manifesto não pede). (3) **entrada bruta:** `input_grab` (62), só para exibição, faz o processo receber toda tecla (HID, `surface` 0) e todo movimento/botão do ponteiro (coordenadas da tela) por `input_poll`/`input_wait`; `gui` do kernel deixa de ver a entrada; se o processo morre, ela volta ao `gui`. Gates `IPC object` (canal, direitos reduzidos, TRANSFER não herdado, sem vazar frames), `FB map` (pixel pintado em ring 3 aparece no framebuffer; sem permissão = negado) e `INPUT grab`: 133 gates. **Falta (3c):** empacotar o `sora-compositor` como ELF de ring 3 na sysimg (heap, fontes, laço de eventos), conectar `commit`/handles dos apps a ele e tirar o desenho de `gui.rs` (hoje o kernel ainda desenha; o framebuffer só é mapeado, não usado). Verificado só na nuvem: `cargo xtask test` EXIT=0.
2t. **G1 passo 4, degrau 3c (compositor em ring 3) ✅ 2026-12-11:** novo crate `core/compositor-user` (binário `compd`, `no_std`, `x86_64-unknown-none`, entra na sysimg como `/sys/bin/compd`): roda o `sora-compositor` (vibe-wm) como processo de exibição. Recebe pelo canal de IPC herdado a lista de apps (`Init`), janelas (objeto `Shared` com pixels `0xAARRGGBB` + `Create`/`Commit`/`Destroy`), mapeia o framebuffer (`fb_map`, bpp 3 ou 4, RGB/BGR), assume a entrada (`input_grab`) e desenha direto na tela; devolve ao kernel `Ready`, `Deliver` (eventos para os apps), `Launch` e `PowerOff` (protocolo em `core/compositor/src/bridge.rs`). Kernel: `core/kernel/src/compd.rs` (ponte: `start`, `create_window`, `commit`, `destroy_window`, `poll`, `stop`) e `process::spawn_display`/`kernel_send*`/`kernel_recv` (o kernel é um "processo" do hub de IPC, `KERNEL_PID`). `LAUNCHER` e `evdev_from_hid` foram para `sora-compositor`. Gate `COMPD ring3` (janela vermelha 200x100 aparece no framebuffer, clique injetado no centro volta como `Deliver` com coordenadas da janela, janela some ao destruir, `Quit` encerra e a entrada volta ao kernel): 134 gates. Achado: em BIOS o framebuffer é de 3 bytes/pixel, o `compd` só tratava 4. **Falta:** a área de trabalho padrão ainda é a do kernel (`gui.rs`); trocá-la pelo `compd` exige adaptar os gates de GUI que leem a geometria das janelas dentro do kernel; a cópia app→objeto compartilhado ainda é feita pelo kernel (o `appvm-user` poderia escrever direto no buffer mapeado). Verificado só na nuvem: `cargo xtask test` EXIT=0 (Uefi/Bios Full 134/134, Hardware 10/10, update-test 11 boots); na máquina do usuário ainda não.
2u. **G1 passo 4, degrau 3d (desktop padrão no `compd`) ✅ 2026-12-11:** `gui::prepare` liga o `compd` (ring 3) assim que a sysimg o tem; o desktop padrão passa a ser desenhado por ele e o console da tela é suspenso. `gui.rs` ganhou o modo remoto: `create`/`present`/`term_write`/`destroy` viram `Create`/`Commit`/`Destroy` pela ponte (`compd.rs`, caixa de saída `OUTBOX` esvaziada só fora das travas do kernel); a entrada bruta vai ao `compd` (`input::set_default_sink`: se um processo de teste pega a entrada e sai, ela volta ao compositor) e ele devolve `Deliver` (ponteiro e teclas, que o kernel entrega a apps e terminal via `input::deliver_event`), `Launch`, `PowerOff`, `Frame` (geometria das janelas, ponteiro, contagem de operações desenhadas) e `Verified`. As consultas de geometria dos gates (`window_rect`, `frame_rect`, `hit_test`, `focused`) leem a última foto (`Frame`); `wm_list` usa as janelas do kernel (existem na hora) com ordem/título/foco do compositor. A conferência de pixels (gates `GUI compositor`/`GUI terminal`) agora é feita pelo `compd` logo depois de desenhar (`Commit` com amostras: primeiras 2 janelas-quadros e depois 1 a cada 16), comparando o framebuffer com o conteúdo recebido. Se o `compd` morrer, o motor do kernel reassume (`fallback_local`; **sem gate**). O gate `COMPD ring3` agora usa o compositor já ativo. 134 gates; os 3 antigos de GUI que liam a geometria do motor do kernel passam sem mudança de expectativa. Achados: `running()` segurando a trava da ponte enquanto toma `PROCS` travava o kernel (regra: nenhuma trava da ponte é segurada ao tomar outra; `present` roda com `PROCS`). **Falta:** o `appvm-user` escrever direto no buffer mapeado (hoje o kernel copia app→objeto compartilhado e o `compd` copia objeto→motor), swapchain/fences reais entre app e `compd` (a janela ainda tem um buffer só: o `compd` pode ler um quadro no meio da escrita), gate para `compd` morto, redimensionar/maximizar, API de foco (`wm_focus` ainda só valida a janela), textura de GPU (degrau 4). Verificado só na nuvem: `cargo xtask test` EXIT=0 (Uefi/Bios Full 134/134, Hardware 10/10, update-test 11 boots); na máquina do usuário ainda não.
2r. **G1 passo 4, degrau 3a (memória compartilhada no kernel) ✅ 2026-12-11:** base do compositor em ring 3. Novo objeto `Shared` (`handle.rs`, até 64 MiB, frames próprios, zerados) e syscalls 56 `handle_shared(bytes, direitos)`, 57 `handle_map(handle, prot)` (leitura exige READ; escrita exige WRITE; devolve o endereço na região `mem_map`) e 58 `handle_unmap(addr)`. As páginas levam o bit de PTE BIT_9 (`SHARED_PTE`): `free_address_space` e o desmapeamento não liberam esses frames; quem os devolve é o `Drop` do objeto, quando o último `Arc` (handles + mapeamentos) some. `mem_unmap`/`mem_protect` recusam regiões compartilhadas. Gates `SHARED map` (dois processos ring 3: o escritor grava em duas páginas, o leitor, com handle só de leitura, vê os dados; escrita negada com -13; `handle_unmap` vale uma vez) e `SHARED frames` (sem vazamento nem liberação em dobro). Total de gates: 130. **Falta para o degrau 3:** passar handles `Shared` entre processos pelo IPC, mapear o framebuffer e receber a entrada no compositor em ring 3, empacotar o compositor (`sora-compositor`) como ELF na sysimg e trocar `gui.rs` por ponte (3b/3c). Verificado só na nuvem: `cargo xtask test` EXIT=0.
2q. **G1 passo 4, degrau 2 do ADR-024 ✅ 2026-12-11:** fences e release de verdade em `host-common::gfx::Swapchains`: `commit-fenced(surface, buffer, damage, acquire)` só apresenta quando o fence de acquire é sinalizado (fila em ordem por superfície); ao apresentar, o buffer que saía de exibição é liberado e lido com `poll-release`; fence destruído sem sinalizar = quadro descartado, buffer livre. Fences de CPU (≤ 64 por app): `create-fence`, `signal-fence`, `fence-signaled`, `destroy-fence`. SDK: `gfx::Fence`, `Surface::{commit_fenced, poll_release}`. Conformance `conformance/a1/fence.wat` nas duas edições. Ainda com uma cópia no `commit` e fences só de CPU (os de GPU e o compositor em ring 3 são os degraus 3–4). Verificado só na nuvem: `cargo xtask test` EXIT=0 (Uefi/Bios Full 128/128, Hardware 10/10), `conformance_a1` 8/8.
2p. **G1 passo 4, degrau 1 do ADR-024 ✅ 2026-12-11:** `surface` ganha `create-swapchain(surface, count 2..=4)`, `acquire-next -> option<u32>`, `write-buffer(surface, buffer, offset, data)` e `commit(surface, buffer, damage)`; ABI segue 0.2.0 (aditivo), `present` mantido. Lógica única em `host-common::gfx::Swapchains` (conteúdo do buffer persiste, escrita parcial; o buffer em exibição volta a ficar livre no `commit` seguinte; sem buffer livre = `none`), usada pelo `appvm` (Core) e pelo `sorad` (Linux); SDK: `Surface::{create_swapchain, acquire_next, write_buffer, commit}`. Conformance `conformance/a1/swap.wat` nas duas edições. Ainda **sem fences e sem evento de release** e com uma cópia no `commit` (próximos degraus). Verificado só na nuvem: teste de unidade, `conformance_a1` (7/7), `gates uefi` 128/128.
2o. **Decisão G1/GPU ✅ 2026-12-11:** ADR-024 — buffers de apresentação por handle opaco (direitos `write`/`read`), buffer múltiplo (swapchain 2–4) e fence explícito de acquire/release, no estilo Wayland; `present(pixels)` mantido como atalho. Degraus: shm+release → fences reais → compositor em ring 3 → textura de GPU compartilhada. Só doc; nada implementado.
2n. **G1 passo 3 (kernel) ✅ 2026-12-11:** `core/kernel/src/gui.rs` reescrito sobre `sora_compositor` (roda **dentro do kernel**, ainda não em ring 3): o shell do vibe-wm (barra, lançador Alt+F1/Logo, menu rápido, Alt-Tab, Alt+F4) é a área de trabalho; o app `desktop` (sora-ui) saiu do sysimg e dos gates. Terminais (Grid 80x25) viram janelas; `wm.desktop` mantém um desktop virtual com dono único; `wm_focus` ainda é no-op (o engine não tem API de raise). Teclas HID→evdev em `gui::key` (o shell consome as suas), apps lançados pelo lançador via `input::launch`. Gates novos/alterados: `CONF h1e`, `GUI vibe-wm`, `DESKTOP shell`, `GUI pointer route` adaptado. **Bug achado e corrigido:** `vfs::read` dentro de `gui::create` (com `PROCS` travado) travava a 70/128 de forma intermitente; a lista de apps do lançador agora é lida em `gui::prepare()` fora do lock (chamada em `start` e no selftest). **Verificado só na nuvem:** `cargo xtask test` EXIT=0 (Uefi/Bios Full 128/128, Hardware 10/10); captura interativa do QEMU mostrou o desktop. Pendente: rodar na sua máquina; compositor em ring 3, protocolo vibe-proto→`sora:app`, resize/maximizar, medidores de CPU/mem.
2m. **G1 passo 2 (cola) ✅ 2026-12-10:** novo crate `core/compositor` (`sora-compositor`, `no_std`, testável no host, no workspace e em `cargo xtask test`): envolve o `Engine` do `vibe-wm` com `connect`/`create_window`/`commit` (cópia de pixels no lugar do `Vmo`)/`render`/`drain_events`. 3 testes (Configure + aparece no primeiro commit, quadro de tamanho errado e janela inexistente sem pânico, renderização com papel de parede e moldura) e `examples/preview.rs` (PNG): a moldura real do vibeOS (barra de título 38 px, cantos arredondados, sombra, minimizar/maximizar/fechar, barra flutuante com lançador, medidores, US, relógio) funciona sobre o nosso kernel-free. **Achado:** o shell do vibeOS (barra, lançador, menu rápido, Alt-Tab) é embutido no `Engine` e já é exatamente o visual das capturas; manter o `desktop` próprio exigiria um patch local (`Config::shell` e um tipo de janela de fundo). Decisão pendente do usuário: adotar o shell do vibe-wm (recomendado: some o app `desktop`, nada de patch) ou patchar. Ainda sem kernel: nada mudou no `gui.rs` nem nos gates. Verificado só na nuvem.
2l. **G1 passo 1 ✅ 2026-12-10:** importadas inteiras, com os testes, `vibe-gfx`, `vibe-ui`, `vibe-proto` e `vibe-wm` em `vendor/vibeos/` (ADR-021; fontes e `apps.conf` em `vendor/assets/`), no workspace e em `cargo xtask test`. Rodaram na nuvem sem mudar o código (gfx 58, proto 10, ui ~80, wm ~70 testes ok). Decisões do usuário: compositor em ring 3 com o `vibe-wm` (moldura arredondada, sombra e redimensionar prontos) em vez de restilizar o `gui.rs`; barra e lançador continuam no app `desktop` (sora-ui). Próximo: cola do compositor (superfícies emprestadas da H1 no lugar do `Vmo` do vibeOS; entrada e tempo do kernel), tradução do protocolo `vibe-proto` para a ABI `sora:app` (a ABI dos apps não muda) e aposentar o desenho de janelas do `gui.rs`.
2k. **H1 V1 ✅ 2026-12-10:** teste ponta a ponta com dois apps reais feitos com o SDK, `apps/h1e2e` (produtor) e `apps/h1peer` (consumidor): o produtor cria um arquivo, passa um handle só de leitura (o filho lê, não grava e não consegue repassar) e outro leitura+`transfer` (o filho devolve pelo mesmo canal, e o produtor lê sem poder gravar); no fim o arquivo está intacto. Roda igual nas duas edições: `cargo xtask run-app h1e2e` na Linux Edition (ok) e gate `CONF h1e` no Core em ring 3 (127/127 UEFI e BIOS Full, Hardware 10/10, update-test 11 boots, EXIT=0; na nuvem, não verificado ainda na máquina do usuário). Os dois apps ficam na sysimg mas fora das imagens servidas pela rede. Com isso o H1 (handles de arquivo e superfície com direitos, pelo IPC) fica fechado; GPU como handle ficou como decisão de desenho pendente (cada app tem seu Device de software).
2j. **GUI passo 1 (toolkit + desktop) ✅ 2026-12-10:** novo crate `sdk/sora-ui` (fora do workspace, como o SDK): renderização por software em BGRA8, texto com `fontdue` + Inter Regular/SemiBold (subconjunto latino embutido, licença OFL), ícones vetoriais por traço, temas escuro ("lagoon") e claro, papel de parede com ondas, barra de tarefas flutuante (lançador, botões de janela com sublinhado de destaque, bandeja com layout/relógio/data, desligar) e lançador com busca + grade de apps. O app `desktop` foi reescrito sobre ele: lançador aberto ao iniciar, ordem Terminal/Editor/Paint/Gradiente/Cubo 3D, teclas 1–9, digitação para buscar, setas/Enter/Esc, clique do mouse e botões de janela que trazem para a frente. Medidores de CPU/memória ficam escondidos até existir fonte de dados no ABI. Verificado na nuvem: gate `DESKTOP app` ok, `cargo xtask test` 126/126 (UEFI e BIOS), EXIT=0; prévia em PNG vista (tema escuro). Não verificado na máquina do usuário. Próximo: moldura de janela arredondada no `gui.rs` (ajustar área útil à barra de 48 px + margem 8) e depois Configurações/Arquivos/Editor/Calculadora/Monitor/Sobre.
2i. **H1 passo 4 ✅ 2026-12-10:** superfícies como handles com direitos (`present`=1, `destroy`=2, `transfer`=4) pelo IPC: `ipc.send-surface`/`recv-surface` (WIT, `appvm`, SDK `ipc::send_surface/recv_surface`), regras em `host-common/src/gfx.rs` (`BorrowedTable`, `narrow`, `check_frame`; 1 teste) e mensagem de superfície no `Hub`. Kernel: syscalls 54–55, `Proc.borrowed`; `gfx_present`/`gfx_destroy` aceitam ids emprestados (bit 31) e decidem pelos direitos; ids emprestados são revogados quando o dono é liberado (o id da tarefa pode ser reaproveitado). A janela e a entrada continuam do dono. Só no Core: a Linux Edition devolve "indisponível nesta edição". Conformance `conformance/h1/surf_parent.wat` + `surf_child.wat` (filho presenta, não passa adiante sem `transfer`, destrói só a janela que veio com `destroy`) e gate `CONF h1d` (126/126 Full, 10/10 Hardware, UEFI e BIOS, na nuvem; não verificado ainda na máquina do usuário). Também: as imagens servidas pela rede nos testes (`gen3/gen4/alterada`) agora não levam `aotprobe`, `/conformance`, `/w1` nem os filhos de teste, para encurtar o download no TCG (na máquina do usuário o BIOS Full parou no gate `UPD net`, perto do teto de 90 s; na nuvem passa).
2h. **H1 passo 3c ✅ 2026-12-10:** teste de dois processos: `conformance/h1/xfer_parent.wat` cria um arquivo, passa só a leitura pelo IPC ao filho `xferchild` (`xfer_child.wat`, instalado em `/apps/xferchild`), que lê e vê a gravação recusada. Roda nas duas edições (testes `conformance_h1` do appvm e do sorad) e em ring 3 (gate `CONF h1c`; 125/125 Full, 10/10 Hardware, UEFI e BIOS, na nuvem; não verificado ainda na máquina do usuário). O `Headless` do `appvm` agora compartilha a pasta pessoal entre pai e filho, como o Core.
2g. **H1 passo 3 ✅ 2026-12-10:** handles de arquivo passam entre apps pelo IPC (`ipc.send-handle`/`recv-handle`, direito novo `transfer`=8, direitos só diminuem, o remetente mantém o dele). A mensagem de handle é de tipo próprio no `Hub` (`host-common/src/ipc.rs`: `Grant`, `send_grant`, `try_recv_grant`), então bytes não a forjam; `FileHandles::export/import`. Kernel: syscalls 52–53 (exigem `ipc` e `fs`); `appvm-user`, `sorad`, SDK (`ipc::send_file/recv_file`). Conformance `conformance/h1/transfer.wat` nas duas edições + gate `CONF h1b` (124/124 Full e 10/10 Hardware, UEFI e BIOS, na nuvem; não verificado ainda na máquina do usuário). Decisão: a passagem fica na camada do runtime/hub (igual nas duas edições), não na tabela de handles do kernel, que continua reservada a objetos que não são arquivos (janelas/GPU). Teste entre dois processos reais: ver 2h.
2f. **H1 passo 2b ✅ 2026-12-10:** `sora:app/handle` na ABI (WIT, `core/appvm`, `linux/sorad`, `sora_sdk::file`), com as regras em `host-common/src/handle.rs` (4 testes) e a conformance `conformance/h1/handle.wat` nas duas edições (testes `conformance_h1` do appvm e do sorad + gate `CONF h1`; 123/123 na nuvem). Decisão: os direitos dos apps valem na camada do runtime (iguais no Core e no Linux); a tabela do kernel (passos 1–2) fica para o IPC com passagem de handles (passo 3) e objetos que não são arquivos. Capability: `fs`. ABI continua 0.2.0 (aditiva).
2e. **H1 passo 2 ✅ 2026-12-10:** `handle_open` (syscall 50, exige a capability `fs`, mesmas regras de nome/pasta do `sora:app/fs`; `OPEN_CREATE`) e `handle_size` (51): arquivos da pasta pessoal como handle (`Object::File`; leitura/escrita por deslocamento, hoje lendo e regravando o arquivo inteiro). Gates `HANDLE ring3` (programa em código de máquina chama as syscalls 44–51 de ring 3), `HANDLE file`, `HANDLE open cap` (122/122 na nuvem). Correção de rumo: **não existem fds WASI de arquivo** (a ABI `sora:app/fs` é por caminho, arquivo inteiro; objetos do host são ids `u32`, ADR-009), então o passo "fd do WASI sobre handle" vira: expor `handle` ao app por uma interface nova `sora:app/handle` (passo 2b). **Correção (travamento visto na máquina do usuário, BIOS Full):** `handle_read/write/size` faziam E/S de disco com o lock de `PROCS` seguro; agora só o `Arc` do objeto sai da tabela e a E/S roda fora do lock (regra: nunca fazer E/S de disco dentro de `with_current`/`with_handles`). O gate `AOT perf` agora soma 3 execuções e exige 1,5x (a medição de 1 execução oscilava perto de 2x).
2d. **H1 passo 1 ✅ 2026-12-10:** `core/kernel/src/handle.rs`: tabela de handles por processo (direitos READ/WRITE/DUP/TRANSFER; `dup` só diminui e exige DUP; época no número, então handle fechado não volta a valer; 256 por processo) e syscalls 44–49 (`handle_blob/dup/close/info/read/write`, objeto de teste `Blob`). Gates `HANDLE rights`, `HANDLE dup`, `HANDLE close` (119/119 na nuvem), testados direto na tabela, ainda não de ring 3. Decisão: handles convivem com os fds do WASI (fd = visão de um handle). Próximo: passo 2 (arquivos do VFS como objeto; fd do WASI sobre handle).
3. **F1** (adaptar o `vibe-fs`; parte 1 feita em 2026-12-09: importado em `vendor/vibeos/fs`, testes passam em stable na nuvem; falta integrar e o gate `FS powercut`, que dependem da V0), **H1** (handles no modelo da `vibe-abi`), **V1** (testes ponta a ponta),
   **G1** (compositor fora do kernel com `vibe-wm`/`vibe-gfx`/`vibe-proto`). Bibliotecas do vibeOS: ADR-021.

2v. **G1 passo 4, degrau 3e (buffer mapeado com fences) ✅ 2026-12-11:** o app escreve direto em buffers compartilhados com o `compd`, sem cópia no kernel. (1) Kernel↔`compd` com vários buffers: `Commit{buffer}` / `Released{buffer}`; sem buffer livre só o quadro mais recente espera (`latest`), no máximo 2 com o compositor (gate `COMPD fences`). (2) `Swapchains` (host-common) aceita memória da plataforma (`BufMem`, `create_external`, `pump_external`, `release`): o buffer apresentado fica com o compositor e o anterior só volta a `Free` quando foi substituído **e** lido (release explícito); fences de acquire continuam valendo. (3) Syscalls 63 `swap_create` (kernel cria N objetos `Shared` e manda ao `compd` com `Rebuffer`), 64 `swap_commit`, 65 `swap_poll` (alimentado por `Released`); `appvm-user` mapeia os buffers (`MappedBuf`) e o `appvm` ganhou hooks no `Platform`; sem `compd` (ENOSYS) cai no armazenamento próprio. O `compd` converte RGBA→ARGB ao ler. O último quadro é lido da memória compartilhada no fim do processo para `Finished.frames`. (4) Conformance `swap.wat`/`fence.wat` esperam o release em laço limitado (assíncrono na Core; a Linux Edition libera na 1ª tentativa). Novo gate `SWAP mapped` (≥4 quadros sem cópia; `GUI compositor` confere os pixels). 136 gates. **Falta:** redimensionar/maximizar, `wm_focus` real, textura de GPU (degrau 4), release por evento em vez de `poll`. Verificado só na nuvem: `cargo xtask test` EXIT=0 (Uefi/Bios Full 136/136, Hardware 10/10, update-test); na máquina do usuário ainda não.

2w. **G1 passo 4, degrau 3f (gate do `compd` morto) ✅ 2026-12-11:** novo gate `COMPD fallback` (o último dos gates de GUI): abre uma janela, confere na tela, mata o `compd` com `process::kill` (sem o `Quit`), espera `gui::poll_compositor` mostrar que o kernel assumiu (`fallback_local`) e confere que o motor do kernel desenha o próximo quadro (verde ocupando a janela). Pula no modo interativo (não troca o desktop do usuário). Junto: swapchain mapeado sobrevive à morte do `compd` — `swap_commit` copia o buffer para o motor do kernel e `swap_poll` devolve ao app os buffers que estavam com o compositor (`MappedSwap.outstanding`); o caso mapeado ganhou gate no item 2x. 137 gates. Verificado só na nuvem: `cargo xtask test` EXIT=0 (Uefi/Bios Full 137/137, Hardware 10/10); na máquina do usuário ainda não.

2x. **G1 passo 4, degrau 3g (gate do swapchain mapeado com o `compd` morto) ✅ 2026-12-11:** novo app só do Core `conformance/a1/swaploop.wat` (64×64, swapchain de 2 buffers): 30 quadros pelo `compd`, espera uma tecla, mais 30 quadros (o último verde). O gate `COMPD fallback mapped` (dentro de `g1_fallback`, que agora cobre os dois casos com uma só morte do `compd`) confere: 30 quadros pelo compositor antes da morte, vermelho na tela (e nada de azul), o app termina `Ok` com 60 presents e último pixel verde. **Bug achado pelo gate:** o `compd` trocava R e B nas janelas mapeadas (os bytes da superfície já são BGRA = `0xAARRGGBB` em little-endian); a conferência por amostras não pegava porque comparava com a própria conversão. Corrigido; a checagem de cor real na tela é o que protege. Anotação: uma rodada de `gates uefi` travou no boot logo após `PCI enum` (24/138) e não se repetiu; não investigado. 138 gates. Verificado só na nuvem: `cargo xtask test` EXIT=0 (Uefi/Bios Full 138/138, Hardware 10/10); na máquina do usuário ainda não.

2y. **G1 passo 4, degrau 4a (textura de GPU direto no buffer do compositor) ✅ 2026-12-11:** `webgpu.present(textura, superfície)` não clona mais a textura nem passa pelo `surface.present`: o `appvm` cria sozinho um swapchain de 2 buffers compartilhados com o `compd` (se a plataforma tiver memória compartilhada), espera um buffer livre (release do compositor), grava os pixels BGRA direto nele por pedaços de 4 KiB (`Device::write_texture_bgra`, sem cópia inteira) e entrega pelo caminho de fences/release do degrau 3e. Sem memória compartilhada (Linux Edition, sem `compd`) cai na cópia de antes. O kernel recusa `surface.present` legado numa superfície com swapchain compartilhado (erro explícito em vez de descartar). Gate novo `GPU mapped` (o triângulo da A5 chega ao compositor pelo swapchain); `GPU sw-triangle`, `CONF a5` e `GPU demo` (cubo) passam pelo caminho novo. 139 gates. **Limite honesto:** a GPU ainda é por software dentro do app (ADR-017), então isto **não** é textura de GPU compartilhada de verdade (o Device continua no app, a textura continua memória de CPU do app e há uma cópia textura→buffer compartilhado). A textura compartilhada real exige o Device fora do app (ADR próprio com a GPU de hardware/Venus). Verificado só na nuvem: `cargo xtask test` EXIT=0 (Uefi/Bios Full 139/139, Hardware 10/10); na máquina do usuário ainda não.

## Problemas conhecidos / dívidas
- virtio: INTx compartilhado (sem MSI-X); bounce buffer em todo I/O (uma cópia extra);
  um disco = uma requisição por vez (o lock é mantido durante o I/O).
- Rede: sem IPv6.
- `BLK` é um `Mutex<Vec<_>>`: um I/O longo segura o lock (ok com preempção, mas serializa).
- Escalonador: sem prioridades; quantum = 1 tick (10 ms); só 1 CPU.
- Heap: cresce mas nunca devolve páginas ao sistema.
- Entrada: só teclado (sem mouse/ponteiro ainda); virtio-input por polling no `inputd` (1 tick);
  mapa HID parcial (letras, dígitos, Enter/Esc/Backspace/Tab/espaço, setas); foco = janela mais nova.
- Compositor: no kernel, desenho pixel a pixel (lento em telas grandes), sem damage parcial,
  `present` copia 2× (usuário→kernel, kernel→janela); some com o console da tela ao ativar.
- PS/2 ausente em hardware real faz o gate `KBD ps2` falhar (ok no QEMU).
- Calibração depende do PIT; máquinas sem PIT precisarão de HPET/TSC.
- Tempo: TSC suposto invariante; RTC lido só no boot (sem NTP); fuso sempre UTC.
- RNG: sem RDRAND a semente é fraca (TSC+RTC); sem reseed periódico.
- WASI: sem stdout/stderr/arquivos WASI (usamos `sora:app/term`/`fs`, ADR-011).
- rescue: FAT32, ext2/3/4 e NTFS, só leitura (sem replay de journal/`$LogFile`; ext4 sem
  `inline_data`/`meta_bg`/criptografia; NTFS sem arquivos comprimidos/criptografados); leitura sem cache (um
  setor por chamada, lento em arquivos grandes).
- fs: só nomes 8.3 minúsculos; pasta pessoal compartilhada por todos os apps com `fs`.
- Terminal do Core: só teclado US; sem cores/escapes ANSI; sem histórico; shell interativo só no
  `cargo xtask qemu` (depois dos gates).
- proc: só síncrono (sem jobs em segundo plano, pipes ou redirecionamento).
- FAT32: só nomes 8.3, sem cache, API de arquivo inteiro; `DATA` serializa todo acesso a `/data`.
- `appvm`: só mundos planos (ADR-008). Apps rodam em ring 3 (C5d-2); a
  conformance A0 da C4 continua em ring 0 por teste (a A1 roda em ring 3).
- Processos: syscalls com IF desligado; `input_read` copia a entrada inteira; entradas P4 do kernel criadas
  depois de um processo não aparecem nele; SMEP/SMAP dependem da CPU (no QEMU, `-cpu qemu64,+smep,+smap`).
