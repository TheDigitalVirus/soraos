# Conformance P1 — `sora:app/pkg`

- `pkg.wat` (`log`, `pkg`) — caminhos de erro e leitura, **iguais nas duas edições**: `index` e `install` com dados que não são
  índice nem pacote devolvem erro, `installed` vem vazio, `remove` de um pacote que não existe devolve erro.
- Sem a capability `pkg`, qualquer chamada é capability negada nas duas edições.
- A instalação de verdade (pacote assinado, política, anti-rollback, rodar o app instalado) tem gates próprios no Core
  (`PKG install`, `PKG signature`, `PKG run`) e testes de `sorad` (`conformance_p1`).
