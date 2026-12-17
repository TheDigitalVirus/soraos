//! Framebuffer. Só para o processo de exibição (flag que só o kernel concede).

use sora_abi::fb_format;
use sora_abi::syscall::SYS_FB_MAP;

use crate::error::{Result, check};
use crate::sys::syscall;

/// Ordem dos canais.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// R, G, B.
    Rgb,
    /// B, G, R.
    Bgr,
    /// Outro.
    Other,
}

/// O framebuffer mapeado. Escreva com `write_volatile`, dentro de `stride * height` bytes.
#[derive(Debug)]
pub struct Framebuffer {
    /// Início.
    pub addr: *mut u8,
    /// Largura em pixels.
    pub width: u32,
    /// Altura em pixels.
    pub height: u32,
    /// Bytes por linha.
    pub stride: u32,
    /// 3 (BIOS) ou 4.
    pub bytes_per_pixel: u32,
    /// Ordem dos canais.
    pub format: Format,
}

/// Mapeia a tela. O kernel recusa uma segunda chamada.
pub fn map() -> Result<Framebuffer> {
    let mut rec = [0u8; 20];
    // SAFETY: o kernel escreve 20 bytes em `rec`.
    let addr = check(unsafe { syscall(SYS_FB_MAP, [rec.as_mut_ptr() as u64, 0, 0, 0, 0]) })?;
    let u = |i: usize| u32::from_le_bytes([rec[i], rec[i + 1], rec[i + 2], rec[i + 3]]);
    Ok(Framebuffer {
        addr: addr as usize as *mut u8,
        width: u(0),
        height: u(4),
        stride: u(8),
        bytes_per_pixel: u(12),
        format: match u(16) {
            fb_format::RGB => Format::Rgb,
            fb_format::BGR => Format::Bgr,
            _ => Format::Other,
        },
    })
}
