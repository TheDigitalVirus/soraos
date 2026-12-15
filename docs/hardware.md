# SORAOS num PC de verdade (C11a)

Estado: **C11c** — boot a partir de um pendrive, `/sys` no ramdisk, `/data` na
memória, discos SATA/NVMe/USB somente leitura, shell no teclado USB ou PS/2.

## Como funciona
- `cargo xtask image` gera `target/soraos/soraos-uefi.img` (GPT, UEFI) e
  `target/soraos/soraos-bios.img` (MBR, BIOS legado). As duas levam a
  **sysimg como ramdisk**: o bootloader carrega o kernel *e* a imagem do
  sistema na memória, e o kernel monta o `/sys` a partir dela
  (`fs/sysimg.rs`, `Source::Ram`).
- Sem o `fw_cfg` do QEMU, o kernel entra no **modo hardware** (`hw.rs`): não
  roda os gates; inicializa PCI, virtio (se houver), AHCI, NVMe e xHCI, monta
  o `/sys` (ramdisk), o `/data` (disco FAT32 `SORADATA` se existir; senão um
  FAT32 de 40 MiB **na memória**, que some ao desligar), liga o teclado e abre
  o **desktop** (A4b-2; o shell se o desktop não abrir), que reabre se terminar.
- Sem COM1 (quase todo notebook), a serial fica desligada e tudo sai na tela.
- Os discos do PC aparecem para os apps (`disks`, `rescue`) **somente
  leitura**: os drivers SATA, NVMe e USB não têm comando de escrita.

## Gravar o pendrive
**Apaga tudo o que estiver no pendrive.**

1. `cargo xtask image`
2. Grave `target/soraos/soraos-uefi.img` no pendrive *como imagem de disco*:
   - Windows: [Rufus](https://rufus.ie) em modo **DD** (ou balenaEtcher);
   - Linux/macOS: `dd if=target/soraos/soraos-uefi.img of=/dev/sdX bs=4M conv=fsync`.
3. No PC: desligue o **Secure Boot** (o bootloader não é assinado), escolha o
   pendrive no menu de boot (F12/F11/Esc, varia por fabricante).
   PCs antigos sem UEFI: use `soraos-bios.img` e o modo "Legacy/CSM".

## Simular no QEMU
- `cargo xtask desktop` — só para ver: o mesmo caminho do `hw`, sem gates, mas com o disco `/data` persistente, rede e mouse absoluto (`--sem-janela` roda sem janela).
- `cargo xtask hw` — QEMU como um PC comum: sem nenhum virtio; só o disco de
  boot (com o ramdisk), SATA (`resc`), NVMe (`conf`), USB (`usb`) e teclado
  PS/2. É exatamente o caminho de um PC de verdade, com janela.
- `cargo xtask gates hw` — o mesmo, sem janela, verificado pelos gates de
  `kernel/gates-hw.txt` (`HW boot`, `HW sysimg`, `HW data`, `HW disks`,
  `HW usb keyboard` — o xtask aperta uma tecla pelo monitor do QEMU —, `HW
  shell`). Faz parte do `cargo xtask test`.
- Nos dois perfis há um teclado USB (`usb-kbd`) atrás de um hub (`usb-hub`);
  no `hw` é ele que recebe o que você digita na janela.

## Limitações conhecidas
- **Teclado USB (C11b/C11c):** funciona numa porta da controladora xHCI,
  direto ou atrás de hubs USB 2/1.1 (inclusive os hubs internos de notebooks e
  a metade USB 2 de hubs USB 3), no *boot protocol* (layout US; repetição feita
  pelo kernel). Ainda não: hubs USB 3 na parte SuperSpeed (um pendrive USB 3
  atrás de um hub USB 3 cai para USB 2 e funciona), controladoras USB antigas
  (EHCI/UHCI, PCs de antes de ~2012), LEDs de Caps/Num Lock, ligar algo depois
  do boot (sem hotplug).
- Mouse: só `virtio-tablet` (QEMU); sem mouse PS/2/USB ainda.
- Sem rede em hardware real (só virtio-net).
- Uma CPU só; sem ACPI de desligamento (desligue pelo botão).
- Drivers testados no QEMU; hardware real pode precisar de ajustes (prazos,
  COMRESET no SATA, controladoras com quirks).
