# Fluxo de branches

| Branch | O que é | Recebe PR de | Merge | Versão |
|---|---|---|---|---|
| `main` | o que foi publicado (padrão) | `release`, `hotfix/*`, segurança do Dependabot | merge commit | `vX.Y.Z` |
| `release` | candidata | `develop`, `bugfix/*`, `main` | merge commit | `vX.Y.Z-rc.N` |
| `develop` | integração | `feature/*`, `fix/*`, `docs/*`, `chore/*`... `release`, `main` | squash (retornos: merge commit) | |

1. Trabalhe numa branch saída de `develop` e abra a PR para `develop`.
2. O push em `develop` abre a PR para `release`; o push em `release` abre a PR para `main`
   (`promote`). Quem mescla é gente.
3. Correção feita em `release` ou `main` volta por PR automática (`back-merge`). **Sempre merge
   commit**: com squash o retorno nunca se completa.
4. O `release` cria a tag e as notas pelos commits; as imagens de disco vão anexadas.

## Título da PR

`tipo(escopo): descrição`, por exemplo `fix(net): descarta frame curto`. `feat` sobe a versão menor,
`fix` e `perf` sobem o patch, `!` marca quebra de compatibilidade. Os outros tipos não geram versão.

## Checks

| Check | Obrigatório | O que faz |
|---|---|---|
| `ci-ok` | sim | crates de terceiros (ADR-047), rustfmt e clippy nos arquivos alterados, testes no host, build |
| `pr-title` | sim | título (e commits de `hotfix/*` e `bugfix/*`) em Conventional Commits |
| `pr-source-check` | sim | a tabela acima |
| `qemu-ok` | ainda não | `cargo xtask test`; para `release` e `main`, também `--release`, e2e e fstest |

`qemu-ok` fica de fora até se ver quantas vezes ele fica vermelho nas máquinas do GitHub: o
`irqwatch` e alguns prazos já são instáveis (`docs/mesa/licoes.md`). Para torná-lo obrigatório,
acrescente `{ "context": "qemu-ok", "integration_id": 15368 }` aos arquivos de `rulesets/` e atualize
o ruleset em Settings -> Rules. Ele não substitui os portões locais da mesa.

As falhas conhecidas dos testes no host estão em [`ci/known-failures.txt`](ci/known-failures.txt).

## Configuração

- Uma vez, depois de o `.github/` estar commitado: `bash .github/scripts/setup-repo.sh v5-native`.
- PRs abertas pelo `GITHUB_TOKEN` (promoção e retorno) esperam um clique em **Approve workflows to
  run**. Para rodarem sozinhas, crie um token fine-grained só deste repositório, com escrita em
  *Contents* e *Pull requests*, e guarde no segredo de Actions `AUTOMATION_TOKEN`.
- As correções de segurança do Dependabot chegam em `main` com título fora do padrão: ajuste para
  `fix(deps): ...`.
