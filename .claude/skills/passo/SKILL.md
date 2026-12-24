---
name: passo
description: Conduz um passo do SORAOS do começo ao commit, com teste primeiro, cético e portão. Use quando o usuário pedir o próximo passo, uma fase (P5 3...) ou uma mudança de código que mereça teste próprio.
argument-hint: "<passo, ex.: P5 3 leitura de FAT32>"
---

Passo pedido: $ARGUMENTS

Se veio vazio, pergunte qual é.

1. **Situação.** Leia `docs/mesa/licoes.md` e rode `python3 .claude/mesa/mesa.py estado`. Se houver código não commitado de outro passo, pare e pergunte o que fazer com ele.
2. **Plano,** em poucas linhas: o que vai funcionar no fim, qual teste falha hoje e passa depois, o que fica de fora. Se o teste não falha hoje, ele não testa nada. Se houver decisão do dono do projeto (crate, nightly, ABI, formato em disco, reabrir algo já recusado), pergunte e espere. Se não houver, siga.
3. **Implementação.** Escreva o teste, veja-o falhar pelo motivo certo e faça o mínimo. Enquanto desenvolve, rode só o que interessa, nas duas arquiteturas:
   `python3 .claude/mesa/mesa.py rodar -- cargo xtask test --arch x86_64 --append "test=<grupo> utest=<grupo>"`
   Rode `cargo clippy` e `rustfmt` como o repositório já faz. Limite de teste não muda para o teste passar: se está errado, meça, mostre os números e pare.
4. **Cético.** Chame o `cetico` com um relato curto: o que mudou, a prova de que o teste falhava, as rodadas, o que não foi testado. Não defenda o trabalho. Se ele rejeitar, conserte e volte a ele. Na terceira rejeição pelo mesmo motivo, pare: o problema é o plano, não o código.
5. **Portão.** `python3 .claude/mesa/mesa.py portao` roda o que falta e para no primeiro vermelho. Leva minutos: use um timeout longo no Bash (até 3600000 ms) e espere. Se der vermelho, leia o log antes de rodar de novo. Se o conserto mudar código, volte ao passo 4 só com a diferença.
6. **Documentação.** O `CLAUDE.md` é o contrato: se o código mudou o que ele descreve, corrija-o no mesmo commit. Atualize também o ADR, se houver. Lição nova vai para `docs/mesa/licoes.md`, com data e prova. Mudança só em docs não invalida o portão.
7. **Commit.** `mesa.py estado` precisa dizer LIBERADO. Depois `git add`, e em outro comando `git commit`, com a mensagem no estilo do `git log`. Sem push.
8. **Fechamento.** Entregue ao dono do projeto:
   - o que funciona agora, em uma ou duas frases;
   - o custo do passo: minutos de portão (`mesa.py placar`), minutos do cético e o que ele achou;
   - a lista do que **não** foi testado;
   - os comandos para ele confirmar no WSL2.
