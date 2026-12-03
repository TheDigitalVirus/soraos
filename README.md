# SORAOS — Stellar Orbital Rust Atomic Operating System

Sistema operacional **WASM-native**: toda aplicação é um componente WebAssembly
que enxerga uma única ABI. Essa ABI é o produto. Os kernels são implementações:

| Edição | Kernel | Para quê |
|---|---|---|
| **Linux Edition** | Linux | Uso real em hardware real, Vulkan via Mesa |
| **SORAOS Core** | Kernel próprio em Rust (`no_std`) | Engenharia e plataforma de resgate |

O mesmo `.wasm` roda nas duas. A suíte em `conformance/` garante isso.

## Estrutura

```
wit/sora-app/     ABI de apps (WIT) — sora:app@0.2.0
host-common/      lógica de host no_std (manifesto, capabilities) — usada pelas duas edições
sdk/sora-sdk/     SDK para escrever apps em Rust
apps/hello/       primeiro app
conformance/a0/   apps de teste da ABI A0
linux/sorad/      runtime da Linux Edition (wasmtime)
core/kernel/      kernel do SORAOS Core
core/gates.txt    gates esperados no boot do Core
xtask/            automação (build, imagens, QEMU, gates, apps)
docs/adr/         decisões de arquitetura
```

## Pré-requisitos

- Rust via `rustup`. O `rust-toolchain.toml` instala o nightly e os alvos
  `x86_64-unknown-none` e `wasm32-unknown-unknown` automaticamente.
- `qemu-system-x86_64` no PATH (para o Core).

## Comandos

```sh
cargo xtask help

# Linux Edition / apps
cargo test -p sora-host-common -p sorad   # unit + conformance A0
cargo xtask run-app hello                 # compila apps/hello e roda no sorad
cargo xtask run-app gradient --frames target/frames   # app gráfico (quadros em PPM)

# SORAOS Core
cargo xtask gates all     # boot UEFI e BIOS no QEMU, sem janela, e verifica os gates
cargo xtask qemu uefi     # boot com janela

# Tudo
cargo xtask test
```

Saída esperada do `run-app hello`:

```
[hello] Info: Olá do app 'hello'! Rodando no SORAOS Linux Edition (ABI 0.2.0).
```

## Estado

Ver `docs/STATUS.md` (fase atual, gates, próximos passos) e `CHANGELOG.md`.
Para agentes/colaboradores: `AGENTS.md`.

## Regras

1. Nenhum app depende de nada fora da ABI em `wit/`.
2. Nada entra numa edição se quebrar a conformance da outra.
3. Core: só entra o que roda no boot padrão e tem gate.
4. `// SAFETY:` em todo `unsafe`.

Licença: MIT.
