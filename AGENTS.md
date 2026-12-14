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
   (sem syscalls, sem dependências) podem entrar inteiras, com os testes delas, em `vendor/vibeos/<nome>`,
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
libs/ui/       sora-ui       desenho 2D dos apps: Canvas, fontes, tema, ícones (testável no host)
libs/appkit/   sora-appkit   lógica e desenho dos apps de janela (calc, clock, files, editor, monitor,
                             notes, photos, settings, gradient), trait Host, widgets; glue.rs liga ao sdk
vendor/vibeos/               bibliotecas puras do vibeOS (fs, gfx, proto, ui, wm), ADR-021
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

Bibliotecas puras (`libs/*`, `vendor/vibeos/*`) nunca fazem syscalls: o código de cola (kernel, `user/*`, apps,
sorad) alimenta eventos e tempo. Isso as mantém testáveis no host — mantenha assim. Os crates cujo alvo não é o
host (`kernel`, `user/*`, `libs/sdk`, `libs/ui`, `libs/appkit`, `apps/*`) ficam em `exclude` no `Cargo.toml`
raiz e são compilados pelo `xtask` ou por `cargo` dentro da própria pasta.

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

- **Kernel** monolítico pequeno com política no espaço do usuário. SMEP, SMAP e W^X ligados. SMP com
  escalonador por CPU. Ordem de locks em `docs/kernel.md`.
- **Processos em ring 3**: o runtime de apps (`appvm` com wasmi; `appvm-aot` com wasmtime para `.cwasm`
  da sysimg) e o compositor (`compd`). Combustível limita cada app; trap, capability negada ou combustível
  esgotado derrubam só o app.
- **Syscalls**: tabela em `kernel/src/process/syscall.rs` (hoje até 72; a próxima livre é a 73).
  Wrappers de ring 3 em `user/appvm/src/sys.rs`.
- **Handles** (H1): número opaco por processo com direitos `READ`, `WRITE`, `DUP`, `TRANSFER`;
  `handle_dup` só reduz direitos.
- **Armazenamento**: raiz imutável na sysimg assinada (boot A/B com rollback, atualização por `http://`
  conferida pela assinatura); `/data` em vibe-fs com a pasta pessoal em `/data/home` (nomes UTF-8 longos,
  ADR-026). Árvore vista pelos apps via `sysinfo`: `/`, `/bin`, `/data`, `/data/home` (só esta gravável).
- **Rede**: virtio-net com pilha própria (`docs/network.md`).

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

- Pixels BGRA8 sem preenchimento de linha; `present(damage)` só com os retângulos que mudaram. Regras
  (limites, validação) em `libs/host-common/src/gfx.rs`, iguais nas duas edições.
- O shell gráfico (janelas, barra, lançador) é app WASM ou processo de ring 3, nunca código do kernel.
- Backend por software é **permanente**: resgate precisa funcionar em qualquer máquina. Vulkan nunca é
  exposto a apps (ADR-003).

## Linux Edition

`linux/sorad`: wasmtime, mesma ABI e mesma conformance. Hoje headless; compositor Smithay e
wgpu/Vulkan vêm nas fases L1–L5 (`docs/linux-edition.md`).

## Comandos

```sh
cargo xtask test                          # tudo: host + gates UEFI/BIOS + hardware + update-test (≈ 20 min)
cargo xtask gates uefi                    # só os gates do Core em UEFI (≈ 4 min); `all` = UEFI + BIOS
cargo xtask gates hw                      # modo hardware, conferido por kernel/gates-hw.txt
cargo xtask qemu uefi                     # Core com janela; depois dos gates abre o shell
cargo xtask hw                            # Core como num PC comum (docs/hardware.md)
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
