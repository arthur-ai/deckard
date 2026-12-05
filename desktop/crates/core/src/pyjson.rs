//! `json.loads` on bytes, as CPython 3.13 reads them: what it accepts, and the message it
//! gives when it does not.
//!
//! The envelope quotes the parser's message in a scan outcome
//! (`payload is not valid JSON: Expecting ',' delimiter: line 1 column 4 (char 3)`), and the
//! harness diffs outcomes, so a strict parser with its own messages will not do. Python
//! also accepts what strict JSON refuses: `NaN`, `Infinity`, lone surrogates, duplicate
//! keys (the last wins), integers of any size.
//!
//! The input is decoded first, as `json.detect_encoding` picks: UTF-8 (a BOM dropped), or
//! UTF-16/32 by BOM or by where the NUL bytes fall. Positions in a decode error are in
//! bytes; positions in a parse error are in characters, so the parser works on chars.
//!
//! DIFFERENCES: a lone surrogate is read as U+FFFD (a Rust string cannot hold one); a
//! UTF-16/32 decode error's message is approximate; Python's 4300-digit limit on an
//! integer, which raises a ValueError the envelope does not catch, is not applied.

use indexmap::IndexMap;

/// A parsed value, typed as Python types it.
#[derive(Debug, Clone, PartialEq)]
pub enum PyValue {
    None,
    Bool(bool),
    Int,
    Float,
    Str(String),
    List(Vec<PyValue>),
    Dict(IndexMap<String, PyValue>),
}

impl PyValue {
    /// `type(v).__name__`.
    pub fn type_name(&self) -> &'static str {
        match self {
            PyValue::None => "NoneType",
            PyValue::Bool(_) => "bool",
            PyValue::Int => "int",
            PyValue::Float => "float",
            PyValue::Str(_) => "str",
            PyValue::List(_) => "list",
            PyValue::Dict(_) => "dict",
        }
    }
}

/// Containers nested this deep raise RecursionError in CPython 3.13 (measured: the
/// 9999th container entered).
const MAX_DEPTH: usize = 9999;

/// `json.loads(raw)`, or the text of the exception the envelope catches.
pub fn loads(raw: &[u8]) -> Result<PyValue, String> {
    let text = decode(raw)?;
    let chars: Vec<char> = text.chars().collect();
    // Deep nesting recurses; give it the stack CPython's limit allows for.
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(512 << 20)
            .spawn_scoped(s, || Parser { s: &chars, depth: 0 }.document())
            .map_err(|e| e.to_string())?
            .join()
            .unwrap_or_else(|_| Err("the JSON parser failed".into()))
    })
}

fn decode(b: &[u8]) -> Result<String, String> {
    match detect_encoding(b) {
        Encoding::Utf8 => {
            let body = b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b);
            std::str::from_utf8(body).map(str::to_string).map_err(|e| {
                let offset = b.len() - body.len();
                let start = e.valid_up_to();
                let (end, reason) = match e.error_len() {
                    None => (body.len(), "unexpected end of data"),
                    Some(n) => {
                        let first = body[start];
                        let reason = if (0x80..=0xc1).contains(&first) || first >= 0xf5 {
                            "invalid start byte"
                        } else {
                            "invalid continuation byte"
                        };
                        (start + n, reason)
                    }
                };
                let (start, end) = (start + offset, end + offset);
                if end - start == 1 {
                    format!("'utf-8' codec can't decode byte 0x{:02x} in position {start}: {reason}", b[start])
                } else {
                    format!("'utf-8' codec can't decode bytes in position {start}-{}: {reason}", end - 1)
                }
            })
        }
        Encoding::Utf16 { big, bom } => {
            let body = if bom { &b[2..] } else { b };
            if body.len() % 2 == 1 {
                return Err(format!(
                    "'utf-16-{}' codec can't decode byte 0x{:02x} in position {}: truncated data",
                    if big { "be" } else { "le" },
                    body[body.len() - 1],
                    b.len() - 1
                ));
            }
            let units = body.chunks(2).map(|c| if big { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) });
            Ok(char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')).collect())
        }
        Encoding::Utf32 { big, bom } => {
            let body = if bom { &b[4..] } else { b };
            if body.len() % 4 != 0 {
                return Err(format!("'utf-32-{}' codec can't decode bytes: truncated data", if big { "be" } else { "le" }));
            }
            body.chunks(4)
                .map(|c| {
                    let a = [c[0], c[1], c[2], c[3]];
                    let n = if big { u32::from_be_bytes(a) } else { u32::from_le_bytes(a) };
                    char::from_u32(n).ok_or_else(|| "'utf-32' codec can't decode bytes: code point not in range(0x110000)".to_string())
                })
                .collect()
        }
    }
}

enum Encoding {
    Utf8,
    Utf16 { big: bool, bom: bool },
    Utf32 { big: bool, bom: bool },
}

/// `json.detect_encoding`.
fn detect_encoding(b: &[u8]) -> Encoding {
    if b.starts_with(b"\xef\xbb\xbf") {
        return Encoding::Utf8;
    }
    if b.starts_with(b"\xff\xfe\x00\x00") {
        return Encoding::Utf32 { big: false, bom: true };
    }
    if b.starts_with(b"\x00\x00\xfe\xff") {
        return Encoding::Utf32 { big: true, bom: true };
    }
    if b.starts_with(b"\xff\xfe") {
        return Encoding::Utf16 { big: false, bom: true };
    }
    if b.starts_with(b"\xfe\xff") {
        return Encoding::Utf16 { big: true, bom: true };
    }
    if b.len() >= 4 {
        if b[0] == 0 {
            return if b[1] != 0 { Encoding::Utf16 { big: true, bom: false } } else { Encoding::Utf32 { big: true, bom: false } };
        }
        if b[1] == 0 {
            return if b[2] != 0 || b[3] != 0 {
                Encoding::Utf16 { big: false, bom: false }
            } else {
                Encoding::Utf32 { big: false, bom: false }
            };
        }
    } else if b.len() == 2 {
        if b[0] == 0 {
            return Encoding::Utf16 { big: true, bom: false };
        }
        if b[1] == 0 {
            return Encoding::Utf16 { big: false, bom: false };
        }
    }
    Encoding::Utf8
}

struct Parser<'a> {
    s: &'a [char],
    depth: usize,
}

const WS: [char; 4] = [' ', '\t', '\n', '\r'];

impl Parser<'_> {
    /// `JSONDecodeError`'s text for a failure at char `pos`.
    fn err(&self, msg: &str, pos: usize) -> String {
        let before = &self.s[..pos.min(self.s.len())];
        let line = before.iter().filter(|c| **c == '\n').count() + 1;
        let col = match before.iter().rposition(|c| *c == '\n') {
            Some(nl) => pos - nl,
            None => pos + 1,
        };
        format!("{msg}: line {line} column {col} (char {pos})")
    }

    fn skip_ws(&self, mut i: usize) -> usize {
        while i < self.s.len() && WS.contains(&self.s[i]) {
            i += 1;
        }
        i
    }

    fn document(&mut self) -> Result<PyValue, String> {
        let start = self.skip_ws(0);
        let (value, end) = self.value(start)?;
        let end = self.skip_ws(end);
        if end != self.s.len() {
            return Err(self.err("Extra data", end));
        }
        Ok(value)
    }

    fn at(&self, i: usize, lit: &str) -> bool {
        let lit: Vec<char> = lit.chars().collect();
        self.s.len() >= i + lit.len() && self.s[i..i + lit.len()] == lit[..]
    }

    /// `scan_once` at `i`: a value and where it ends.
    fn value(&mut self, i: usize) -> Result<(PyValue, usize), String> {
        let expecting = || self.err("Expecting value", i);
        let Some(&c) = self.s.get(i) else { return Err(expecting()) };
        match c {
            '"' => self.string(i + 1).map(|(s, e)| (PyValue::Str(s), e)),
            '{' => self.container(i + 1, true),
            '[' => self.container(i + 1, false),
            'n' if self.at(i, "null") => Ok((PyValue::None, i + 4)),
            't' if self.at(i, "true") => Ok((PyValue::Bool(true), i + 4)),
            'f' if self.at(i, "false") => Ok((PyValue::Bool(false), i + 5)),
            'N' if self.at(i, "NaN") => Ok((PyValue::Float, i + 3)),
            'I' if self.at(i, "Infinity") => Ok((PyValue::Float, i + 8)),
            '-' if self.at(i, "-Infinity") => Ok((PyValue::Float, i + 9)),
            _ => self.number(i).ok_or_else(expecting),
        }
    }

    /// `-?(?:0|[1-9]\d*)(\.\d+)?([eE][-+]?\d+)?`, ASCII digits only as the C scanner reads.
    fn number(&self, i: usize) -> Option<(PyValue, usize)> {
        let digit = |j: usize| self.s.get(j).is_some_and(|c| c.is_ascii_digit());
        let mut j = i;
        if self.s.get(j) == Some(&'-') {
            j += 1;
        }
        match self.s.get(j) {
            Some('0') => j += 1,
            Some(c) if ('1'..='9').contains(c) => {
                while digit(j) {
                    j += 1;
                }
            }
            _ => return None,
        }
        let mut float = false;
        if self.s.get(j) == Some(&'.') && digit(j + 1) {
            j += 1;
            while digit(j) {
                j += 1;
            }
            float = true;
        }
        if matches!(self.s.get(j), Some('e' | 'E')) {
            let mut k = j + 1;
            if matches!(self.s.get(k), Some('+' | '-')) {
                k += 1;
            }
            if digit(k) {
                while digit(k) {
                    k += 1;
                }
                j = k;
                float = true;
            }
        }
        Some((if float { PyValue::Float } else { PyValue::Int }, j))
    }

    /// `scanstring`, from just past the opening quote.
    fn string(&self, start: usize) -> Result<(String, usize), String> {
        let unterminated = || self.err("Unterminated string starting at", start - 1);
        let mut out = String::new();
        let mut i = start;
        loop {
            let Some(&c) = self.s.get(i) else { return Err(unterminated()) };
            match c {
                '"' => return Ok((out, i + 1)),
                '\\' => {
                    let Some(&e) = self.s.get(i + 1) else { return Err(unterminated()) };
                    let simple = match e {
                        '"' => Some('"'),
                        '\\' => Some('\\'),
                        '/' => Some('/'),
                        'b' => Some('\u{8}'),
                        'f' => Some('\u{c}'),
                        'n' => Some('\n'),
                        'r' => Some('\r'),
                        't' => Some('\t'),
                        'u' => None,
                        _ => return Err(self.err("Invalid \\escape", i)),
                    };
                    if let Some(ch) = simple {
                        out.push(ch);
                        i += 2;
                        continue;
                    }
                    let first = self.hex4(i + 2).ok_or_else(|| self.err("Invalid \\uXXXX escape", i + 1))?;
                    i += 6;
                    if (0xd800..0xdc00).contains(&first) && self.at(i, "\\u") {
                        let second = self.hex4(i + 2).ok_or_else(|| self.err("Invalid \\uXXXX escape", i + 1))?;
                        if (0xdc00..0xe000).contains(&second) {
                            let code = 0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00);
                            out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                            i += 6;
                            continue;
                        }
                    }
                    out.push(char::from_u32(first).unwrap_or('\u{fffd}'));
                }
                c if (c as u32) < 0x20 => return Err(self.err("Invalid control character at", i)),
                c => {
                    out.push(c);
                    i += 1;
                }
            }
        }
    }

    fn hex4(&self, i: usize) -> Option<u32> {
        let digits = self.s.get(i..i + 4)?;
        digits.iter().try_fold(0u32, |acc, c| c.to_digit(16).map(|d| acc * 16 + d))
    }

    /// `JSONObject` / `JSONArray`, from just past the bracket.
    fn container(&mut self, start: usize, object: bool) -> Result<(PyValue, usize), String> {
        self.depth += 1;
        if self.depth >= MAX_DEPTH {
            return Err(format!(
                "maximum recursion depth exceeded while decoding a JSON {} from a unicode string",
                if object { "object" } else { "array" }
            ));
        }
        let result = if object { self.object(start) } else { self.array(start) };
        self.depth -= 1;
        result
    }

    fn array(&mut self, start: usize) -> Result<(PyValue, usize), String> {
        let mut items = Vec::new();
        let mut i = self.skip_ws(start);
        if self.s.get(i) == Some(&']') {
            return Ok((PyValue::List(items), i + 1));
        }
        loop {
            let (v, end) = self.value(i)?;
            items.push(v);
            i = self.skip_ws(end);
            match self.s.get(i) {
                Some(']') => return Ok((PyValue::List(items), i + 1)),
                Some(',') => {}
                _ => return Err(self.err("Expecting ',' delimiter", i)),
            }
            let comma = i;
            i = self.skip_ws(i + 1);
            if self.s.get(i) == Some(&']') {
                return Err(self.err("Illegal trailing comma before end of array", comma));
            }
        }
    }

    fn object(&mut self, start: usize) -> Result<(PyValue, usize), String> {
        let mut map = IndexMap::new();
        let mut i = self.skip_ws(start);
        match self.s.get(i) {
            Some('}') => return Ok((PyValue::Dict(map), i + 1)),
            Some('"') => {}
            _ => return Err(self.err("Expecting property name enclosed in double quotes", i)),
        }
        loop {
            let (key, end) = self.string(i + 1)?;
            i = self.skip_ws(end);
            if self.s.get(i) != Some(&':') {
                return Err(self.err("Expecting ':' delimiter", i));
            }
            i = self.skip_ws(i + 1);
            let (v, end) = self.value(i)?;
            // A repeated key keeps its first position and takes the last value, as a dict does.
            map.insert(key, v);
            i = self.skip_ws(end);
            match self.s.get(i) {
                Some('}') => return Ok((PyValue::Dict(map), i + 1)),
                Some(',') => {}
                _ => return Err(self.err("Expecting ',' delimiter", i)),
            }
            let comma = i;
            i = self.skip_ws(i + 1);
            match self.s.get(i) {
                Some('"') => {}
                Some('}') => return Err(self.err("Illegal trailing comma before end of object", comma)),
                _ => return Err(self.err("Expecting property name enclosed in double quotes", i)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each message as CPython 3.13 (the engine image's) gives it.
    #[test]
    fn messages_match_cpython() {
        let cases: &[(&[u8], &str)] = &[
            (b"", "Expecting value: line 1 column 1 (char 0)"),
            (b" ", "Expecting value: line 1 column 2 (char 1)"),
            (b"[1,", "Expecting value: line 1 column 4 (char 3)"),
            (b"[1,]", "Illegal trailing comma before end of array: line 1 column 3 (char 2)"),
            (b"{\"a\":1,}", "Illegal trailing comma before end of object: line 1 column 7 (char 6)"),
            (b"{\"a\" 1}", "Expecting ':' delimiter: line 1 column 6 (char 5)"),
            (b"{a:1}", "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)"),
            (b"[1 2]", "Expecting ',' delimiter: line 1 column 4 (char 3)"),
            (b"\"abc", "Unterminated string starting at: line 1 column 1 (char 0)"),
            (b"\"a\x01\"", "Invalid control character at: line 1 column 3 (char 2)"),
            (b"\"\\x\"", "Invalid \\escape: line 1 column 2 (char 1)"),
            (b"\"\\u12\"", "Invalid \\uXXXX escape: line 1 column 3 (char 2)"),
            (b"\"\\ud800\\u12\"", "Invalid \\uXXXX escape: line 1 column 9 (char 8)"),
            (b"[1]x", "Extra data: line 1 column 4 (char 3)"),
            (b"01", "Extra data: line 1 column 2 (char 1)"),
            (b"1.", "Extra data: line 1 column 2 (char 1)"),
            (b"[nul]", "Expecting value: line 1 column 2 (char 1)"),
            (b"\n\n  [1,\n 2,]", "Illegal trailing comma before end of array: line 4 column 3 (char 10)"),
            (b"{\"a\":1,\"b\"}", "Expecting ':' delimiter: line 1 column 11 (char 10)"),
            (b"{\"a\"", "Expecting ':' delimiter: line 1 column 5 (char 4)"),
            (b"{\"a\":1,", "Expecting property name enclosed in double quotes: line 1 column 8 (char 7)"),
            (b"{\"a", "Unterminated string starting at: line 1 column 2 (char 1)"),
            (b"[1,\n", "Expecting value: line 2 column 1 (char 4)"),
            ("\"\u{e9}\" x".as_bytes(), "Extra data: line 1 column 5 (char 4)"),
            (b"[1.5e]", "Expecting ',' delimiter: line 1 column 5 (char 4)"),
            (b"\xef\xbb\xbf[1,]", "Illegal trailing comma before end of array: line 1 column 3 (char 2)"),
            (b"\xff[]", "'utf-8' codec can't decode byte 0xff in position 0: invalid start byte"),
            (b"[\"\xc3\"]", "'utf-8' codec can't decode byte 0xc3 in position 2: invalid continuation byte"),
            (b"[\"\xe2\x82\"]", "'utf-8' codec can't decode bytes in position 2-3: invalid continuation byte"),
            (b"\x00[", "Expecting value: line 1 column 2 (char 1)"),
        ];
        for (input, want) in cases {
            assert_eq!(loads(input).unwrap_err(), *want, "{}", String::from_utf8_lossy(input));
        }
        let deep = |d: usize| [b"[".repeat(d), b"]".repeat(d)].concat();
        assert!(loads(&deep(9998)).is_ok());
        assert_eq!(
            loads(&deep(9999)).unwrap_err(),
            "maximum recursion depth exceeded while decoding a JSON array from a unicode string"
        );
    }

    #[test]
    fn python_accepts() {
        assert_eq!(loads(b"[NaN, -Infinity, 1e999, 10]").unwrap(), PyValue::List(vec![PyValue::Float, PyValue::Float, PyValue::Float, PyValue::Int]));
        assert_eq!(loads(b"\"\\ud83d\\ude00\"").unwrap(), PyValue::Str("\u{1f600}".into()));
        let PyValue::Dict(d) = loads(b"{\"a\":1,\"b\":2,\"a\":\"x\"}").unwrap() else { panic!() };
        assert_eq!(d.keys().collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(d["a"], PyValue::Str("x".into()));
    }
}
