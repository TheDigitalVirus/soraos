use alloc::vec::Vec;

use crate::boot::{Control, FIRST_SLOT, MAX_TRIES};
use crate::*;

const SEED: [u8; 32] = [7; 32];
const OTHER: [u8; 32] = [9; 32];

fn image(generation: u64) -> Vec<u8> {
    build_image(
        &[("/etc/a", b"um"), ("/etc/b", b"dois dois")],
        generation,
        &SEED,
    )
}

#[test]
fn signed_image_round_trip() {
    let img = image(5);
    let keys = [public_key(&SEED)];
    let (h, entries) = verify_image(&img, &keys).unwrap();
    assert_eq!(h.generation, 5);
    assert_eq!(h.count, 2);
    assert_eq!(entries[1].path, "/etc/b");
    assert_eq!(h.image_len as usize, img.len());
}

#[test]
fn tampering_is_detected() {
    let keys = [public_key(&SEED)];
    // Cabeçalho alterado (geração): assinatura.
    let mut img = image(5);
    img[64] ^= 1;
    assert_eq!(verify_image(&img, &keys).unwrap_err(), Error::BadSignature);
    // Índice alterado: hash do índice.
    let mut img = image(5);
    img[512 + 3] ^= 1;
    assert_eq!(verify_image(&img, &keys).unwrap_err(), Error::IndexHash);
    // Arquivo alterado: hash do arquivo.
    let mut img = image(5);
    let (_, entries) = verify_image(&img, &keys).unwrap();
    img[entries[0].offset as usize] ^= 1;
    assert_eq!(verify_image(&img, &keys).unwrap_err(), Error::FileHash);
    // Outra chave: desconhecida.
    let img = build_image(&[("/x", b"x")], 1, &OTHER);
    assert_eq!(verify_image(&img, &keys).unwrap_err(), Error::UnknownKey);
    // Chave forjada com o mesmo id não passa (a assinatura é conferida).
    let mut img = image(5);
    img[128] ^= 0x40;
    assert_eq!(verify_image(&img, &keys).unwrap_err(), Error::BadSignature);
    // v1 sem assinatura.
    let mut img = image(5);
    img[..8].copy_from_slice(MAGIC_V1);
    assert_eq!(verify_image(&img, &keys).unwrap_err(), Error::Unsigned);
    // Imagem truncada.
    let img = image(5);
    assert!(verify_image(&img[..600], &keys).is_err());
}

#[test]
fn control_encode_parse() {
    let c = Control::new(4096, 3);
    let b = c.encode();
    assert_eq!(Control::parse(&b).unwrap(), Some(c));
    let mut bad = b;
    bad[40] ^= 1;
    assert!(Control::parse(&bad).is_err());
    assert_eq!(Control::parse(&[0u8; 512]).unwrap(), None);
}

#[test]
fn ab_update_and_rollback() {
    let mut c = Control::new(4096, 1);
    // Disco novo: só A.
    assert_eq!(c.candidates().collect::<Vec<_>>(), [0]);
    assert_eq!(c.newest_usable(), 1);
    // Atualização instalada em B: B primeiro, A de reserva.
    c.stage(1, 2);
    assert_eq!(c.candidates().collect::<Vec<_>>(), [1, 0]);
    // A geração pendente conta: reinstalar a 2 tem que ser recusado.
    assert_eq!(c.newest_usable(), 2);
    // Boot em B que dá certo.
    c.begin_attempt(1);
    assert_eq!(c.slots[1].tries, MAX_TRIES - 1);
    c.mark_successful(1);
    assert_eq!(c.candidates().collect::<Vec<_>>(), [1, 0]);
    // Nova atualização em A (geração 3) que nunca confirma.
    c.stage(0, 3);
    assert_eq!(c.candidates().next(), Some(0));
    for _ in 0..MAX_TRIES {
        assert_eq!(c.candidates().next(), Some(0));
        c.begin_attempt(0);
    }
    // Sem tentativas: volta para B (rollback).
    assert_eq!(c.candidates().collect::<Vec<_>>(), [1]);
    // A geração que falhou não conta mais: dá para instalar a 4 por cima.
    assert_eq!(c.newest_usable(), 2);
    // Imagem que não verifica sai da escolha na hora.
    let mut d = Control::new(4096, 1);
    d.stage(1, 2);
    d.mark_unbootable(1);
    assert_eq!(d.candidates().collect::<Vec<_>>(), [0]);
    // Prioridades não estouram.
    let mut e = Control::new(4096, 1);
    for g in 2..600 {
        let target = (g % 2) as usize;
        e.stage(target, g);
        e.mark_successful(target);
        assert_eq!(e.candidates().next(), Some(target));
    }
}

#[test]
fn control_with_slots_in_a_gpt_layout() {
    // Slots em setores absolutos de um disco particionado, não logo depois do controle.
    let c = Control::with_slots((300_000, 40_960), (341_000, 40_960), 7);
    assert_eq!((c.slots[0].offset, c.slots[0].size, c.slots[0].generation), (300_000, 40_960, 7));
    assert_eq!((c.slots[1].offset, c.slots[1].unbootable), (341_000, true));
    assert_eq!(Control::parse(&c.encode()).unwrap(), Some(c));
    assert_eq!(c.choose(), Some(0));
    assert_eq!(Control::new(4096, 3), Control::with_slots((FIRST_SLOT, 4096), (FIRST_SLOT + 4096, 4096), 3));
}
