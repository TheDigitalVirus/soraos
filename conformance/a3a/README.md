# Conformance A3a — leitura de discos (`sora:app/storage`)

`storage.wat` (capabilities `log`, `storage`), manifesto `name = "conf-a3a"`.
Precisa do **disco de conformance** (`sora_parts::conformance_image()`:
`SORACONF` no setor 0, GPT com `SORA-EFI` e `SORA-DADOS`, 8192 setores) entre
os discos: no Linux, `--disk conf.img`; no Core, o 4º disco virtio do QEMU.

Logs esperados (as duas edições): `achou conf`, `fora do disco: lba 8192`,
`disco não existe: 99`, `quantidade inválida: 0`, `gpt ok`.

Testes: `linux/sorad/tests/conformance_a3a.rs`, `core/appvm/tests/conformance_a3a.rs`
e o gate `CONF a3a` (Core, ring 3).
