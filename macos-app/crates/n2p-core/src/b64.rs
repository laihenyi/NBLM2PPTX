//! 純 Rust 標準 Base64（RFC 4648）編解碼。

use std::fmt;

/// Base64 解碼錯誤。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base64Error(pub String);

impl fmt::Display for Base64Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Base64 解碼失敗：{}", self.0)
    }
}

impl std::error::Error for Base64Error {}

type Result<T> = std::result::Result<T, Base64Error>;

const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// 將位元組編碼成標準 Base64 字串（含 `=` 填充）。
pub fn encode(input: &[u8]) -> String {
    if input.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut chunks = input.chunks_exact(3);
    for chunk in chunks.by_ref() {
        let n = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push(TABLE[(n & 0x3F) as usize] as char);
    }
    match chunks.remainder() {
        [a] => {
            let n = (*a as u32) << 16;
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push('=');
            out.push('=');
        }
        [a, b] => {
            let n = ((*a as u32) << 16) | ((*b as u32) << 8);
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

#[inline]
fn decode_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// 解碼標準 Base64 字串（自動忽略 ASCII 空白字元）。
pub fn decode(input: &str) -> Result<Vec<u8>> {
    let filtered: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if filtered.is_empty() {
        return Ok(Vec::new());
    }
    if !filtered.len().is_multiple_of(4) {
        return Err(Base64Error(format!(
            "長度不是 4 的倍數（{}）",
            filtered.len()
        )));
    }
    let mut out = Vec::with_capacity((filtered.len() / 4) * 3);
    let chunk_count = filtered.len() / 4;
    for (idx, chunk) in filtered.chunks_exact(4).enumerate() {
        let is_last = idx + 1 == chunk_count;
        let a = decode_val(chunk[0])
            .ok_or_else(|| Base64Error(format!("不合法的字元：0x{:02x}", chunk[0])))?;
        let b = decode_val(chunk[1])
            .ok_or_else(|| Base64Error(format!("不合法的字元：0x{:02x}", chunk[1])))?;
        if chunk[2] == b'=' {
            if !is_last || chunk[3] != b'=' {
                return Err(Base64Error("填充字元位置不正確".into()));
            }
            if (b & 0x0F) != 0 {
                return Err(Base64Error("結尾非零填充位元".into()));
            }
            out.push((a << 2) | (b >> 4));
        } else if chunk[3] == b'=' {
            if !is_last {
                return Err(Base64Error("填充字元只能出現在結尾".into()));
            }
            let c = decode_val(chunk[2])
                .ok_or_else(|| Base64Error(format!("不合法的字元：0x{:02x}", chunk[2])))?;
            if (c & 0x03) != 0 {
                return Err(Base64Error("結尾非零填充位元".into()));
            }
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        } else {
            let c = decode_val(chunk[2])
                .ok_or_else(|| Base64Error(format!("不合法的字元：0x{:02x}", chunk[2])))?;
            let d = decode_val(chunk[3])
                .ok_or_else(|| Base64Error(format!("不合法的字元：0x{:02x}", chunk[3])))?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
            out.push((c << 6) | d);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4648_test_vectors() {
        let cases = [
            (b"".as_slice(), ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg=="),
            (b"fooba", "Zm9vYmE="),
            (b"foobar", "Zm9vYmFy"),
        ];
        for (raw, expected) in cases {
            assert_eq!(encode(raw), expected);
            assert_eq!(decode(expected).unwrap(), raw);
        }
    }

    #[test]
    fn roundtrip_all_byte_values_and_lengths() {
        let all_bytes: Vec<u8> = (0u8..=255).collect();
        for len in [0, 1, 2, 3, 4, 5, 17, 63, 64, 65, 255, 256] {
            let slice = &all_bytes[..len];
            let encoded = encode(slice);
            let decoded = decode(&encoded).unwrap();
            assert_eq!(decoded, slice);
        }
        // Whitespace tolerance on decode
        let encoded = encode(b"hello world!");
        let with_ws = format!("  {}\n{}\r\n", &encoded[..4], &encoded[4..]);
        assert_eq!(decode(&with_ws).unwrap(), b"hello world!");
    }

    #[test]
    fn rejects_invalid_base64() {
        assert!(decode("abc").is_err());
        assert!(decode("ab=c").is_err());
        assert!(decode("====").is_err());
        assert!(decode("Zm==Zm9v").is_err());
        assert!(decode("Zm9$").is_err());
        assert!(decode("Zh==").is_err()); // non-zero trailing bits
    }
}
