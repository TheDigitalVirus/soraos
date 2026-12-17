# sora-app

Origem: `vibe-app` (vibeOS, MIT). Estado e decisões: ADR-045.

- Ligado: `convert`, `format`.
- Feature `native` (não compila): `conn`, `context`, `run`, `dialogs`, que precisam de `sora-rt` com serviços, VMO, `wait_many`, timers e futex.
- Mudanças locais: nome do sistema nos comentários e a divisão em feature.
