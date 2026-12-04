# Gráficos e GUI

Estado: **A1b/C6** — ABI `surface`/`input` (0.2.0, ADR-009) nas duas edições.
Linux Edition: **headless** (L1 trará Smithay + Vulkan). Core: compositor por
software no framebuffer (`core/kernel/src/gui.rs`) e teclado via `inputd`.
As regras (limites, validação de `present`) ficam em `host-common/src/gfx.rs`,
iguais nas duas edições.

## Decisões
- Apps desenham por duas interfaces da ABI:
  - `sora:gfx` (A1): superfície 2D em memória compartilhada + `present(damage)`.
    Funciona em qualquer backend, inclusive software.
  - `wasi:webgpu` (A5): GPU segura para código não confiável.
- **Vulkan é só backend** (ADR-003). Nunca exposto a apps.
- O shell gráfico (janelas, barra, lançador) é um **app WASM** (A4), não código
  do kernel. Lição do KnoxOS: GUI no kernel cresce sem controle.
- Backend por software é **permanente**, não provisório: plataforma de resgate
  precisa funcionar em qualquer máquina.

## Por edição
| | Linux Edition | Core |
|---|---|---|
| Compositor | Rust, Smithay, render Vulkan (L1) | software no kernel ou serviço (C6) |
| `sora:gfx` | superfície → textura | superfície → blit no framebuffer |
| `wasi:webgpu` | wgpu sobre Vulkan/Mesa (L4) | rasterizador sw (C7) → Venus em VM (C8) |
| Entrada | libinput/evdev | PS/2, virtio-input, USB HID (C10) |

## ABI (ver `abi.md` e `wit/sora-app/world.wit`)
- `surface.create(title, w, h) -> result<u32, string>`, `present(id, pixels,
  damage) -> result<_, string>`, `destroy(id)`. BGRA8, sem preenchimento de linha.
- `input.poll() -> option<event>`; `event { kind, surface, code, x, y }`,
  `kind` ∈ key-down/up, pointer-move/down/up, close.
- Limites e validações iguais nas duas edições: `MAX_SURFACES` 16, `MAX_DIM` 8192.

## Linux Edition (A1a, headless)
`sorad` guarda o último quadro de cada superfície (`RunOutcome::frames`);
`sorad run <app> --frames DIR` grava PPMs. Eventos podem ser injetados
(`Runtime::run_with_events`) — usado pela conformance A1.
Ex.: `cargo xtask run-app gradient --frames target/frames`.

## Core (C6)
Caminho de um quadro: app → `appvm` (ring 3, `Platform = Syscalls`) →
syscall `gfx_present` → kernel copia e valida (`host_common::gfx::Surfaces`,
por processo) → `gui::present` → framebuffer.
- **Compositor (`gui.rs`)**: cada superfície vira janela com borda e barra de
  título (fonte do console), em cascata (8 posições). A primeira janela suspende
  o console da tela (`fb::suspend_console`; o log segue na serial). Foco = janela
  mais nova. `destroy` e a liberação do processo (`sched::reap` →
  `gui::forget_owner`) redesenham a tela.
- **Autoverificação**: após cada `present`, o primeiro pixel do conteúdo é lido
  do framebuffer e comparado (gate `GUI compositor`).
- **Entrada (`input.rs`)**: PS/2 scancode set 1 (com E0) e virtio-input (evdev)
  → usos HID; a tarefa `inputd` (a cada tick) entrega `key-down`/`key-up` ao
  processo da janela em foco (`process::push_event`, fila de até 256).
- **Defesa em profundidade**: o kernel guarda as capabilities do manifesto e
  recusa `gfx`/`input` sem elas, mesmo que o runtime falhe (gate `SYS cap check`).
- **Terminal (A2a)**: janela `TERM_ID` (0) com grade 80×25 por processo,
  aberta na primeira escrita; redesenha só linhas sujas e as confere contra o
  framebuffer (gate `GUI terminal`). Com foco, as teclas viram caracteres
  (`host_common::keys`, US + shift) e montam a linha (`process::term_key`, eco,
  Backspace, Enter).
- Filhos de `proc.run` escrevem na janela de terminal do pai (`term_owner`).
- ANSI (A2c): a grade interpreta `ESC[2J`, `ESC[H`, `ESC[l;cH`, `ESC[K`,
  `ESC[7m`/`ESC[0m` (células com vídeo inverso) e `ESC[?25l/h`; uma linha só
  fica suja se uma célula mudou (o editor redesenha a tela toda a cada tecla).
- Locks: `PROCS` → `GUI` → framebuffer.

## Próximos passos
- Core: ponteiro (virtio-tablet/PS/2 mouse), foco por clique, `close` pela barra
  de título, blit por linha (hoje pixel a pixel), damage parcial, sair do kernel
  para um serviço/app de shell (A4).
- **L1 (Linux):** compositor Smithay + Vulkan no lugar do headless.
- Pendências de desenho: evitar a cópia de `present` (memória compartilhada),
  vsync/callbacks de quadro, DPI, `resize`.

## Rascunho antigo (substituído pelo ADR-009)
```wit
interface surface {
  resource surface {
    constructor(width: u32, height: u32);
    // pixels BGRA8 na memória do app; host copia/compõe
    present: func(pixels: list<u8>, damage: list<rect>);
    resize: func(width: u32, height: u32);
  }
  record rect { x: u32, y: u32, w: u32, h: u32 }
}
```
Pendências de desenho: evitar cópia (memória compartilhada), vsync/frame
callbacks, DPI.
