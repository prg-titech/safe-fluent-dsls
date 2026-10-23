use dashmap::DashMap;
use regex::{Captures, Regex};
use std::fmt::Display;
use std::sync::LazyLock;
use std::{error::Error, sync::Arc};

use crate::document::virtual_document::{Token, TokenRange};

static JAVA_ESCAPE_SEQUENCE_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"\\(?:(?<pair>u*(?<high>[dD][89abAB][0-9a-fA-F]{2})\\u*(?<low>[dD][c-fC-F][0-9a-fA-F]{2}))|(?:u*(?<unicode>[0-9a-fA-F]{4}))|(?<octal>(?:(?:[0-3][0-7]{2})|(?:[0-7]{1,2})))|(?<regular>[bstnfr"'\\]))"#).unwrap()
});

static ESCAPE_SEQUENCE_CACHE: LazyLock<DashMap<JavaEscapeSequence, Arc<str>>> =
    LazyLock::new(|| DashMap::new());

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
enum JavaEscapeSequence {
    Regular(char),
    Octal(u8),
    Unicode(u16),
    SurrogatePair(u16, u16),
}

impl JavaEscapeSequence {
    fn from_captures(m: Captures<'_>) -> Self {
        if let Some(regular) = m.name("regular") {
            JavaEscapeSequence::Regular(regular.as_str().chars().next().unwrap())
        } else if let Some(octal) = m.name("octal") {
            JavaEscapeSequence::Octal(u8::from_str_radix(octal.as_str(), 8).unwrap())
        } else if let Some(unicode) = m.name("unicode") {
            JavaEscapeSequence::Unicode(u16::from_str_radix(unicode.as_str(), 16).unwrap())
        } else if let (Some(high), Some(low)) = (m.name("high"), m.name("low")) {
            JavaEscapeSequence::SurrogatePair(
                u16::from_str_radix(high.as_str(), 16).unwrap(),
                u16::from_str_radix(low.as_str(), 16).unwrap(),
            )
        } else {
            unreachable!()
        }
    }

    fn map_regular_escape_sequence(c: char) -> &'static str {
        match c {
            'b' => "\u{0008}",
            's' => "\u{0020}",
            't' => "\u{0009}",
            'n' => "\u{000a}",
            'f' => "\u{000c}",
            'r' => "\u{000d}",
            '"' => "\u{0022}",
            '\'' => "\u{0027}",
            '\\' => "\u{005c}",
            _ => unreachable!(),
        }
    }

    fn compute_map(self) -> Result<Arc<str>, UnknownEscapeSequenceError> {
        match self {
            JavaEscapeSequence::SurrogatePair(high, low) => {
                let error = UnknownEscapeSequenceError {
                    raw_char: ((high as u32) << 16) | low as u32,
                };
                char::decode_utf16([high, low])
                    .next()
                    .ok_or_else(|| error.clone())
                    .and_then(|c| c.map_err(|_| error))
                    .map(|c| c.to_string().into())
            }
            JavaEscapeSequence::Unicode(codepoint) => {
                let error = UnknownEscapeSequenceError {
                    raw_char: format!("{codepoint:x}").as_bytes()[0..4]
                        .into_iter()
                        .enumerate()
                        .map(|(i, &b)| (b as u32) << (8 * (3 - i)))
                        .sum(),
                };
                char::decode_utf16([codepoint])
                    .next()
                    .ok_or(error.clone())
                    .and_then(|c| c.map_err(|_| error))
                    .map(|c| c.to_string().into())
            }
            JavaEscapeSequence::Octal(byte) => {
                let error = UnknownEscapeSequenceError {
                    raw_char: format!("{byte:o}").as_bytes()[0..]
                        .into_iter()
                        .enumerate()
                        .map(|(i, &b)| (b as u32) << (8 * (3 - i)))
                        .sum(),
                };
                char::decode_utf16([byte as u16])
                    .next()
                    .ok_or(error.clone())
                    .and_then(|c| c.map_err(|_| error))
                    .map(|c| c.to_string().into())
            }
            JavaEscapeSequence::Regular(c) => Ok(Self::map_regular_escape_sequence(c).into()),
        }
    }

    fn try_map_to_str(self) -> Result<Arc<str>, UnknownEscapeSequenceError> {
        ESCAPE_SEQUENCE_CACHE
            .entry(self)
            .or_try_insert_with(|| self.compute_map())
            .map(|v| v.value().clone())
    }
}

#[derive(Debug, Clone)]
pub struct UnknownEscapeSequenceError {
    pub(crate) raw_char: u32,
}

impl Display for UnknownEscapeSequenceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let escaped = if let Some(c) = char::from_u32(self.raw_char) {
            c.to_string()
        } else {
            "u".to_owned() + &format!("{:x}", self.raw_char)
        };
        write!(f, "Unkown escape sequence: \\{}", escaped)
    }
}

impl Error for UnknownEscapeSequenceError {}

pub fn decode_java_escape_sequences(value: &str) -> Result<String, UnknownEscapeSequenceError> {
    let mut result = String::with_capacity(value.len());
    let result_ptr = result.as_mut_ptr();
    let mut value_index = 0usize;
    let mut result_index = 0usize;
    let mut current_surrogate = None;
    let mut previous_surrogate = None;
    while value_index < value.len() {
        let mut char_length = u8::leading_ones(value.as_bytes()[value_index]) as usize;
        if char_length == 0 {
            char_length = 1;
        }
        let c = &value[value_index..value_index + char_length];
        if c == "\\" {
            match value.get(value_index + 1..=value_index + 1) {
                None => return Err(UnknownEscapeSequenceError { raw_char: 0 }),
                Some("u") => {
                    if value.as_bytes()[value_index + 2..value_index + 6]
                        .into_iter()
                        .all(|&n| is_ascii_hexadecimal(n))
                    {
                        let codepoint = parse_code_point(&value[value_index + 2..value_index + 6]);
                        let mut decode = if let Some(high_surrogate) = previous_surrogate {
                            char::decode_utf16(vec![high_surrogate, codepoint])
                        } else {
                            char::decode_utf16(vec![codepoint])
                        };
                        match decode.next().unwrap() {
                            Ok(c) => insert_char(c, result_ptr, &mut result_index),
                            Err(e) => {
                                if let Some(_) = decode.next() {
                                    return Err(UnknownEscapeSequenceError {
                                        raw_char: u32::from_str_radix(
                                            &value[value_index + 2..value_index + 6],
                                            16,
                                        )
                                        .unwrap(),
                                    });
                                } else {
                                    current_surrogate = Some(e.unpaired_surrogate());
                                }
                            }
                        }
                    } else {
                        return Err(UnknownEscapeSequenceError {
                            raw_char: value.as_bytes()[value_index + 2..value_index + 6]
                                .into_iter()
                                .enumerate()
                                .map(|(i, &b)| (b as u32) << (8 * (3 - i)))
                                .sum(),
                        });
                    }
                    value_index += 6;
                }
                Some("b") => {
                    insert_str("\u{0008}", result_ptr, &mut result_index);
                    value_index += 2;
                }
                Some("s") => {
                    insert_str("\u{0020}", result_ptr, &mut result_index);
                    value_index += 2;
                }
                Some("t") => {
                    insert_str("\u{0009}", result_ptr, &mut result_index);
                    value_index += 2;
                }
                Some("n") => {
                    insert_str("\u{000a}", result_ptr, &mut result_index);
                    value_index += 2;
                }
                Some("f") => {
                    insert_str("\u{000c}", result_ptr, &mut result_index);
                    value_index += 2;
                }
                Some("r") => {
                    insert_str("\u{000d}", result_ptr, &mut result_index);
                    value_index += 2;
                }
                Some("\"") => {
                    insert_str("\u{0022}", result_ptr, &mut result_index);
                    value_index += 2;
                }
                Some("'") => {
                    insert_str("\u{0027}", result_ptr, &mut result_index);
                    value_index += 2;
                }
                Some("\\") => {
                    insert_str("\u{005c}", result_ptr, &mut result_index);
                    value_index += 2;
                }
                Some("\n\r") | Some("\n") | Some("\r") => {
                    insert_str("\u{000a}", result_ptr, &mut result_index);
                    value_index += 2;
                }
                Some(s) if s >= "0" && s <= "7" => {
                    let mut octal_length = 1;
                    for &c in
                        &value.as_bytes()[value_index + 2..usize::min(value_index + 4, value.len())]
                    {
                        if !is_ascii_octal(c) {
                            break;
                        }
                        octal_length += 1;
                    }
                    if octal_length == 3 && s > "3" {
                        octal_length -= 1;
                    }
                    let byte =
                        u8::from_str_radix(&value[value_index + 1..=value_index + octal_length], 8)
                            .unwrap();
                    insert_bytes(&[byte], result_ptr, &mut result_index);
                    value_index += 1 + octal_length;
                }
                Some(s) => {
                    return Err(UnknownEscapeSequenceError {
                        raw_char: s.chars().next().unwrap() as u32,
                    });
                }
            }
        } else {
            insert_str(c, result_ptr, &mut result_index);
            value_index += char_length;
        }
        previous_surrogate = current_surrogate;
        current_surrogate = None;
    }
    let (_, _, capacity) = result.into_raw_parts();
    Ok(unsafe { String::from_raw_parts(result_ptr, result_index, capacity) })
}

pub fn decode_java_string_into_tokens(
    tokens: &mut TokenRange,
    value: &str,
    delta_line: u32,
    delta_char: u32,
) -> Result<(), UnknownEscapeSequenceError> {
    let mut current_byte_position = 0usize;
    let mut current_token = Token::new(delta_line, delta_char, 0, None);
    for (range, escape_sequence) in JAVA_ESCAPE_SEQUENCE_REGEX
        .captures_iter(value)
        .map(|c| (c.get_match().range(), JavaEscapeSequence::from_captures(c)))
    {
        if current_byte_position < range.start {
            current_token.length = (range.start - current_byte_position) as u32;
            tokens.push(current_token);
            current_token = Token::new(0, 0, 0, None);
        }
        current_token.length = (range.end - range.start) as u32;
        current_token.replacement = Some(escape_sequence.try_map_to_str()?);
        tokens.push(current_token);
        current_token = Token::new(0, 0, 0, None);
        current_byte_position = range.end;
    }
    if value.len() > current_byte_position {
        current_token.length = (value.len() - current_byte_position) as u32;
        tokens.push(current_token);
    }
    Ok(())
}

#[inline]
fn is_ascii_hexadecimal(n: u8) -> bool {
    (n >= 0x30 && n <= 0x39) || (n >= 0x41 && n <= 0x46) || (n >= 0x61 && n <= 0x66)
}

#[inline]
fn is_ascii_octal(n: u8) -> bool {
    n >= 0x30 && n <= 0x37
}

fn parse_code_point(s: &str) -> u16 {
    let mut result = 0u16;
    for i in 0..4 {
        let byte = s.as_bytes()[i];
        let to_add = if byte <= 0x39 {
            byte - 0x30
        } else if byte <= 0x46 {
            byte - 0x37
        } else {
            byte - 0x57
        } as u16;
        result += to_add << (4 * (3 - i))
    }
    result
}

fn insert_char(c: char, buffer_ptr: *mut u8, position: &mut usize) {
    insert_str(&c.to_string(), buffer_ptr, position);
}

fn insert_str(s: &str, buffer_ptr: *mut u8, position: &mut usize) {
    insert_bytes(s.as_bytes(), buffer_ptr, position);
}

fn insert_bytes(s: &[u8], buffer_ptr: *mut u8, position: &mut usize) {
    for i in 0..s.len() {
        unsafe { *(((buffer_ptr as usize) + *position + i) as *mut u8) = s[i] }
    }
    *position += s.len();
}

#[cfg(test)]
mod tests {
    use crate::{
        document::virtual_document::TokenRange,
        java::string::convert::{UnknownEscapeSequenceError, decode_java_string_into_tokens},
    };

    fn to_token_range(s: &str) -> Result<TokenRange, UnknownEscapeSequenceError> {
        let mut buf = TokenRange::default();
        decode_java_string_into_tokens(&mut buf, s, 0, 0)?;
        Ok(buf)
    }

    fn replace_in(s: &str) -> Option<String> {
        to_token_range(s).ok()?.capture(s)
    }

    #[test]
    fn test_normal_escape_sequences() {
        assert_eq!(
            replace_in(
                r#"Hello\sworld\nThis is \"me\" your \'a\' and\tbest\bfucking\fand\rso\\no"#
            )
            .unwrap(),
            "Hello world\nThis is \"me\" your 'a' and\tbest\u{0008}fucking\u{000c}and\rso\\no"
                .to_owned()
        )
    }

    #[test]
    fn test_no_escape_sequences() {
        assert_eq!(
            replace_in(r#"This is just a normal string without any escape sequences"#).unwrap(),
            r#"This is just a normal string without any escape sequences"#.to_owned()
        )
    }

    #[test]
    fn test_unicode_escape() {
        assert_eq!(
            replace_in(r#"\u1234\u5678\u9abc\u9DEF\uFEAD\ubeef\ud83d\ude0e"#).unwrap(),
            "\u{1234}\u{5678}\u{9abc}\u{9DEF}\u{FEAD}\u{beef}\u{1F60E}".to_owned()
        )
    }

    #[test]
    fn test_octal_escape() {
        for byte in 0..=255u8 {
            let expected = char::decode_utf16([byte as u16])
                .next()
                .unwrap()
                .unwrap()
                .to_string();
            let to_decode = format!("\\{byte:o}");
            assert_eq!(&expected, &replace_in(&to_decode).unwrap());
        }
    }

    #[test]
    fn test_generate_tokens() {
        assert_eq!(
            "This is an example\nspanning two lines",
            replace_in(r"This is an example\nspanning two lines").unwrap()
        );
        assert_eq!(
            "\t\tYes this is it\r\nThis is\u{0008}\u{000c}a \"quote'\\",
            replace_in("\\t\\tYes\\sthis is it\\r\\nThis is\\b\\fa \\\"quote\\'\\\\").unwrap()
        );
    }
}
