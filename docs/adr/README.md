# ADRs — Decisões de arquitetura

| # | Decisão | Status |
|---|---|---|
| 001 | A ABI de apps (WASI + `sora:*` + `wasi:webgpu`) é o produto; kernels são implementações | Aceita |
| 002 | Duas edições — Linux Edition e Core — com a mesma suíte de conformance | Aceita |
| 003 | Apps usam WebGPU, nunca Vulkan direto; Vulkan é backend (Mesa no Linux, software/Venus no Core) | Aceita |
| 004 | Sem navegador Servo e sem compatibilidade Linux como modelo de apps | Aceita |
| 005 | Core: UEFI primeiro, `bootloader 0.11.17`, imagens via `Command` (sem bindeps), wasmi no kernel (Ring 3 depois) | Aceita |
| 006 | Raiz imutável + atualizações A/B assinadas nas duas edições | Aceita |
| 007 | A0 sem WASI: o mundo `sora:app` importa só `log` e `host`; WASI entra em A1+ | Aceita |

---

## ADR-001 — A ABI é o produto
**Contexto.** Um kernel próprio leva anos para alcançar drivers e hardware reais.
**Decisão.** O que define o SORAOS é o modelo de apps. Apps só enxergam as interfaces WIT de `wit/`.
**Consequência.** Os apps sobrevivem a qualquer mudança de kernel. Toda capacidade nova nasce como interface WIT versionada.

## ADR-002 — Duas edições
**Decisão.** Linux Edition (uso real) e Core (kernel próprio) implementam a mesma ABI. `conformance/` roda nas duas.
**Consequência.** A lógica comum vai para `host-common` (`no_std`). O Core pode andar mais devagar sem bloquear o produto.

## ADR-003 — WebGPU para apps
**Contexto.** O Vulkan quase não valida comandos; não é seguro para código não confiável.
**Decisão.** Os apps usam `wasi:webgpu`. Vulkan é só backend.
**Consequência.** O "exclusivo para Vulkan" significa "Vulkan é o único backend de GPU".

## ADR-004 — Fora do escopo
Servo exige `std` completo e milhões de linhas. Compatibilidade Linux contradiz o modelo WASM-native e consome o projeto.

## ADR-005 — Boot do Core
`bootloader 0.11.17`, UEFI e BIOS. As imagens são geradas pelo `xtask` com `std::process::Command`, não com artifact dependencies (bindeps), que são instáveis.

## ADR-006 — Raiz imutável
Sistema somente leitura, verificado por hash. Atualizações em slots A/B assinados (ed25519), com rollback automático.

## ADR-007 — A0 sem WASI
**Contexto.** Componentes com imports WASI exigem um adapter e um alvo `wasm32-wasip2`. O Core ainda não tem WASI.
**Decisão.** O primeiro mundo (`sora:app@0.1.0`) só importa `log` e `host`. Apps compilam para `wasm32-unknown-unknown` + wit-bindgen e são convertidos em componente pelo `xtask`.
**Consequência.** Um app A0 roda em qualquer host que implemente duas funções. WASI entra no marco A1, com conformance própria.
