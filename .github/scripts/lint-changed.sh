#!/usr/bin/env bash
# rustfmt ou clippy, cobrando só os arquivos .rs que mudaram desde BASE.
# Uso: lint-changed.sh fmt|clippy BASE
set -euo pipefail

tool=$1 base=$2
root=$(pwd -P)

mapfile -t changed < <(git diff --name-only --diff-filter=ACMR "$base" HEAD -- '*.rs')
if (( ${#changed[@]} == 0 )); then
  echo "Nenhum arquivo .rs mudou."
  exit 0
fi

# Lê caminhos pela entrada e deixa passar só os que estão entre os alterados.
only_changed() {
  grep -Fxf <(printf '%s\n' "${changed[@]}") || true
}

if [[ $tool == fmt ]]; then
  # -l sai com erro quando há diferença em qualquer arquivo; a lista é o que interessa.
  listed=$(cargo fmt --all --check -- -l || true)
  bad=$(sed "s#^$root/##" <<<"$listed" | only_changed)
  if [[ -n $bad ]]; then
    echo "$bad"
    echo "::error::Arquivos alterados fora do rustfmt (lista acima). Rode rustfmt neles."
    exit 1
  fi
  echo "rustfmt ok nos ${#changed[@]} arquivos alterados."
  exit 0
fi

# clippy: o pacote de cada arquivo é o do Cargo.toml mais próximo, e o alvo depende da pasta.
declare -A packages
for file in "${changed[@]}"; do
  dir=$(dirname "$file")
  while [[ $dir != . && ! -f $dir/Cargo.toml ]]; do dir=$(dirname "$dir"); done
  [[ $dir == . ]] && continue
  name=$(tr -d '\r' <"$dir/Cargo.toml" | sed -n 's/^name *= *"\(.*\)"/\1/p' | head -1)
  case $dir in
    kernel) target=aarch64-unknown-none-softfloat ;;
    kernel-x64) target=x86_64-unknown-none ;;
    boot/efi) target=aarch64-unknown-uefi ;;
    boot/x86_64) target=x86_64-unknown-uefi ;;
    user/* | probes/*) target=aarch64-unknown-none ;;
    *) target=host ;;
  esac
  packages[$name]=$target
done

status=0
for name in "${!packages[@]}"; do
  args=(-p "$name")
  if [[ ${packages[$name]} == host ]]; then
    args+=(--all-targets)
  else
    args+=(--target "${packages[$name]}")
  fi
  echo "--- clippy ${args[*]}"
  if ! out=$(cargo clippy --locked --message-format=short "${args[@]}" 2>&1); then
    echo "$out"
    echo "::error::clippy não compilou $name."
    status=1
    continue
  fi
  # "caminho:linha:coluna: warning: ..."
  hits=$(grep -E '^[^ :]+\.rs:[0-9]+:[0-9]+: (warning|error)' <<<"$out" || true)
  files=$(cut -d: -f1 <<<"$hits" | sort -u | only_changed)
  if [[ -n $files ]]; then
    grep -F -f <(sed 's/$/:/' <<<"$files") <<<"$hits"
    echo "::error::clippy aponta problemas em arquivos alterados de $name."
    status=1
  fi
done
exit "$status"
