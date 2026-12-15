# Conformance I5c — `storage.write`

Grava 2 setores no disco `scratch` (2048 setores, marcador `SORASCRT`), lê de volta e confere os
erros de tamanho, de intervalo e de disco protegido (o de conformance, `SORACONF`).

- Core: gate `CONF i5c` (o disco `scratch` do xtask; o de conformance é protegido pelo kernel).
- Linux Edition: `linux/sorad/tests/conformance_i5c.rs`, com `--disk-rw` só no `scratch`.
- Sem a capability `disk-write` a chamada `write` é um trap.
