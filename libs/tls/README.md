# sora-tls

Cliente TLS 1.3 do SORAOS (U5). `no_std` + `alloc`, pensado para rodar dentro de apps WASM.

- `provider()`: `CryptoProvider` do rustls só com TLS 1.3 (AES-128/256-GCM, ChaCha20-Poly1305; X25519, P-256, P-384;
  verificação ECDSA, Ed25519 e RSA). Aleatório de `entropy::set_source` — **falha fechado**.
- `Config`, `Stream<T: Transport>`: cliente sobre a API *unbuffered* do rustls (que não exige `std`). O relógio é uma
  `fn() -> u64` (segundos Unix); as raízes são certificados DER.

## Origem

`aead/`, `hash.rs`, `hmac.rs`, `kx.rs` e `verify/` derivam do crate `rustls-rustcrypto` 0.0.2-alpha
(RustCrypto, MIT OR Apache-2.0; cópias das licenças neste diretório), reduzidos a TLS 1.3 de cliente e com o aleatório
trocado por `entropy`. Ver ADR-033.

## Testes

`cargo test -p sora-tls`: servidor rustls (ring) em `std::net` com CA e folha geradas pelo `rcgen`; cobre todas as
suítes e grupos, chaves ECDSA/Ed25519/RSA, nome errado, CA desconhecida, relógio fora da validade, servidor só TLS 1.2,
fechamento no meio do handshake e falta de entropia (`tests/closed.rs`, processo à parte). A chave RSA de
`tests/fixtures/` é **só de teste**.
