#![forbid(unsafe_code)]
//! Strict lossless JSON decoder for Dashboard-as-Code specifications.
//!
//! Rejects floats/exponents/-0 for integer fields, duplicate keys, unknown keys,
//! `mean`/`avg` aggregations, and oversized payloads (`> 4 MiB`).

use super::codec_enums::{parse_aggregation, parse_signal_kind, req, syn_err};
use super::{
    DashboardSpec, ObservabilityError, PanelSpec, Perspective, Tier, validate_dashboard_spec,
};
use std::collections::BTreeSet;

/// Bounded maximum input size (`4 MiB`), safe under `ulimit -v 524288`.
pub const MAX_OBSERVABILITY_INPUT_BYTES: usize = 4 * 1024 * 1024;

/// Strictly decodes and validates a Dashboard-as-Code JSON document (`O(N)` time/space).
pub fn decode_and_validate_dashboard_spec_json(
    raw: &[u8],
) -> Result<DashboardSpec, ObservabilityError> {
    if raw.len() > MAX_OBSERVABILITY_INPUT_BYTES {
        return Err(ObservabilityError::syntax(
            "obs-input-too-large",
            format!("input exceeds {MAX_OBSERVABILITY_INPUT_BYTES} bytes"),
        ));
    }
    let text = std::str::from_utf8(raw)
        .map_err(|_| ObservabilityError::syntax("obs-invalid-utf8", "input is not valid UTF-8"))?;
    let mut parser = StrictParser::new(text);
    let spec = parser.parse_dashboard()?;
    parser.skip_ws();
    if !parser.is_eof() {
        return Err(ObservabilityError::syntax(
            "obs-trailing-tokens",
            "trailing tokens after JSON document",
        ));
    }
    validate_dashboard_spec(&spec)?;
    Ok(spec)
}

struct StrictParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> StrictParser<'a> {
    const fn new(s: &'a str) -> Self {
        Self {
            bytes: s.as_bytes(),
            pos: 0,
        }
    }

    const fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), ObservabilityError> {
        self.skip_ws();
        if self.peek() == Some(expected) {
            self.pos += 1;
            Ok(())
        } else {
            Err(syn_err(
                "obs-json-syntax",
                format!("expected `{}` at byte {}", expected as char, self.pos),
            ))
        }
    }

    fn parse_string(&mut self) -> Result<String, ObservabilityError> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while let Some(&b) = self.bytes.get(self.pos) {
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = *self
                        .bytes
                        .get(self.pos)
                        .ok_or_else(|| syn_err("obs-json-syntax", "unterminated escape"))?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        _ => return Err(syn_err("obs-json-escape", "unsupported string escape")),
                    }
                }
                c if c < 0x20 => return Err(syn_err("obs-json-control", "control char in string")),
                _ => {
                    self.pos -= 1;
                    let rest = std::str::from_utf8(&self.bytes[self.pos..])
                        .map_err(|_| syn_err("obs-invalid-utf8", "invalid UTF-8"))?;
                    let ch = rest
                        .chars()
                        .next()
                        .ok_or_else(|| syn_err("obs-json-syntax", "unexpected EOF"))?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
        Err(syn_err("obs-json-syntax", "unterminated string"))
    }

    fn parse_u32(&mut self) -> Result<u32, ObservabilityError> {
        self.skip_ws();
        let start = self.pos;
        if matches!(self.peek(), Some(b'-' | b'+')) {
            return Err(syn_err(
                "obs-negative-or-signed-int",
                "signed integer forbidden",
            ));
        }
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(syn_err("obs-expected-u32", "expected unsigned integer"));
        }
        if matches!(self.peek(), Some(b'.' | b'e' | b'E')) {
            return Err(syn_err(
                "obs-float-forbidden",
                "float/exponent forbidden for integer field",
            ));
        }
        let slice = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| syn_err("obs-invalid-utf8", "invalid UTF-8"))?;
        if slice.len() > 1 && slice.starts_with('0') {
            return Err(syn_err("obs-leading-zero", "leading zero forbidden"));
        }
        slice
            .parse::<u32>()
            .map_err(|_| syn_err("obs-u32-overflow", "u32 overflow"))
    }

    fn parse_bool(&mut self) -> Result<bool, ObservabilityError> {
        self.skip_ws();
        if self.bytes[self.pos..].starts_with(b"true") {
            self.pos += 4;
            Ok(true)
        } else if self.bytes[self.pos..].starts_with(b"false") {
            self.pos += 5;
            Ok(false)
        } else {
            Err(ObservabilityError::syntax(
                "obs-expected-bool",
                "expected boolean",
            ))
        }
    }

    fn parse_opt_string(&mut self) -> Result<Option<String>, ObservabilityError> {
        self.skip_ws();
        if self.bytes[self.pos..].starts_with(b"null") {
            self.pos += 4;
            Ok(None)
        } else {
            self.parse_string().map(Some)
        }
    }

    fn parse_dashboard(&mut self) -> Result<DashboardSpec, ObservabilityError> {
        self.expect_byte(b'{')?;
        let mut seen = BTreeSet::new();
        let mut id = None;
        let mut tier = None;
        let mut refresh_interval_s = None;
        let mut annotations_enabled = None;
        let mut panels = None;

        self.skip_ws();
        if self.peek() != Some(b'}') {
            loop {
                let key = self.parse_string()?;
                if !seen.insert(key.clone()) {
                    return Err(ObservabilityError::syntax(
                        "obs-duplicate-key",
                        format!("duplicate key `{key}`"),
                    ));
                }
                self.expect_byte(b':')?;
                match key.as_str() {
                    "id" => id = Some(self.parse_string()?),
                    "tier" => {
                        let t = self.parse_u32()?;
                        let parsed =
                            u8::try_from(t)
                                .ok()
                                .and_then(Tier::from_u8)
                                .ok_or_else(|| {
                                    ObservabilityError::invariant(
                                        "obs-invalid-tier",
                                        "tier must be 0..=2",
                                    )
                                })?;
                        tier = Some(parsed);
                    }
                    "refresh_interval_s" => refresh_interval_s = Some(self.parse_u32()?),
                    "annotations_enabled" => annotations_enabled = Some(self.parse_bool()?),
                    "panels" => panels = Some(self.parse_panels()?),
                    _ => return Err(syn_err("obs-unknown-key", format!("unknown key `{key}`"))),
                }
                self.skip_ws();
                if self.peek() == Some(b',') {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        self.expect_byte(b'}')?;

        Ok(DashboardSpec {
            id: req(id, "id")?,
            tier: req(tier, "tier")?,
            refresh_interval_s: req(refresh_interval_s, "refresh_interval_s")?,
            annotations_enabled: req(annotations_enabled, "annotations_enabled")?,
            panels: req(panels, "panels")?,
        })
    }

    fn parse_panels(&mut self) -> Result<Vec<PanelSpec>, ObservabilityError> {
        self.expect_byte(b'[')?;
        let mut out = Vec::new();
        self.skip_ws();
        if self.peek() != Some(b']') {
            loop {
                out.push(self.parse_panel()?);
                self.skip_ws();
                if self.peek() == Some(b',') {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        self.expect_byte(b']')?;
        Ok(out)
    }

    fn parse_panel(&mut self) -> Result<PanelSpec, ObservabilityError> {
        self.expect_byte(b'{')?;
        let mut seen = BTreeSet::new();
        let mut id = None;
        let mut title = None;
        let mut perspective = None;
        let mut signal = None;
        let mut signal_kind = None;
        let mut aggregation = None;
        let mut exemplar_field = None;

        self.skip_ws();
        if self.peek() != Some(b'}') {
            loop {
                let key = self.parse_string()?;
                if !seen.insert(key.clone()) {
                    return Err(ObservabilityError::syntax(
                        "obs-duplicate-key",
                        format!("duplicate panel key `{key}`"),
                    ));
                }
                self.expect_byte(b':')?;
                match key.as_str() {
                    "id" => id = Some(self.parse_string()?),
                    "title" => title = Some(self.parse_string()?),
                    "perspective" => {
                        let s = self.parse_string()?;
                        perspective = Some(Perspective::parse(&s).ok_or_else(|| {
                            ObservabilityError::syntax(
                                "obs-invalid-perspective",
                                "unknown perspective",
                            )
                        })?);
                    }
                    "signal" => signal = Some(self.parse_string()?),
                    "signal_kind" => {
                        let s = self.parse_string()?;
                        signal_kind = Some(parse_signal_kind(&s)?);
                    }
                    "aggregation" => {
                        let s = self.parse_string()?;
                        aggregation = Some(parse_aggregation(&s)?);
                    }
                    "exemplar_field" => exemplar_field = self.parse_opt_string()?,
                    _ => {
                        return Err(syn_err(
                            "obs-unknown-key",
                            format!("unknown panel key `{key}`"),
                        ));
                    }
                }
                self.skip_ws();
                if self.peek() == Some(b',') {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        self.expect_byte(b'}')?;

        Ok(PanelSpec {
            id: req(id, "panel.id")?,
            title: req(title, "panel.title")?,
            perspective: req(perspective, "panel.perspective")?,
            signal: req(signal, "panel.signal")?,
            signal_kind: req(signal_kind, "panel.signal_kind")?,
            aggregation: req(aggregation, "panel.aggregation")?,
            exemplar_field,
        })
    }
}
