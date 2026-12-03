# Gráficos e GUI

Estado: **nada implementado ainda** além do console de texto do Core
(`drivers/fb.rs`), que não faz parte da GUI.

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

## Rascunho de `sora:gfx` (A1, a definir)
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
