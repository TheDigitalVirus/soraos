# Conformance A4a — `sora:app/ipc` + `proc.spawn`/`proc.wait`

- `parent.wat` (capabilities `log`, `proc`, `ipc`): cria um canal, manda
  "ping", inicia `pong` passando uma ponta, recebe "pong", espera o filho,
  vê o canal fechado, tenta usar a ponta que foi embora e iniciar um app que
  não existe.
- `pong.wat` — instalado como o app `pong` (capability `ipc`).

Esperado nas duas edições — logs do pai:
`recebeu pong`, `filho terminou`, `canal fechado`, `ponta inválida: 2`,
`app não encontrado: nada`. Sem a capability `ipc`, o pai termina com
capability negada (`ipc`).
