//! Lossless strict JSON primitive scanner rejecting floats, exponents, `-0`, `-1e-60`,
//! `null`, leading zeros, and duplicate keys (including Unicode-escaped duplicates).

use super::MoiricRatchetError;
use std::collections::BTreeSet;

pub(crate) struct StrictJsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> StrictJsonParser<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    pub(crate) fn ws(&mut self) {
        while self
            .bytes
            .get(self.pos)
            .is_some_and(|b| matches!(b, b' ' | b'\n' | b'\r' | b'\t'))
        {
            self.pos += 1;
        }
    }

    pub(crate) fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.bytes.get(self.pos).copied()
    }

    pub(crate) fn take(&mut self, expected: u8) -> bool {
        self.ws();
        if self.bytes.get(self.pos) == Some(&expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    pub(crate) fn parse_string(&mut self, context: &str) -> Result<String, MoiricRatchetError> {
        self.ws();
        if self.bytes.get(self.pos) != Some(&b'"') {
            if self.bytes.get(self.pos..self.pos + 4) == Some(b"null") {
                return Err(MoiricRatchetError::invalid_json(
                    "null_value",
                    format!("{context} must not be null"),
                ));
            }
            return Err(MoiricRatchetError::invalid_json(
                "invalid_string",
                format!("expected JSON string for {context}"),
            ));
        }
        let start = self.pos;
        self.pos += 1;
        let mut escaped = false;
        while let Some(&b) = self.bytes.get(self.pos) {
            self.pos += 1;
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                return serde_json::from_slice::<String>(&self.bytes[start..self.pos]).map_err(
                    |e| {
                        MoiricRatchetError::invalid_json(
                            "invalid_string",
                            format!("malformed JSON string for {context}: {e}"),
                        )
                    },
                );
            }
        }
        Err(MoiricRatchetError::invalid_json(
            "unterminated_string",
            format!("unterminated JSON string for {context}"),
        ))
    }

    pub(crate) fn parse_bool(&mut self, field: &str) -> Result<bool, MoiricRatchetError> {
        self.ws();
        let (val, len) = if self.bytes.get(self.pos..self.pos + 4) == Some(b"true") {
            (true, 4)
        } else if self.bytes.get(self.pos..self.pos + 5) == Some(b"false") {
            (false, 5)
        } else if self.bytes.get(self.pos..self.pos + 4) == Some(b"null") {
            return Err(MoiricRatchetError::invalid_json(
                "null_value",
                format!("{field} must not be null"),
            ));
        } else {
            return Err(MoiricRatchetError::invalid_json(
                "invalid_bool",
                format!("{field} must be a JSON boolean"),
            ));
        };
        if let Some(&next) = self.bytes.get(self.pos + len)
            && !matches!(next, b' ' | b'\n' | b'\r' | b'\t' | b',' | b'}' | b']')
        {
            return Err(MoiricRatchetError::invalid_json(
                "invalid_bool",
                format!("{field} has trailing token after boolean"),
            ));
        }
        self.pos += len;
        Ok(val)
    }

    pub(crate) fn parse_u64(&mut self, field: &str) -> Result<u64, MoiricRatchetError> {
        self.ws();
        if self.bytes.get(self.pos..self.pos + 4) == Some(b"null") {
            return Err(MoiricRatchetError::invalid_json(
                "null_value",
                format!("{field} must not be null"),
            ));
        }
        let start = self.pos;
        match self.bytes.get(self.pos).copied() {
            Some(b'-') => {
                return Err(MoiricRatchetError::invalid_json(
                    "invalid_integer",
                    format!(
                        "{field} must be a canonical non-negative integer (-0/negatives rejected)"
                    ),
                ));
            }
            Some(b'0'..=b'9') => {}
            _ => {
                return Err(MoiricRatchetError::invalid_json(
                    "invalid_integer",
                    format!("{field} must be an unsigned JSON integer"),
                ));
            }
        }
        while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        if let Some(&next) = self.bytes.get(self.pos)
            && !matches!(next, b' ' | b'\n' | b'\r' | b'\t' | b',' | b'}' | b']')
        {
            return Err(MoiricRatchetError::invalid_json(
                "invalid_integer",
                format!("{field} must be a lossless base-10 integer (floats/exponents rejected)"),
            ));
        }
        let digits = &self.bytes[start..self.pos];
        if digits.len() > 1 && digits[0] == b'0' {
            return Err(MoiricRatchetError::invalid_json(
                "invalid_integer",
                format!("{field} has invalid leading zero"),
            ));
        }
        let raw = std::str::from_utf8(digits).map_err(|_| {
            MoiricRatchetError::invalid_json("invalid_integer", format!("{field} not ASCII digits"))
        })?;
        raw.parse::<u64>().map_err(|_| {
            MoiricRatchetError::invalid_json(
                "integer_out_of_range",
                format!("{field} overflows lossless u64"),
            )
        })
    }

    pub(crate) fn parse_u32(&mut self, field: &str) -> Result<u32, MoiricRatchetError> {
        let val = self.parse_u64(field)?;
        u32::try_from(val).map_err(|_| {
            MoiricRatchetError::invalid_json(
                "integer_out_of_range",
                format!("{field} overflows u32"),
            )
        })
    }

    pub(crate) fn parse_object<F>(
        &mut self,
        context: &str,
        mut on_field: F,
    ) -> Result<(), MoiricRatchetError>
    where
        F: FnMut(&mut Self, &str) -> Result<(), MoiricRatchetError>,
    {
        if !self.take(b'{') {
            return Err(MoiricRatchetError::invalid_json(
                "expected_object",
                format!("expected JSON object for {context}"),
            ));
        }
        let mut seen = BTreeSet::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(());
        }
        loop {
            let key = self.parse_string(context)?;
            if !seen.insert(key.clone()) {
                return Err(MoiricRatchetError::invalid_json(
                    "duplicate_key",
                    format!("duplicate JSON key `{key}` in {context}"),
                ));
            }
            if !self.take(b':') {
                return Err(MoiricRatchetError::invalid_json(
                    "expected_colon",
                    format!("expected ':' after key `{key}` in {context}"),
                ));
            }
            on_field(self, &key)?;
            if self.take(b',') {
                continue;
            }
            if self.take(b'}') {
                return Ok(());
            }
            return Err(MoiricRatchetError::invalid_json(
                "expected_delimiter",
                format!("expected ',' or '}}' in {context}"),
            ));
        }
    }
}
