#!/usr/bin/env bash
# Cria main, release e develop a partir de uma branch que já tenha o .github commitado, ajusta o
# repositório e aplica os rulesets. Roda uma vez, pelo dono do projeto:
#   gh auth login
#   bash .github/scripts/setup-repo.sh v5-native
set -euo pipefail

source_branch=${1:?uso: setup-repo.sh BRANCH_DE_ORIGEM}
first_tag=v0.1.0

command -v gh >/dev/null || { echo "Instale o GitHub CLI: winget install GitHub.cli"; exit 1; }
gh auth status >/dev/null
repo=$(gh repo view --json nameWithOwner --jq .nameWithOwner)

git fetch --quiet --tags origin
for file in ci.yml pr-title.yml pr-source-check.yml promote.yml back-merge.yml release.yml; do
  git cat-file -e "$source_branch:.github/workflows/$file" 2>/dev/null ||
    { echo "$source_branch não tem .github/workflows/$file commitado."; exit 1; }
done
# Só avança: se main tiver algo que a origem não tem, pare em vez de sobrescrever.
git merge-base --is-ancestor origin/main "$source_branch" ||
  { echo "origin/main não é ancestral de $source_branch."; exit 1; }

echo "Repositório: $repo"
echo "Origem:      $source_branch ($(git log -1 --format='%h %s' "$source_branch"))"
echo
echo "Vai criar a tag $first_tag, avançar main, criar release e develop, permitir que o Actions"
echo "abra PRs, ligar os alertas do Dependabot e aplicar os rulesets de .github/rulesets/."
read -r -p "Continuar? [s/N] " answer
[[ $answer == s || $answer == S ]] || exit 1

# A tag vai ANTES das branches: o push em main dispara o release, que sem ela publicaria 1.0.0.
git rev-parse -q --verify "refs/tags/$first_tag" >/dev/null || git tag "$first_tag" "$source_branch"
git push origin "refs/tags/$first_tag"
git push origin "$source_branch:refs/heads/main"
git push origin "$source_branch:refs/heads/release"
git push origin "$source_branch:refs/heads/develop"

gh api -X PATCH "repos/$repo" --silent \
  -f default_branch=main \
  -F allow_merge_commit=true -F allow_squash_merge=true -F allow_rebase_merge=false \
  -f squash_merge_commit_title=PR_TITLE -f squash_merge_commit_message=PR_BODY
gh api -X PUT "repos/$repo/actions/permissions/workflow" --silent \
  -f default_workflow_permissions=read -F can_approve_pull_request_reviews=true
gh api -X PUT "repos/$repo/vulnerability-alerts" --silent
gh api -X PUT "repos/$repo/automated-security-fixes" --silent

existing=$(gh api "repos/$repo/rulesets" --jq '.[].name')
for file in .github/rulesets/*.json; do
  name=$(basename "$file" .json)
  if grep -qx "$name" <<<"$existing"; then
    echo "Ruleset $name já existe: não mexi."
  else
    gh api -X POST "repos/$repo/rulesets" --silent --input "$file"
    echo "Ruleset $name criado."
  fi
done

echo "Pronto. Confira em https://github.com/$repo/settings/rules"
