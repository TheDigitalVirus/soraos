# Conformance I0 — `proc.kill` e `proc.kill-pid`

- `child_loop.wat` — filho `conf-loop`: laço infinito.
- `kill.wat` (`log`, `proc`) — `spawn` + `kill` + `wait-code` (código 1, "o app foi encerrado") e `kill` de quem não é filho. **Igual nas duas edições.**
- `killpid.wat` (`log`, `proc`, `proc-admin`, `sysinfo`) — `kill-pid`: no Core encerra o filho (log `kill-pid=ok`); na Linux Edition o pid é do host e devolve erro (log `kill-pid=erro`).
- Sem `proc-admin`, `kill-pid` é capability negada nas duas edições.
