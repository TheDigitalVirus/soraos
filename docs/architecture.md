# Arquitetura

## Camadas
```
┌──────────────────────────────────────────────────────────┐
│  Apps SORAOS (.wasm componentes)                         │
├──────────────────────────────────────────────────────────┤
│  ABI SORAOS (wit/) — contrato estável e versionado       │
│  hoje: sora:app@0.2.0 (log, host, surface, input) · futuro: WASI       │
│  sora:input, sora:ipc, sora:storage, wasi:webgpu          │
├───────────────────────────┬──────────────────────────────┤
│  Host Linux (std)         │  Host Core (no_std)          │
│  linux/sorad: wasmtime    │  libs/appvm: wasmi (C4)      │
│  compositor Smithay (L1)  │  compositor sw (C6)          │
│  wgpu/Vulkan-Mesa (L4)    │  WebGPU sw (C7) → Venus (C8) │
├───────────────────────────┴──────────────────────────────┤
│  host-common (no_std): manifesto, capabilities, IPC       │
├───────────────────────────┬──────────────────────────────┤
│  Kernel Linux             │  Kernel SORAOS Core          │
└───────────────────────────┴──────────────────────────────┘
```

## Princípios
- **ABI é o produto** (ADR-001). Kernels são implementações intercambiáveis.
- **Isolamento por WASM + capabilities.** Um app só acessa o que o `app.toml`
  declara. Trap, capability negada ou fuel esgotado derrubam só o app.
- **Aplicações são sempre WASM; serviços do sistema podem ser Rust nativo**
  (ex.: futuro serviço de GPU do Core).
- **Raiz imutável + atualizações A/B** nas duas edições (ADR-006).
- **GPU:** apps → `sora:app/webgpu` (subconjunto do WebGPU, WGSL; ADR-017) →
  backend. Hoje: GPU por software `libs/gpu` nas duas edições (no Core,
  dentro do runtime de ring 3). Depois: wgpu/Vulkan no Linux (L4), Venus no
  Core (C8). Vulkan nunca é exposto a apps (ADR-003).

## Fluxo de um app
1. `cargo xtask app <nome>` compila para `wasm32-unknown-unknown` (wit-bindgen)
   e converte em componente com `wit-component`, usando `wit/sora-app`.
2. O host lê `app.toml` (`host-common::Manifest`), valida ABI e capabilities.
3. O host instancia o componente com fuel e chama `run`.
4. Imports `sora:*` verificam capabilities a cada chamada.

## Onde cada coisa vive
Ver o mapa em `AGENTS.md`. Detalhes por área:
`abi.md` · `kernel.md` · `drivers.md` · `gui.md` · `linux-edition.md` · `testing.md`.
