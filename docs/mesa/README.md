# Mesa do SORAOS

O agent pensa, o código mede, você assina. Quem escreve não dá a nota, toda tentativa é contada e nenhuma conversa convence o portão.

| Peça | O que faz |
|---|---|
| Sessão principal, com `.claude/rules/mesa.md` | Implementa e fala com você |
| `cetico` (`.claude/agents/cetico.md`) | Quebra o código numa cópia para ver se o teste percebe, lê o diff, aceita ou rejeita |
| `.claude/mesa/mesa.py` | Roda os gates e anota tudo |
| `.claude/mesa/muro.py` e `settings.json` | Bloqueiam o que não passou |

A primeira versão tinha mais quatro agents (`pesquisador`, `kernel`, `userland`, `treinador`). Saíram em 24/12/2026, depois do primeiro passo medido; a conta está em `licoes.md`.

## Usar

No WSL2, na raiz do repositório:

```
claude
/passo P5 3 leitura de FAT32
```

Para falar direto com o cético: "use o cetico para revisar o que está na pasta".

Se o repositório está em `/mnt/c`, rode uma vez `git config core.autocrlf true` nele. Sem isso, o git do WSL2 vê como alterados os arquivos que o git do Windows gravou, e a mesa se recusa a rodar.

## O que o commit exige

1. O aceite do `cetico`, exatamente no código que vai para o commit. Mudou uma linha, volta.
2. `cargo xtask test` verde nesse código, nas duas arquiteturas. Cada arquitetura é um portão: um vermelho em uma não descarta o verde da outra.
3. Conforme o que mudou: `--release` para kernel, boot, `libs/rt` e `libs/abi`; `cargo xtask e2e` para `user/`, bibliotecas de interface, entrada e tela; `fstest` para sistema de arquivos e discos.
4. Se um portão deu vermelho nesse código, dois verdes seguidos nele.
5. A suíte não encolheu.
6. Você confirmou na tela.

Mudança só em `docs/`, `.claude/` e nos `.md` da raiz não exige nada disso. Push é sempre seu.

Para passar por cima, você roda no seu terminal: `python3 .claude/mesa/mesa.py assinar --motivo "..."`. Fica anotado, e só vale para aquele código.

As regras estão em `.claude/mesa/config.toml`. Os agents não conseguem editá-lo; você edita à mão.

## Medir

```
python3 .claude/mesa/mesa.py estado    # o que falta para o commit
python3 .claude/mesa/mesa.py portao    # roda o que falta, para no primeiro vermelho
python3 .claude/mesa/mesa.py placar    # custo de cada passo, o que o cético disse, o que mais dá vermelho
```

`rodadas.csv`, `vereditos.csv` e `assinaturas.csv` são escritos só pela mesa e vão para o git. `licoes.md` guarda o que já foi recusado, os testes instáveis e as armadilhas.

## Limites

- O muro protege contra engano, não contra má-fé: um script ainda pode escrever em qualquer arquivo.
- Ele só existe dentro do Claude Code, nesta pasta. Commits feitos no seu terminal não passam por ele. O Claude no chat também não passa, mas usa o mesmo `mesa.py` e o mesmo cético.
- Precisa de `python3` 3.11 ou mais novo e de Linux ou macOS. No Windows sem WSL2, o muro não funciona.
