use std::io::Read;

use crate::qrc_tdes::triple_des_decrypt;

const QRC_KEY: &[u8; 24] = b"!@#)(*$%123ZXC!@!@#)(NHL";

/// Decrypt an encrypted QRC lyric string (hex encoded) using TripleDES + zlib.
/// Ported from the Node implementation (LDDC).
pub fn decrypt_qrc(encrypted_hex: &str) -> Result<String, String> {
    if encrypted_hex.trim().is_empty() {
        return Err("没有可解密的数据".to_string());
    }
    let hex_clean: Vec<u8> = encrypted_hex
        .bytes()
        .filter(|b| b.is_ascii_hexdigit())
        .collect();
    let mut encrypted: Vec<u8> = Vec::with_capacity(hex_clean.len() / 2);
    for pair in hex_clean.chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16).unwrap_or(0) as u8;
        let lo = (pair[1] as char).to_digit(16).unwrap_or(0) as u8;
        encrypted.push((hi << 4) | lo);
    }
    if encrypted.is_empty() {
        return Err("没有可解密的数据".to_string());
    }
    // Node's implementation processes 8-byte chunks; missing trailing bytes are zero.
    let rem = encrypted.len() % 8;
    if rem != 0 {
        encrypted.resize(encrypted.len() + (8 - rem), 0);
    }

    let mut decrypted = encrypted;
    triple_des_decrypt(&mut decrypted, QRC_KEY);

    // 1) zlib header
    let mut out = Vec::new();
    if flate2::read::ZlibDecoder::new(decrypted.as_slice())
        .read_to_end(&mut out)
        .is_ok()
    {
        return Ok(String::from_utf8_lossy(&out).into_owned());
    }
    // 2) raw deflate
    let mut out = Vec::new();
    if flate2::read::DeflateDecoder::new(decrypted.as_slice())
        .read_to_end(&mut out)
        .is_ok()
    {
        return Ok(String::from_utf8_lossy(&out).into_owned());
    }
    // 3) gzip
    let mut out = Vec::new();
    if flate2::read::GzDecoder::new(decrypted.as_slice())
        .read_to_end(&mut out)
        .is_ok()
    {
        return Ok(String::from_utf8_lossy(&out).into_owned());
    }
    // 4) maybe not compressed at all
    let raw = String::from_utf8_lossy(&decrypted).into_owned();
    if raw.contains('[') || raw.contains('<') {
        return Ok(raw);
    }
    Err("无法解压数据".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qrc_rejects_empty() {
        assert!(decrypt_qrc("").is_err());
        assert!(decrypt_qrc("   ").is_err());
    }

    #[test]
    fn qrc_roundtrip() {
        use flate2::write::ZlibEncoder;
        use flate2::Compression;
        use std::io::Write;

        let text = "[ti:测试]\n[00:00.00]Hello Ame\n<QrcInfos>test</QrcInfos>";
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(text.as_bytes()).unwrap();
        let mut compressed = enc.finish().unwrap();
        while compressed.len() % 8 != 0 {
            compressed.push(0);
        }
        crate::qrc_tdes::triple_des_encrypt(&mut compressed, QRC_KEY);
        let hex = hex::encode(compressed);
        assert_eq!(decrypt_qrc(&hex).unwrap(), text);
    }
}
