use super::{Conversion, NAMESPACE_PREFIXES, Token};

impl<'a> Token<'a> {
    pub(super) fn parse(raw: &'a str) -> Self {
        if let Some((key, suffix)) = raw.rsplit_once('|') {
            let conversion = match suffix {
                "str" => Some(Conversion::String),
                "int" => Some(Conversion::Integer),
                "float" => Some(Conversion::Float),
                "bool" => Some(Conversion::Boolean),
                _ => None,
            };
            if conversion.is_some() {
                return Self {
                    raw,
                    key,
                    conversion,
                };
            }
        }

        Self {
            raw,
            key: raw,
            conversion: None,
        }
    }
}

pub(super) fn exact_token(input: &str) -> Option<&str> {
    let rest = input.strip_prefix("${")?;
    let end = find_token_end(rest)?;
    if end != rest.len() - 1 {
        return None;
    }
    let token = &rest[..end];
    is_recognized_token(token).then_some(token)
}

pub(super) fn is_recognized_token(token: &str) -> bool {
    NAMESPACE_PREFIXES
        .iter()
        .any(|prefix| token.starts_with(prefix))
}

pub(super) fn find_token_end(tail: &str) -> Option<usize> {
    let bytes = tail.as_bytes();
    let mut depth = 1usize;
    let mut index = 0usize;

    while index < bytes.len() {
        if bytes[index] == b'$' && index + 1 < bytes.len() && bytes[index + 1] == b'{' {
            depth += 1;
            index += 2;
        } else if bytes[index] == b'}' {
            depth -= 1;
            if depth == 0 {
                return Some(index);
            }
            index += 1;
        } else {
            index += 1;
        }
    }

    None
}

pub(super) fn dollar_run_before(text: &str, index: usize) -> usize {
    let bytes = text.as_bytes();
    let mut run = 0usize;
    let mut position = index;
    while position > 0 && bytes[position - 1] == b'$' {
        run += 1;
        position -= 1;
    }
    run
}

pub(super) fn push_dollars(output: &mut String, count: usize) {
    for _ in 0..count {
        output.push('$');
    }
}
