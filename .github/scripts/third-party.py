"""ADR-047: crate de terceiros só por ADR. Falha se um membro do workspace declarar outra.

Para aprovar uma crate nova: escreva o ADR e acrescente o par aqui, na mesma PR.
"""

import json
import subprocess
import sys

APROVADAS = {
    ("xtask", "ovmf-prebuilt"),  # ADR-049
}


def main():
    saida = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        check=True, capture_output=True, text=True, encoding="utf-8",
    ).stdout
    erradas = sorted(
        (pacote["name"], dep["name"])
        for pacote in json.loads(saida)["packages"]
        for dep in pacote["dependencies"]
        # "source" é nulo para dependências por caminho, isto é, do próprio repositório.
        if dep["source"] is not None and (pacote["name"], dep["name"]) not in APROVADAS
    )
    for pacote, crate in erradas:
        print(f"::error::{pacote} depende de {crate}, crate de terceiros sem ADR (ADR-047).")
    if not erradas:
        print("Nenhuma crate de terceiros além das aprovadas.")
    return 1 if erradas else 0


if __name__ == "__main__":
    sys.exit(main())
