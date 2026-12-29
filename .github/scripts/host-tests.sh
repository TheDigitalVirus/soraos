#!/usr/bin/env bash
# Testes no host, um pacote por vez: compilados juntos, a união de features quebra a linkagem.
# As falhas listadas em known-failures.txt aparecem como aviso e não reprovam.
set -uo pipefail

known=.github/ci/known-failures.txt
status=0

# Pacotes com ao menos um teste; os demais (kernel, programas sem parte pura) não se testam no host.
for manifest in libs/*/Cargo.toml user/*/Cargo.toml xtask/Cargo.toml; do
  dir=${manifest%/Cargo.toml}
  if ! grep -rqE '#\[(cfg\(test\)|test)\]' "$dir/src" 2>/dev/null && [[ ! -d $dir/tests ]]; then
    continue
  fi
  name=$(tr -d '\r' <"$manifest" | sed -n 's/^name *= *"\(.*\)"/\1/p' | head -1)

  # "pacote *" (não compila ou não linka) ou "pacote nome_do_teste".
  whole=false skips=()
  while read -r package what; do
    [[ $package == "$name" ]] || continue
    if [[ $what == '*' ]]; then whole=true; else skips+=(--skip "$what"); fi
  done < <(tr -d '\r' <"$known" | grep -vE '^(#|$)')

  echo "::group::$name"
  if cargo test --locked -p "$name" -- "${skips[@]}"; then
    ok=true
  else
    ok=false
  fi
  echo "::endgroup::"

  if [[ $whole == true ]]; then
    if [[ $ok == true ]]; then
      echo "::warning::$name voltou a passar: tire de $known."
    else
      echo "::warning::$name falha (falha conhecida)."
    fi
  else
    if [[ $ok == false ]]; then
      echo "::error::testes de $name falharam."
      status=1
    fi
    if (( ${#skips[@]} )); then
      echo "::warning::$name: testes pulados por serem falhas conhecidas: ${skips[*]}"
    fi
  fi
done

exit "$status"
