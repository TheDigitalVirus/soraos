# sora-rt

Runtime dos processos nativos de ring 3 do SORAOS Core (x86_64). Ver ADR-044 e a documentação em `src/lib.rs`.

## Origem

`src/lineedit.rs` e `src/msg.rs` vêm do `vibe-rt` (vibeOS, licença MIT, em `LICENSE`).

Mudanças locais:
- `lineedit.rs`: só comentários (nome do sistema e referências a módulos que não existem aqui).
- `msg.rs`: sem handles dentro da mensagem; usa o `Error` desta lib.

O restante foi escrito para a ABI do SORAOS.
