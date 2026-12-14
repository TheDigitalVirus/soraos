# Rede

## Core (`kernel/src/net/`, fase C5)
- **smoltcp 0.14** (`alloc`, Ethernet, IPv4, DHCPv4, DNS, TCP, UDP, ICMP com
  resposta automática a ping). Sem IPv6 por enquanto.
- `net::device::VirtioNetDevice`: adaptador virtio-net → `smoltcp::phy::Device`
  (dispositivo num `RefCell`, tokens de RX/TX compartilham). MTU 1514.
- Tarefa **`netd`**: dorme até a IRQ do virtio-net ou o prazo do smoltcp
  (`poll_delay`), no máximo 0,5 s (C5b).
- DHCP: endereço, rota padrão e primeiro servidor DNS (`net::config()`).
- API do kernel (síncrona, por ticks): `wait_configured`, `tcp_exchange`
  (conecta, envia, lê N bytes, aborta), `resolve` (registro A).
- `STACK` (interface + sockets + dispositivo) sob um `Mutex`; funções
  bloqueantes nunca dormem com o lock.
- Portas efêmeras a partir de 49152.
- `http_get(url, max, prazo)` (C9b): GET `http://` (HTTP/1.0, sem TLS),
  resolve o nome pelo DNS, lê até `max` bytes de corpo (com ou sem
  `Content-Length`, sem chunked), 10 s sem dados = erro. Parsers em
  `host-common::http`. Usado pela atualização do sistema (`update.rs`).

## Testes no QEMU
Rede `user` (slirp): DHCP do QEMU dá `10.0.2.15/24`, rota `10.0.2.2`, DNS `10.0.2.3`.
| Gate | O quê |
|---|---|
| `NET up` | interface criada sobre o virtio-net |
| `NET dhcp` | endereço obtido em até 5 s |
| `NET tcp echo` | TCP até `10.0.2.2:47123` (= `127.0.0.1:47123` do host), eco de `SORAOS-PING` |
| `UPD net` / `UPD app` | HTTP de `10.0.2.2:47124` (servidor de atualizações do `xtask`, `serve_dir`): 404, imagem alterada, geração seguinte |

O servidor de eco é um thread do `xtask` (`start_echo_server`, porta
`ECHO_PORT`, igual a `selftest::ECHO_PORT`). DNS (`example.com`) é só
diagnóstico — depende da internet do host, então não é gate.

## Próximos passos
- `wasi:sockets` para apps (A1+), com capability `net`.
- Utilitários de resgate: cliente HTTP, servidor HTTP para exportar arquivos.
