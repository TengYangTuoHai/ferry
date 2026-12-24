//! Text file decoding / encoding for the built-in editor.
//!
//! Detects UTF-8, UTF-16 (LE/BE, with or without BOM) and GBK, normalizes
//! line endings for editing, and restores the original encoding, BOM and
//! line endings on save.

use encoding_rs::{GBK, UTF_16BE, UTF_16LE};
use serde::Deserialize;

pub const MAX_EDITOR_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct DecodedText {
    pub content: String,
    pub encoding: String,
    pub bom: bool,
    pub line_ending: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveOptions {
    #[serde(default)]
    pub encoding: Option<String>,
    #[serde(default)]
    pub bom: Option<bool>,
    #[serde(default)]
    pub line_ending: Option<String>,
}

pub fn parse_options(raw: Option<&str>) -> SaveOptions {
    raw.and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default()
}

fn guess_utf16(bytes: &[u8]) -> Option<&'static encoding_rs::Encoding> {
    let limit = bytes.len().min(4096);
    if limit < 8 {
        return None;
    }
    let mut even_zero = 0usize;
    let mut odd_zero = 0usize;
    for (index, byte) in bytes[..limit].iter().enumerate() {
        if *byte == 0 {
            if index % 2 == 0 {
                even_zero += 1;
            } else {
                odd_zero += 1;
            }
        }
    }
    let pairs = limit / 2;
    if pairs == 0 {
        return None;
    }
    // ASCII-heavy UTF-16LE has zeros in odd positions, BE in even ones.
    if odd_zero * 100 >= pairs * 30 && even_zero * 100 <= pairs * 5 {
        Some(UTF_16LE)
    } else if even_zero * 100 >= pairs * 30 && odd_zero * 100 <= pairs * 5 {
        Some(UTF_16BE)
    } else {
        None
    }
}

fn decode_with(
    encoding: &'static encoding_rs::Encoding,
    bytes: &[u8],
    name: &str,
) -> Result<String, String> {
    let (text, had_errors) = encoding.decode_without_bom_handling(bytes);
    if had_errors {
        return Err(format!("NON_UTF8:文件包含无效的 {name} 字节"));
    }
    Ok(text.into_owned())
}

fn detect_line_ending(text: &str) -> String {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count().saturating_sub(crlf);
    let cr = text.matches('\r').count().saturating_sub(crlf);
    if crlf > lf && crlf > cr {
        "crlf".to_owned()
    } else if cr > lf && cr > crlf {
        "cr".to_owned()
    } else {
        "lf".to_owned()
    }
}

fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

pub fn decode(bytes: &[u8]) -> Result<DecodedText, String> {
    if bytes.len() as u64 > MAX_EDITOR_BYTES {
        return Err(format!(
            "FILE_TOO_LARGE:文件大小 {} 字节，超过编辑器 2 MB 上限",
            bytes.len()
        ));
    }

    let (text, encoding, bom) = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let text = std::str::from_utf8(&bytes[3..])
            .map_err(|_| "NON_UTF8:文件不是有效的 UTF-8 文本".to_owned())?;
        (text.to_owned(), "utf-8", true)
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        (decode_with(UTF_16LE, &bytes[2..], "UTF-16LE")?, "utf-16le", true)
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        (decode_with(UTF_16BE, &bytes[2..], "UTF-16BE")?, "utf-16be", true)
    } else if bytes.iter().take(8192).any(|b| *b == 0) {
        match guess_utf16(bytes) {
            Some(encoding) if encoding == UTF_16LE => {
                (decode_with(UTF_16LE, bytes, "UTF-16LE")?, "utf-16le", false)
            }
            Some(_) => (decode_with(UTF_16BE, bytes, "UTF-16BE")?, "utf-16be", false),
            None => return Err("BINARY_FILE:二进制文件暂不支持内置编辑器".to_owned()),
        }
    } else if let Ok(text) = std::str::from_utf8(bytes) {
        (text.to_owned(), "utf-8", false)
    } else {
        match GBK.decode_without_bom_handling_and_without_replacement(bytes) {
            Some(text) => (text.into_owned(), "gbk", false),
            None => {
                return Err("NON_UTF8:文件不是 UTF-8 / UTF-16 / GBK 文本，暂不支持编辑".to_owned())
            }
        }
    };

    let text = text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned();
    let line_ending = detect_line_ending(&text);
    let content = normalize(&text);
    if content
        .chars()
        .any(|c| c < ' ' && c != '\n' && c != '\t')
    {
        return Err("BINARY_FILE:二进制文件暂不支持内置编辑器".to_owned());
    }
    Ok(DecodedText {
        content,
        encoding: encoding.to_owned(),
        bom,
        line_ending,
    })
}

pub fn encode(
    content: &str,
    encoding: &str,
    bom: bool,
    line_ending: &str,
) -> Result<Vec<u8>, String> {
    let normalized = normalize(content);
    let text = match line_ending {
        "crlf" => normalized.replace('\n', "\r\n"),
        "cr" => normalized.replace('\n', "\r"),
        _ => normalized,
    };
    let encoding = encoding.trim().to_ascii_lowercase();
    match encoding.as_str() {
        "utf-16le" | "utf16le" | "utf-16" => {
            let mut out = Vec::with_capacity(text.len() * 2 + 2);
            if bom {
                out.extend_from_slice(&[0xFF, 0xFE]);
            }
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            Ok(out)
        }
        "utf-16be" | "utf16be" => {
            let mut out = Vec::with_capacity(text.len() * 2 + 2);
            if bom {
                out.extend_from_slice(&[0xFE, 0xFF]);
            }
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_be_bytes());
            }
            Ok(out)
        }
        "gbk" | "gb18030" => {
            let (bytes, _, had_errors) = GBK.encode(&text);
            if had_errors {
                return Err("内容包含 GBK 无法表示的字符，请改用 UTF-8 保存".to_owned());
            }
            Ok(bytes.into_owned())
        }
        _ => {
            let mut out = Vec::with_capacity(text.len() + 3);
            if bom {
                out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            }
            out.extend_from_slice(text.as_bytes());
            Ok(out)
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_utf8_bom_and_crlf() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("hello\r\nworld\r\n".as_bytes());
        let decoded = decode(&bytes).unwrap();
        assert_eq!(decoded.content, "hello\nworld\n");
        assert_eq!(decoded.encoding, "utf-8");
        assert!(decoded.bom);
        assert_eq!(decoded.line_ending, "crlf");
        let back = encode(&decoded.content, &decoded.encoding, true, "crlf").unwrap();
        assert_eq!(back, bytes);
    }

    #[test]
    fn decodes_utf16le_without_bom() {
        let text = "你好\r\nFerry";
        let mut bytes = Vec::new();
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        let decoded = decode(&bytes).unwrap();
        assert_eq!(decoded.content, "你好\nFerry");
        assert_eq!(decoded.encoding, "utf-16le");
        assert!(!decoded.bom);
        assert_eq!(decoded.line_ending, "crlf");
    }

    #[test]
    fn decodes_and_encodes_gbk() {
        let bytes = [0xD6, 0xD0, 0xCE, 0xC4]; // 中文
        let decoded = decode(&bytes).unwrap();
        assert_eq!(decoded.content, "中文");
        assert_eq!(decoded.encoding, "gbk");
        assert_eq!(encode("中文", "gbk", false, "lf").unwrap(), bytes);
    }

    #[test]
    fn rejects_binary() {
        let bytes = [0x89, b'P', b'N', b'G', 0, 1, 2, 3];
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn roundtrips_empty_and_utf16be_bom_and_rejects_unencodable_gbk() {
        let empty = decode(&[]).unwrap();
        assert_eq!(empty.content, "");
        assert_eq!(empty.encoding, "utf-8");
        assert!(!empty.bom);
        assert_eq!(empty.line_ending, "lf");

        let mut be = vec![0xFE, 0xFF];
        for unit in "Ferry\n渡船".encode_utf16() {
            be.extend_from_slice(&unit.to_be_bytes());
        }
        let decoded = decode(&be).unwrap();
        assert_eq!(decoded.encoding, "utf-16be");
        assert!(decoded.bom);
        assert_eq!(decoded.content, "Ferry\n渡船");
        assert_eq!(encode(&decoded.content, "utf-16be", true, "lf").unwrap(), be);

        assert!(encode("🚀", "gbk", false, "lf").is_err());
    }
}
