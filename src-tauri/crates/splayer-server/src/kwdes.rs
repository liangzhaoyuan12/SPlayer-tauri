// Kuwo music DES encryption, ported from kwDES.js (used by the unblock API).
// The algorithm uses a custom bit-order convention, so the tables and bit
// operations are mirrored 1:1 from the original implementation.

include!("kwdes_tables.rs");

use base64::{engine::general_purpose::STANDARD, Engine};

fn bit_transform(table: &[i16], n: usize, l: u64) -> u64 {
    let mut out = 0u64;
    for (i, &raw_idx) in table.iter().take(n).enumerate() {
        if raw_idx < 0 {
            continue;
        }
        let idx = raw_idx as u32;
        if idx >= 64 {
            continue;
        }
        if (l & (1u64 << idx)) != 0 {
            out |= 1u64 << (i as u32);
        }
    }
    out
}

fn des64(longs: &[u64; 16], l: u64) -> u64 {
    let out = bit_transform(&ARRAY_IP, 64, l);
    let mut ps = [out & 0xffff_ffff, (out & 0xffff_ffff_0000_0000) >> 32];

    for round in 0..16 {
        let mut r = ps[1];
        r = bit_transform(&ARRAY_E, 64, r);
        r ^= longs[round];
        let mut pr = [0u64; 8];
        for (j, slot) in pr.iter_mut().enumerate() {
            *slot = (r >> (j * 8)) & 255;
        }
        let mut s_out = 0u64;
        for sbi in (0..8).rev() {
            let row = (pr[sbi] & 255) as usize;
            s_out = (s_out << 4) | (MATRIX_NS_BOX[sbi][row] as u64);
        }
        r = bit_transform(&ARRAY_P, 32, s_out);
        let left = ps[0];
        ps[0] = ps[1];
        ps[1] = left ^ r;
    }
    ps.reverse();
    let out = ((ps[1] << 32) & 0xffff_ffff_0000_0000) | (ps[0] & 0x0000_0000_ffff_ffff);
    bit_transform(&ARRAY_IP_1, 64, out)
}

fn sub_keys(key: u64, mode: u32) -> [u64; 16] {
    let mut l2 = bit_transform(&ARRAY_PC_1, 56, key);
    let mut longs = [0u64; 16];
    for i in 0..16 {
        let ls = ARRAY_LS[i];
        let mask = ARRAY_LS_MASK[ls as usize];
        l2 = ((l2 & mask) << (28 - ls)) | ((l2 & !mask) >> ls);
        longs[i] = bit_transform(&ARRAY_PC_2, 64, l2);
    }
    if mode == 1 {
        for j in 0..8 {
            longs.swap(j, 15 - j);
        }
    }
    longs
}

fn crypt_encrypt(msg: &[u8], key: &[u8; 8]) -> Vec<u8> {
    let mut key_l = 0u64;
    for (i, b) in key.iter().enumerate() {
        key_l |= (*b as u64) << (i * 8);
    }
    let longs = sub_keys(key_l, 0);
    let full_blocks = msg.len() / 8;
    let mut out = Vec::with_capacity((full_blocks + 1) * 8);
    for block_idx in 0..full_blocks {
        let mut l = 0u64;
        for i in 0..8 {
            l |= (msg[block_idx * 8 + i] as u64) << (i * 8);
        }
        out.extend_from_slice(&des64(&longs, l).to_le_bytes());
    }
    let start = full_blocks * 8;
    let mut tail = 0u64;
    for i in 0..(msg.len() - start) {
        tail |= (msg[start + i] as u64) << (i * 8);
    }
    // Encryption always emits a trailing block (zero padded).
    out.extend_from_slice(&des64(&longs, tail).to_le_bytes());
    out
}

/// Kuwo DES encryption (ECB, zero padded, always appends one trailing block).
pub fn encrypt(msg: &[u8]) -> Vec<u8> {
    crypt_encrypt(msg, b"ylzsxkwm")
}

pub fn encrypt_query(query: &str) -> String {
    STANDARD.encode(encrypt(query.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kuwo_des_matches_node_vector() {
        let q = "corp=kuwo&source=kwplayer_ar_5.1.0.0_B_jiakong_vh.apk&p2p=1&type=convert_url2&sig=0&format=mp3&rid=123456";
        assert_eq!(
            encrypt_query(q),
            "NI8S5evAnmHH4UXcuKKslDk4RFzONrTj1BvCoyMODMTUvpQlWnft3Eccd/NC9JdLFsVy/tvCgksRUHX6eSWQFEXV3zZS3yrqb2ASAUwCJKYLJ6ShYiU19qWNmoyxI7Y+nHiJEshlvqMdPf7smdueJQ=="
        );
    }
}
