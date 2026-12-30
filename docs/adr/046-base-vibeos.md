# ADR-046 — Base do SORAOS: o vibeOS

**Estado:** aceito (17/12/2026)

## Contexto
O SORAOS tinha kernel x86_64 próprio, apps WASM e Linux Edition. O usuário decidiu: programas nativos, WASM opcional, x86_64 e aarch64, aproveitando o vibeOS (kernel arm64 nativo, MIT).

## Decisão
- A base passa a ser a árvore do vibeOS, semeada na branch `v5-native` do repo `soraos`.
- O estado anterior fica na tag `legacy-wasm-x86` (commit anterior ao seed). Nada dele é apagado do histórico.
- Crates `vibe-*` viram `sora-*`. Nomes de produto no texto (`vibeOS`, `vibefs`, rótulos de disco, strings de e2e) ficam como estão até uma fase própria de renomeação.
- Licença: MIT do vibeOS (`LICENSE`) permanece, com o aviso de copyright original.
- Linux Edition arquivada (só na tag). WASM volta, se voltar, como app opcional (P7).

## Consequências
- Código do SORAOS anterior que interessa (fat32, ext4, ntfs, parts, install, pkg, sysimg, splash, tema, kernel x86_64) é resgatado da tag por `git checkout legacy-wasm-x86 -- <caminho>` quando a fase correspondente pedir.
- A suíte herdada roda só em aarch64 até a P1/P2.

**Atualização (30/12/2026):** a fase de renomeação foi feita, a pedido do dono do projeto. O nome antigo saiu do código, das saídas de teste e dos caminhos (`target/soraos/`). Mudaram também as assinaturas em disco (`soraFS`, tipo de partição GPT, imagem de sistema): discos de dados criados antes não abrem mais e precisam ser recriados.
