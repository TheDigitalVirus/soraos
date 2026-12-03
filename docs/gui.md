# Gráficos e GUI

Estado: **A1a** — ABI `surface`/`input` definida (0.2.0, ADR-009) e implementada
na Linux Edition em modo **headless** (`linux/sorad/src/gfx.rs`). Core: ainda só
o console de texto (`drivers/fb.rs`), que não faz parte da GUI.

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

## Próximos passos
- **A1b/C6 (Core):** `surface`/`input` no `appvm` (ABI canônica à mão) +
  syscalls de gráficos para o runtime em ring 3 + compositor por software no
  framebuffer + eventos do PS/2 e virtio-input → `CONF a1`.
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
