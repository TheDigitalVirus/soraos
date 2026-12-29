#!/usr/bin/env bash
# Abre a PR HEAD -> BASE se houver o que levar e ainda não existir uma aberta.
# Uso: sync-pr.sh HEAD BASE MODO TITULO ARQUIVO_DO_CORPO
#   MODO commits: só conta commits que não são merge. Sem isso, o merge commit de uma promoção
#                 voltaria como "novidade" e as duas PRs se chamariam para sempre.
#   MODO tags:    conta também os merges. É o retorno main -> release: release precisa alcançar o
#                 commit de main que recebeu a tag, ou calcula a próxima versão a partir da antiga.
set -euo pipefail

head=$1 base=$2 mode=$3 title=$4 body=$5

git fetch --quiet origin "$head" "$base"

filter=(--no-merges)
[[ $mode == tags ]] && filter=()

count=$(git rev-list --count "${filter[@]}" "origin/$base..origin/$head")
if (( count == 0 )); then
  echo "Nada para levar de $head para $base."
  exit 0
fi

open=$(gh pr list --head "$head" --base "$base" --state open --json number --jq '.[0].number // empty')
if [[ -n $open ]]; then
  echo "A PR #$open ($head -> $base) já está aberta e recebe os commits novos sozinha."
  exit 0
fi

gh pr create --head "$head" --base "$base" --title "$title" --body-file "$body"
