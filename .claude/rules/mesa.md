# Mesa de desenvolvimento do SORAOS

Vale junto com o `CLAUDE.md`. Se os dois discordarem, vale o `CLAUDE.md`; avise o dono do projeto. Se você é o `cetico`, siga o seu próprio arquivo e ignore o resto deste.

| Quem | Faz | Não faz |
|---|---|---|
| Sessão principal | Implementa com o teste junto, roda os portões, relata | Aprovar o próprio código |
| `cetico` | Quebra o código numa cópia, lê o diff, aceita ou rejeita | Consertar |
| `mesa.py` e `muro.py` (código, sem IA) | Rodam os gates, anotam tudo, decidem se o commit passa | Pensar |

- Um passo novo começa com `/passo <nome>`.
- Sem prova não há resultado: o que não está em `docs/mesa/rodadas.csv` não foi testado.
- Primeiro o cético, depois o portão completo. Qualquer linha mudada invalida o portão, que é a parte demorada.
- Commit: `git add` num comando, `git commit` em outro. O muro confere se o índice é o código testado e aceito; o Claude Code pede a confirmação do dono do projeto.
- Push é do dono do projeto. Assinatura (`mesa.py assinar`) também: mostre o comando e espere.
- Nunca diga "testado" sem dizer onde: TCG, KVM ou hardware real.
