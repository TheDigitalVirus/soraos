# AGENTS.md — guia para agentes (humanos ou IA) no SORAOS

SORAOS (Stellar Orbital Rust Atomic OS) é um sistema operacional **WASM-native**: toda aplicação é um
componente WebAssembly, e **o produto é a ABI de apps** (`wit/`), não o kernel. Duas edições rodam os
mesmos `.wasm`: a **Linux Edition** (`linux/`, uso real) e o **Core** (`kernel/` + `libs/` + `user/`, kernel próprio em Rust
`no_std` para x86_64, plataforma de resgate e utilitários). Apps usam WebGPU (`sora:app/webgpu`), nunca
Vulkan direto: Vulkan é só backend. Fora do escopo: navegador Servo, compatibilidade com binários Linux.

Este arquivo vale para todos os colaboradores. Se o código e este arquivo divergirem, os dois são
corrigidos na mesma mudança. **Leia primeiro `docs/STATUS.md`** (onde estamos, próximo passo) e só depois
o doc da área que a tarefa toca.

## Regras de ouro (não negociáveis)

1. Nenhum app depende de nada fora de `wit/`. Interface nova = WIT versionado + app em `conformance/` +
   implementação nas **duas** edições.
2. Nada entra numa edição se quebrar a conformance da outra.
3. Core: **só entra o que roda no boot padrão e tem gate** em `kernel/gates.txt`. Módulo sem uso é apagado,
   não comentado. Nada de stub "para depois".
4. Um subsistema por vez, portado à mão e entendido. Nunca copiar em bloco de MOROS/KPIO/KnoxOS (ver
   `docs/references.md`). Manter cabeçalhos de licença. Exceção (ADR-021): **bibliotecas puras do vibeOS**
   (sem syscalls, sem dependências) podem entrar inteiras, com os testes delas, em `libs/<nome>`,
   mantendo o `LICENSE` (MIT) e registrando a origem e cada mudança local no `README.md` da pasta. Kernel,
   drivers e programas do vibeOS: só leitura e porte à mão.
5. `// SAFETY:` em todo `unsafe`. Laços de espera em hardware sempre com limite.
6. Sem percentuais de prontidão. Status = gates + conformance verdes.
7. Decisão grande → ADR em `docs/adr/README.md`.
8. Nada é entregue sem `cargo xtask test` verde **rodado por quem implementou**, com o resumo
   (`target/soraos/report.txt`) anexado (plano v3, ADR-020).
9. Bibliotecas puras (formatos, protocolos, sistema de arquivos, parsers, lógica de apps) não fazem
   syscalls e têm testes no host.
10. Código novo não espera por tick em laço: espera em sinais ou interrupções. Autoridade só por handle
    com direitos.
11. Código nativo (`.cwasm`) só de dentro da `sysimg` assinada.

## Layout

```
kernel/        sora-kernel   o kernel do Core (x86_64-unknown-none, crate fora do workspace principal);
                             kernel/gates.txt e gates-hw.txt são os gates esperados no boot
libs/host-common/ sora-host-common  manifesto + capabilities, regras de fs/handles/IPC/gfx/settings/sysinfo
                             e formatos de fio (no_std; usado pelas 2 edições)
libs/appvm/    sora-appvm    runtime de apps do Core: wasmi + ABI canônica + wire; feature `aot` = wasmtime
                             sem std (puro, testável no host)
libs/compositor/ sora-compositor  motor do compositor e lançador (puro, testável no host)
libs/gpu/      sora-gpu      GPU por software: WGSL via naga, interpretador, rasterizador (appvm e sorad)
libs/sysimg/   sora-sysimg   formato da sysimg v2 (assinada, ed25519) e boot A/B (kernel + xtask)
libs/aotcfg/                 configuração AOT dos apps (W1, ADR-022)
libs/fat32/, ext4/, ntfs/, parts/   leitura de discos para resgate (no_std, testados no host)
libs/sdk/      sora-sdk      SDK Rust para apps: bindings wit-bindgen + wrappers por interface
libs/ui/       sora-ui       widgets retidos (no_std) e, com a feature `kit`, o desenho 2D dos apps (`sora_ui::kit`: Canvas, fontes, tema, ícones)
libs/appkit/   sora-appkit   lógica e desenho dos apps de janela (calc, clock, files, editor, monitor,
                             notes, photos, settings, gradient), trait Host, widgets; glue.rs liga ao sdk
libs/fs, gfx, proto, ui, wm  bibliotecas puras vindas do vibeOS (`sora-fs`, `sora-gfx`, `sora-proto`, `sora-ui`, `sora-wm`), ADR-021 e ADR-040
libs/abi/      sora-abi      números das syscalls, erros, direitos e limites (kernel e user-space), ADR-043
libs/rt/       sora-rt       runtime dos processos nativos de ring 3 (syscalls, heap, entrada, panic), ADR-044
libs/crypto, http  sora-crypto e sora-http, vindas do vibeOS (só testes no host), ADR-043
libs/app       sora-app      cola de apps nativos com o compositor; só `convert`/`format` ligados, resto na feature `native` (ADR-045)
libs/fdt, html, json, agent, net, ssh   crates reservados (só `Cargo.toml` e `lib.rs`), ADR-040
boot/efi/      sora-boot-efi carregador UEFI (reservado)
user/appvm/                  o runtime como processo de ring 3 (/sys/bin/appvm; appvm-aot para .cwasm)
user/compositor/             compd: o compositor como processo de ring 3
user/aot/                    sonda AOT em ring 3 (W1)
apps/<nome>/                 apps (wasm32-unknown-unknown → componente) + app.toml (abi, capabilities)
wit/sora-app/                ABI sora:app (WIT); versão e interfaces em docs/abi.md
conformance/<id>/            apps de teste da ABI (.wat + README), rodados nas duas edições
linux/sorad/                 runtime da Linux Edition (wasmtime), hoje headless
assets/rootfs/               conteúdo da sysimg (/etc/…)
assets/keys/                 chave de teste da sysimg (e como usar uma de release)
fuzz/                        fuzzing dos parsers (sora-fuzz)
xtask/                       build, imagens, QEMU, gates, apps, servidores de teste
docs/                        arquitetura, roadmap, ADRs, status e um doc por área
```

Bibliotecas puras (`libs/*`) nunca fazem syscalls: o código de cola (kernel, `user/*`, apps,
sorad) alimenta eventos e tempo. Isso as mantém testáveis no host — mantenha assim. Os crates cujo alvo não é o
host (`user/appvm`, `user/compositor`, `user/aot`, `libs/sdk`, `libs/appkit`, `apps/*`) ficam em `exclude` no
`Cargo.toml` raiz e são compilados pelo `xtask` ou por `cargo` dentro da própria pasta. O `kernel` é membro do
workspace (perfis no raiz), mas só compila para `x86_64-unknown-none`; `default-members = ["xtask"]`, então
`cargo test` na raiz roda só o xtask: use `-p <crate>` ou `--workspace`.

Doc por área: `abi.md` (ABI, manifesto, como adicionar interface) · `kernel.md` · `drivers.md` ·
`gui.md` · `storage.md` · `network.md` · `hardware.md` · `linux-edition.md` · `testing.md` ·
`architecture.md` · `roadmap.md` · `references.md`.

## Plataforma (Core)

- x86_64, boot UEFI e BIOS pelo crate `bootloader` (imagens de disco; não há ISO). QEMU nos gates:
  `-m 512M -smp 4`, `qemu64,+smep,+smap,+rdrand`.
- Dispositivos: serial COM1 (opcional: sem ela o boot não trava), framebuffer do firmware, PS/2,
  virtio-blk, virtio-net, virtio-keyboard/tablet, NVMe e AHCI (somente leitura), xHCI (teclado USB,
  pendrive, hubs). Modo hardware (`cargo xtask hw`): sem virtio, `/sys` do ramdisk, `/data` na memória
  (`docs/hardware.md`).
- Discos nos gates: sysimg A/B, dados (vibe-fs), atualização, conformance (NVMe), resgate (AHCI),
  pendrive (USB). Detalhes em `docs/storage.md`.

## Arquitetura do Core

Kernel monolítico pequeno (drivers no kernel; política no espaço do usuário). Detalhes e histórico por fase em
`docs/kernel.md`, `docs/drivers.md`, `docs/storage.md` e `docs/network.md`.

- **Memória**: páginas de 4 KiB. Metade alta: kernel, pilha, memória física e framebuffer (o `bootloader` decide;
  `dynamic_range_start = 0xFFFF_8000_0000_0000`). Metade baixa: regiões fixas do kernel (heap `0x4444_0000_0000`,
  MMIO `0x5555_0000_0000`, pilhas de tarefas `0x6666_0000_0000`) e, por processo, a entrada P4 1
  (`0x80_0000_0000..0x100_0000_0000`) privada. Frames por bitmap (`mm/frame.rs`); heap global crescente (16 MiB
  iniciais, até 1 GiB). **W^X em tudo** (`mm/wx.rs`: `EFER.NXE` + `CR0.WP`; NX em toda folha gravável; ELF com página
  gravável e executável é recusado). **SMEP/SMAP** ligados; acesso a memória de usuário só dentro de
  `arch::cpu::user_access` (`copy_from_user`/`copy_to_user`).
- **Escalonamento**: preemptivo, por CPU (SMP: BSP + APs da MADT), uma tarefa atual por CPU sob o lock `SCHED`
  (sempre com IF=0). Round-robin com afinidade; só o tick do BSP avança `apic::ticks` e acorda quem dorme; IRQs vão
  para o BSP. Estado SSE/FPU salvo por tarefa (o kernel segue soft-float). Pilhas de kernel com guard page.
  Invariantes (`ON_CPU`, `woken`, `tlb_gen`) em `docs/kernel.md`.
- **Locks**: tudo que tarefas e syscalls dividem é `sync::IrqMutex` (desliga interrupções enquanto preso). Ordem:
  heap → `MAPPER` → `FRAMES`; quem segura `MAPPER`/`FRAMES` não aloca no heap. Locks segurados durante uma espera
  (disco, USB, `/data`) usam `try_lock` + `sched::yield_now`. O handler do timer não aloca nem mapeia memória.
- **Processos em ring 3**: ELF64 PIE estático (`process/elf.rs`), espaço de endereçamento próprio, heap pelo
  `mem_grow`, `mem_map`/`mem_protect`/`mem_unmap` para o AOT (W e X juntos são recusados). Falha em ring 3
  (#PF/#GP/#UD) derruba só o processo. Programas: o runtime de apps (`appvm` com wasmi; `appvm-aot` com wasmtime
  para `.cwasm` da sysimg) e o compositor (`compd`). Combustível limita cada app; trap, capability negada ou
  combustível esgotado derrubam só o app.
- **Objetos e handles** (H1): número opaco por processo (`época << 32 | índice + 1`) com direitos `READ`, `WRITE`,
  `DUP`, `TRANSFER`; `handle_dup` só reduz direitos; fechar invalida o número para sempre. Objetos: `Blob` (teste),
  `File` (pasta pessoal) e as pontas de canal do IPC (`process::IPC`, regras de `host_common::ipc`; as pontas de um
  processo fecham em `set_exit`).
- **Syscalls**: `int 0x80`, número em `rax`, argumentos em `rdi/rsi/rdx/r10/r8`, resultado em `rax` (negativo = erro;
  a mensagem fica em `last_error`). Tabela em `kernel/src/process/syscall.rs` (hoje até 72; a próxima livre é a 73);
  wrappers de ring 3 em `user/appvm/src/sys.rs`. Ponteiros validados página a página antes de copiar. O kernel
  guarda as capabilities do manifesto e as confere em cada syscall, mesmo que o runtime falhe (gate `SYS cap check`).
- **Armazenamento**: raiz `/sys` imutável na sysimg assinada (ed25519, boot A/B com rollback; atualização por
  `http://` conferida pela assinatura); `/data` em vibe-fs/FAT32 (`sora-fat32`), pasta pessoal em `/data/home`
  (nomes UTF-8 longos, ADR-026). Árvore vista pelos apps via `sysinfo`: `/`, `/bin`, `/data`, `/data/home` (só esta
  gravável). O kernel **só escreve em discos autorizados**; discos reais são lidos por `sora:app/storage`, somente
  leitura, e o resgate (`rescue`) monta FAT32, ext4 e NTFS dentro do app.
- **Rede** (`kernel/src/net/`): virtio-net + smoltcp (IPv4, DHCP, TCP, UDP, DNS, ICMP), sob um `Mutex`; tarefa `netd`
  acordada pela IRQ ou pelo prazo do smoltcp. `http_get` só `http://` (sem TLS, sem chunked); a confiança da
  atualização vem da assinatura. Funções bloqueantes nunca dormem com o lock.
- **Tempo e aleatório**: TSC calibrado no boot (sem TSC utilizável, ticks de 10 ms); relógio de parede = RTC (UTC)
  + monotônico. `rng.rs`: semente RDRAND + TSC + RTC, SHA-256 em modo contador com troca de chave a cada pedido.
- **Drivers** (`kernel/src/drivers/`): serial, framebuffer do firmware, PS/2, virtio (blk, net, input), AHCI, NVMe,
  xHCI (teclado, pendrive, hubs). Numeração única de discos em `drivers/block.rs`; DMA em `drivers/dma.rs`.

## Apps e ABI

- Fluxo: `cargo xtask app <nome>` compila e gera o componente; o host lê o `app.toml`
  (`host_common::Manifest`), valida ABI e capabilities e chama `run`. Imports `sora:*` checam a
  capability a cada chamada.
- App de janela novo: lógica e desenho em `libs/appkit/src/<app>.rs` (com testes no host), crate em
  `apps/<nome>/` com `include!("../../../libs/appkit/glue.rs")` e `run_window(…, Caps{…})`; incluir
  no `exclude` do `Cargo.toml` raiz, em `sysimg_files()` (`xtask/src/core.rs`), nos dois lançadores
  (`LAUNCHER` em `libs/compositor/src/lib.rs` e `LAUNCH` em `apps/desktop/src/lib.rs`) e um gate
  `APP <nome>` no `selftest.rs`.
- Interface nova: seguir "Como adicionar uma interface/capability" em `docs/abi.md` (regra 1).

## Gráficos e UI

- Formato de pixel: BGRA8 sem preenchimento de linha; `present(damage)` só com os retângulos que mudaram. Regras
  (limites `MAX_SURFACES` 16 e `MAX_DIM` 8192, validação) em `libs/host-common/src/gfx.rs`, iguais nas duas edições.
- Caminho de um quadro no Core: app → `appvm` (ring 3) → syscall `gfx_present` → o kernel copia e valida
  (`host_common::gfx::Surfaces`, por processo) → compositor (`compd`, processo de ring 3) → framebuffer. O compositor
  trabalha por dano: só os retângulos alterados são recompostos e enviados.
- O shell gráfico (janelas, barra, lançador, `apps/desktop`) é app WASM ou processo de ring 3, nunca código do
  kernel. As janelas são geridas por `wm_*` (syscalls 35–38: janelas, foco, tela, área de trabalho).
- `libs/ui` e `libs/appkit` são computação pura (sem syscalls, sem globais): testadas e medidas no host; o
  desenho dos apps de janela vive em `libs/appkit`, o compositor em `libs/compositor`.
- Entrada: PS/2, virtio-input e teclado USB viram usos HID (`host_common::keys`); a tarefa `inputd` entrega ao
  processo da janela em foco (fila de até 256 eventos). Layouts US e ABNT2 (com teclas mortas) no terminal e nos apps.
- GPU: `wasi:webgpu` é a interface dos apps; o backend por software (`libs/gpu`: WGSL via naga, interpretador,
  rasterizador) é **permanente** (resgate precisa funcionar em qualquer máquina); Vulkan nunca é exposto a
  apps (ADR-003).

## Terminal e linha de comando

- O terminal é uma janela com grade 80×25 por processo, aberta na primeira escrita; redesenha só as linhas sujas e
  interpreta ANSI (`ESC[2J`, `ESC[H`, `ESC[l;cH`, `ESC[K`, `ESC[7m`/`ESC[0m`, `ESC[?25l/h`).
- Syscalls de terminal (17–19, 24): `term_write`, `term_read_line` (bloqueia dormindo; `-2` = fim), `term_size`,
  `term_read_key`. Exigem a capability `term`.
- Filhos de `proc.run`/`proc.spawn` escrevem no terminal do pai (`term_owner`); profundidade ≤ 4; apps em
  `/sys/apps/<nome>`.
- Boot interativo (`cargo xtask qemu`): depois dos gates o kernel abre o desktop e desliga o QEMU quando ele termina.

## Linux Edition

`linux/sorad`: wasmtime, mesma ABI e mesma conformance. Hoje headless; compositor Smithay e
wgpu/Vulkan vêm nas fases L1–L5 (`docs/linux-edition.md`).

## Comandos

```sh
cargo xtask test                          # tudo: host + gates UEFI/BIOS + hardware + update-test (≈ 20 min)
cargo xtask gates uefi                    # só os gates do Core em UEFI (≈ 4 min); `all` = UEFI + BIOS
cargo xtask gates hw                      # modo hardware, conferido por kernel/gates-hw.txt
cargo xtask perf [uefi|bios]               # tempo até o primeiro quadro e RAM em uso (boot real, sem gates)
cargo xtask qemu uefi                     # Core com janela; depois dos gates abre o shell
cargo xtask hw                            # Core como num PC comum (docs/hardware.md)
cargo xtask desktop                       # só para ver: sem gates, direto no desktop, /data persistente
cargo xtask app <nome>                    # compila um app
cargo xtask run-app <nome> [-- args]      # roda um app no sorad (ex.: hello, shell, cube -- 5 --frames DIR)
cargo xtask run-app disks --disk X.img    # discos/partições de uma imagem (somente leitura)
cargo xtask update-test                   # 11 boots sobre um disco A/B (atualização, recusas, rollback)
cargo xtask fuzz all 20000                # fuzzing longo dos parsers
cargo xtask venus-probe                   # o QEMU desta máquina dá Venus? (WSL2; abre janela)
cargo test -p sora-host-common -p sora-appvm -p sorad -p xtask -p sora-fat32   # unit + conformance
cargo test -p sora-ext4 -p sora-ntfs -p sora-parts -p sora-fuzz -p sora-gpu   # resgate, fuzz curto, GPU
(cd libs/appkit && cargo test)        # apps de janela no host
(cd libs/compositor && cargo test)        # compositor no host
```

Toolchain: nightly fixado em `rust-toolchain.toml` (o crate `bootloader` exige), alvos
`x86_64-unknown-none` e `wasm32-unknown-unknown`. QEMU e OVMF são necessários para o Core.

## Convenções

- Documentação, comentários e mensagens ao usuário em **português**; identificadores em inglês.
- Rust 2024, `rustfmt` com os padrões, `cargo clippy` limpo. Módulos pequenos, com o nome do que possuem.
- Log do kernel por `kprint!`/`kprintln!` (serial + framebuffer) e marcadores de teste por `gate`; nunca escrever
  direto na COM1 fora de `serial.rs`. Nas libs `no_std` puras não há log: devolva o erro.
- Commits: `<área>: <o quê>` (ex.: `kernel/mm: alocador de frames por bitmap`).
- Lógica do Core que não depende de hardware vai em crate `no_std` separado e testável no host.
- Crates do kernel: poucas dependências; `x86_64` **sem** a feature `nightly`, com `instructions` +
  `abi_x86_interrupt`.
- Erros são valores; o kernel só entra em pânico por invariante quebrada, nunca por entrada de app.
- Comentários explicam o porquê (peculiaridade de hardware, invariante), não o que a próxima linha faz.
- WIT: `list`, `from` e nomes iguais a records são inválidos; use `%list`, `source`/`target` e nomes
  distintos (`volume-info`, `snapshot`).

## Trabalhando aqui como agente

- Leia `docs/STATUS.md`, o doc da área e o código de que depende antes de escrever. Não re-arquitete fora
  da tarefa; se a tarefa conflitar com a realidade, diga no relatório em vez de improvisar.
- Teste no QEMU você mesmo (sempre com tempo limite). Se o ambiente não tiver QEMU/nightly, diga o que
  foi verificado onde e marque em `docs/STATUS.md` o que falta verificar na máquina do usuário.
- Termine com um relatório curto: o que funciona (e como foi verificado), o que não funciona, APIs
  públicas novas e surpresas sobre o QEMU/plataforma.

## Definição de pronto (por mudança)

- [ ] `cargo xtask test` verde (ou, no mínimo, os testes da área tocada, dizendo isso).
- [ ] Gate/conformance novo para o comportamento novo.
- [ ] `docs/STATUS.md` (fase, gates, próximo passo, onde foi verificado) e `CHANGELOG.md` atualizados;
      doc da área, se mudou; ADR, se a decisão é grande.
