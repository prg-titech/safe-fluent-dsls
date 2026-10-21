use std::error::Error;
use std::fmt::Display;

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
    use crate::java::string::convert::decode_java_escape_sequences;

    #[test]
    fn test_normal_escape_sequences() {
        assert_eq!(
            decode_java_escape_sequences(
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
            decode_java_escape_sequences(
                r#"This is just a normal string without any escape sequences"#
            )
            .unwrap(),
            r#"This is just a normal string without any escape sequences"#.to_owned()
        )
    }

    #[test]
    fn test_unicode_escape() {
        assert_eq!(
            decode_java_escape_sequences(r#"\u1234\u5678\u9abc\u9DEF\uFEAD\ubeef\ud83d\ude0e"#)
                .unwrap(),
            "\u{1234}\u{5678}\u{9abc}\u{9DEF}\u{FEAD}\u{beef}\u{1F60E}".to_owned()
        )
    }

    #[test]
    fn test_octal_escape() {
        for byte in 0..=255u8 {
            let to_decode = format!("\\{byte:o}");
            assert_eq!(
                decode_java_escape_sequences(&to_decode).unwrap().as_bytes(),
                &[byte]
            );
        }
    }
}
