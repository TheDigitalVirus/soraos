//! What WPA2 needs and nothing else here used: SHA-1 (FIPS 180-4), HMAC-SHA-1 (RFC 2202),
//! PBKDF2 (RFC 6070 and the IEEE 802.11 passphrase vectors), AES-128 decryption (FIPS 197)
//! and the AES key wrap (RFC 3394).

use sora_crypto::cipher::{Aes128, keywrap};
use sora_crypto::hash::{Hash, Sha1};
use sora_crypto::kdf::pbkdf2;
use sora_crypto::mac::HmacSha1;

fn hex(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

#[test]
fn sha1_fips_vectors() {
    for (msg, want) in [
        (&b""[..], "da39a3ee5e6b4b0d3255bfef95601890afd80709"),
        (b"abc", "a9993e364706816aba3e25717850c26c9cd0d89d"),
        (
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1",
        ),
    ] {
        assert_eq!(Sha1::digest(msg).to_vec(), hex(want));
    }
}

/// Every padding boundary, fed in pieces; the answers are Python's `hashlib`.
#[test]
fn sha1_padding_boundaries() {
    let want = [
        (0u32, "da39a3ee5e6b4b0d3255bfef95601890afd80709"),
        (1u32, "5ba93c9db0cff93f52b521d7420e43f6eda2784f"),
        (55u32, "aecd1643c9903b9bae8cb94f53c50f8a4e18605b"),
        (56u32, "f5d65c621c02cc8e785159feff8088e3072da1bc"),
        (63u32, "4952f0fe097e4d6410ae9eab4855aa836caf3bff"),
        (64u32, "1e17ae1fc093e5daca033553c97a5192ca164486"),
        (65u32, "ac44f5dbe3e9b5d2733fc9537fcad715c3c20bc3"),
        (119u32, "b4a4e69060d0b1e7e8ebbf7041a4211c63438b57"),
        (128u32, "516846cd40bd1fe431119c3b0a0f362957992ee8"),
        (1000u32, "38f3aa587f4aa04965a359f9151092759b3a4c2a"),
    ];
    for (n, want) in want {
        let data: Vec<u8> = (0..n).map(|i| (i * 7 % 256) as u8).collect();
        let mut h = Sha1::new();
        for c in data.chunks(13) {
            h.update(c);
        }
        assert_eq!(h.finalize().to_vec(), hex(want), "{n} bytes");
    }
}

#[test]
fn hmac_sha1_rfc2202() {
    let long = [0xaa; 80];
    for (key, data, want) in [
        (
            &[0x0b; 20][..],
            &b"Hi There"[..],
            "b617318655057264e28bc0b6fb378c8ef146be00",
        ),
        (
            b"Jefe",
            b"what do ya want for nothing?",
            "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79",
        ),
        (
            &long,
            b"Test Using Larger Than Block-Size Key - Hash Key First",
            "aa4ae5e15272d00e95705637ce8a3b55ed402112",
        ),
    ] {
        assert!(HmacSha1::mac(key, data).ct_eq(&hex(want)));
    }
}

#[test]
fn pbkdf2_sha1_rfc6070_and_ieee80211() {
    for (pass, salt, rounds, want) in [
        (
            &b"password"[..],
            &b"salt"[..],
            1,
            "0c60c80f961f0e71f3a9b524af6012062fe037a6",
        ),
        (
            b"password",
            b"salt",
            2,
            "ea6c014dc72d6f8ccd1ed92ace1d41f0d8de8957",
        ),
        (
            b"password",
            b"salt",
            4096,
            "4b007901b765489abead49d926f721d065a429c1",
        ),
        (
            b"passwordPASSWORDpassword",
            b"saltSALTsaltSALTsaltSALTsaltSALTsalt",
            4096,
            "3d2eec4fe41c849b80c8d83662c0e44a8b291a964cf2f07038",
        ),
        (
            b"password",
            b"IEEE",
            4096,
            "f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e",
        ),
        (
            b"ThisIsAPassword",
            b"ThisIsASSID",
            4096,
            "0dc0d6eb90555ed6419756b9a15ec3e3209b63df707dd508d14581f8982721af",
        ),
    ] {
        let want = hex(want);
        let mut out = vec![0; want.len()];
        pbkdf2::<Sha1>(pass, salt, rounds, &mut out);
        assert_eq!(out, want, "{rounds} rounds");
    }
}

#[test]
fn aes128_decrypts_what_fips_197_encrypts() {
    let key: [u8; 16] = hex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
    let mut b: [u8; 16] = hex("69c4e0d86a7b0430d8cdb78070b4c55a").try_into().unwrap();
    let k = Aes128::new(&key);
    k.decrypt_block(&mut b);
    assert_eq!(b.to_vec(), hex("00112233445566778899aabbccddeeff"));
    // And undoes encryption for keys and blocks of every shape.
    for n in 0..200u32 {
        let k = Aes128::new(&core::array::from_fn(|i| (n * 31 + i as u32 * 7) as u8));
        let plain: [u8; 16] = core::array::from_fn(|i| (n * 13 + i as u32 * 101) as u8);
        let mut b = plain;
        k.encrypt_block(&mut b);
        k.decrypt_block(&mut b);
        assert_eq!(b, plain);
    }
}

#[test]
fn key_wrap_rfc3394() {
    let kek = Aes128::new(&hex("000102030405060708090A0B0C0D0E0F").try_into().unwrap());
    let plain = hex("00112233445566778899AABBCCDDEEFF");
    let wrapped = hex("1FA68B0A8112B447AEF34BD8FB5A7B829D3E862371D2CFE5");
    let mut out = [0; 24];
    assert_eq!(keywrap::wrap(&kek, &plain, &mut out), Ok(24));
    assert_eq!(out.to_vec(), wrapped);
    let mut back = [0; 16];
    assert_eq!(keywrap::unwrap(&kek, &wrapped, &mut back), Ok(16));
    assert_eq!(back.to_vec(), plain);
}

#[test]
fn key_unwrap_refuses_and_releases_nothing() {
    let kek = Aes128::new(&[7; 16]);
    let mut wrapped = [0; 40];
    keywrap::wrap(&kek, &[0x5a; 32], &mut wrapped).unwrap();
    for bit in 0..wrapped.len() * 8 {
        let mut bad = wrapped;
        bad[bit / 8] ^= 1 << (bit % 8);
        let mut out = [0xee; 32];
        assert!(keywrap::unwrap(&kek, &bad, &mut out).is_err(), "bit {bit}");
        assert_eq!(out, [0; 32], "bit {bit}");
    }
    let mut out = [0; 64];
    for len in [0, 8, 16, 23, 25] {
        assert!(
            keywrap::unwrap(&kek, &wrapped[..len], &mut out).is_err(),
            "{len}"
        );
    }
    assert!(keywrap::unwrap(&kek, &wrapped, &mut [0; 31]).is_err());
}
