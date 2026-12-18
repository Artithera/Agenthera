// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

use serde_json::Value;
use time::{format_description::well_known::Rfc3339, OffsetDateTime, UtcOffset};

const MAX_EXPRESSION: usize = 4096;
const MAX_DEPTH: usize = 48;
const MAX_INLINE_CALLS: usize = 32;

pub(crate) fn is_tool(name: &str) -> bool {
    matches!(name, "current_time" | "calculator")
}

struct Clock {
    utc: OffsetDateTime,
    local: Option<OffsetDateTime>,
}

impl Clock {
    fn now() -> Self {
        let utc = OffsetDateTime::now_utc()
            .replace_nanosecond(0)
            .unwrap_or_else(|_| OffsetDateTime::now_utc());
        let local = UtcOffset::local_offset_at(utc)
            .ok()
            .map(|offset| utc.to_offset(offset));
        Self { utc, local }
    }

    fn format(&self, format: &str) -> Result<String, String> {
        let local = || {
            self.local.ok_or_else(|| {
                "Local time zone unavailable. Request utc or unix instead.".to_owned()
            })
        };
        let timestamp = match format {
            "local" => local()?,
            "utc" => self.utc,
            "date" => return Ok(local()?.date().to_string()),
            "utc_date" => return Ok(self.utc.date().to_string()),
            "unix" => return Ok(self.utc.unix_timestamp().to_string()),
            _ => return Err("Unknown time format. Use local, date, utc, utc_date or unix.".into()),
        };
        timestamp
            .format(&Rfc3339)
            .map_err(|e| format!("Cannot format current time: {e}"))
    }
}

pub(crate) fn call(name: &str, args: &Value) -> Result<String, String> {
    if !args.is_object() {
        return Err("Tool arguments must be an object.".into());
    }
    match name {
        "current_time" => {
            let format = match args.get("format") {
                None | Some(Value::Null) => "local",
                Some(value) => value.as_str().ok_or("format must be a string.")?,
            };
            Clock::now().format(format)
        }
        "calculator" => {
            let expression = args["expression"]
                .as_str()
                .ok_or("Provide an expression string.")?;
            calculate(expression)
        }
        _ => Err(format!("Unknown utility: {name}")),
    }
}

fn finite(value: f64) -> Result<f64, String> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err("The result is outside the finite real number range.".into())
    }
}

#[derive(Clone, Copy)]
enum Number {
    Int(i128),
    Float(f64),
}

impl Number {
    fn float(self) -> Result<f64, String> {
        match self {
            Self::Int(n) if n.unsigned_abs() <= (1u128 << 53) => Ok(n as f64),
            Self::Int(_) => {
                Err("Integer is too large for a precise floating point conversion.".into())
            }
            Self::Float(n) => Ok(n),
        }
    }

    fn checked(value: Option<i128>) -> Result<Self, String> {
        value
            .map(Self::Int)
            .ok_or_else(|| "Integer result exceeds the signed 128 bit range.".into())
    }

    fn negate(self) -> Result<Self, String> {
        match self {
            Self::Int(n) => Self::checked(n.checked_neg()),
            Self::Float(n) => Ok(Self::Float(-n)),
        }
    }

    fn binary(self, rhs: Self, op: u8) -> Result<Self, String> {
        if let (Self::Int(a), Self::Int(b)) = (self, rhs) {
            match op {
                b'+' => return Self::checked(a.checked_add(b)),
                b'-' => return Self::checked(a.checked_sub(b)),
                b'*' => return Self::checked(a.checked_mul(b)),
                b'%' => {
                    if b == 0 {
                        return Err("Remainder by zero.".into());
                    }
                    return Self::checked(a.checked_rem(b));
                }
                b'/' => {
                    if b == 0 {
                        return Err("Division by zero.".into());
                    }
                    let remainder = a.checked_rem(b).ok_or("Integer division overflow.")?;
                    if remainder == 0 {
                        return Self::checked(a.checked_div(b));
                    }
                }
                b'^' if b >= 0 => {
                    let exponent = u32::try_from(b)
                        .map_err(|_| "Integer exponent exceeds the supported range.")?;
                    return Self::checked(a.checked_pow(exponent));
                }
                _ => {}
            }
        }
        let (a, b) = (self.float()?, rhs.float()?);
        let result = match op {
            b'+' => a + b,
            b'-' => a - b,
            b'*' => a * b,
            b'/' if b == 0.0 => return Err("Division by zero.".into()),
            b'%' if b == 0.0 => return Err("Remainder by zero.".into()),
            b'/' => a / b,
            b'%' => a % b,
            b'^' => a.powf(b),
            _ => return Err("Unknown arithmetic operator.".into()),
        };
        Ok(Self::Float(finite(result)?))
    }

    fn function(name: &str, args: &[Self]) -> Result<Self, String> {
        match (name, args) {
            ("abs", [Self::Int(n)]) => return Self::checked(n.checked_abs()),
            ("floor" | "ceil" | "round", [Self::Int(n)]) => return Ok(Self::Int(*n)),
            ("min", [Self::Int(a), Self::Int(b)]) => return Ok(Self::Int(*a.min(b))),
            ("max", [Self::Int(a), Self::Int(b)]) => return Ok(Self::Int(*a.max(b))),
            ("pow", [a, b]) => return a.binary(*b, b'^'),
            _ => {}
        }
        let value = match (name, args) {
            ("abs", [x]) => x.float()?.abs(),
            ("sqrt", [x]) => x.float()?.sqrt(),
            ("sin", [x]) => x.float()?.sin(),
            ("cos", [x]) => x.float()?.cos(),
            ("tan", [x]) => x.float()?.tan(),
            ("asin", [x]) => x.float()?.asin(),
            ("acos", [x]) => x.float()?.acos(),
            ("atan", [x]) => x.float()?.atan(),
            ("ln", [x]) => x.float()?.ln(),
            ("log" | "log10", [x]) => x.float()?.log10(),
            ("exp", [x]) => x.float()?.exp(),
            ("floor", [x]) => x.float()?.floor(),
            ("ceil", [x]) => x.float()?.ceil(),
            ("round", [x]) => x.float()?.round(),
            ("rad", [x]) => x.float()?.to_radians(),
            ("deg", [x]) => x.float()?.to_degrees(),
            ("min", [a, b]) => a.float()?.min(b.float()?),
            ("max", [a, b]) => a.float()?.max(b.float()?),
            ("atan2", [a, b]) => a.float()?.atan2(b.float()?),
            _ => {
                return Err(format!(
                    "Unknown function or incorrect argument count: {name}."
                ))
            }
        };
        Ok(Self::Float(finite(value)?))
    }

    fn render(self) -> String {
        match self {
            Self::Int(n) => n.to_string(),
            Self::Float(n) if n == 0.0 => "0".into(),
            Self::Float(n) => n.to_string(),
        }
    }
}

fn calculate(expression: &str) -> Result<String, String> {
    if expression.len() > MAX_EXPRESSION {
        return Err("Expression exceeds 4096 bytes.".into());
    }
    let mut parser = Parser {
        input: expression.as_bytes(),
        pos: 0,
    };
    let result = parser.expression(0)?;
    parser.space();
    if parser.pos != parser.input.len() {
        return Err(parser.error("Unexpected input"));
    }
    Ok(result.render())
}

struct Parser<'a> {
    input: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn error(&self, message: &str) -> String {
        format!("{message} at byte {}.", self.pos + 1)
    }
    fn space(&mut self) {
        while self
            .input
            .get(self.pos)
            .is_some_and(u8::is_ascii_whitespace)
        {
            self.pos += 1;
        }
    }
    fn take(&mut self, byte: u8) -> bool {
        self.space();
        if self.input.get(self.pos) == Some(&byte) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expression(&mut self, depth: usize) -> Result<Number, String> {
        let mut value = self.product(depth)?;
        loop {
            if self.take(b'+') {
                value = value.binary(self.product(depth)?, b'+')?;
            } else if self.take(b'-') {
                value = value.binary(self.product(depth)?, b'-')?;
            } else {
                return Ok(value);
            }
        }
    }
    fn product(&mut self, depth: usize) -> Result<Number, String> {
        let mut value = self.unary(depth)?;
        loop {
            if self.take(b'*') {
                value = value.binary(self.unary(depth)?, b'*')?;
            } else if self.take(b'/') {
                value = value.binary(self.unary(depth)?, b'/')?;
            } else if self.take(b'%') {
                value = value.binary(self.unary(depth)?, b'%')?;
            } else {
                return Ok(value);
            }
        }
    }
    fn unary(&mut self, depth: usize) -> Result<Number, String> {
        if depth > MAX_DEPTH {
            return Err("Expression nesting exceeds the limit.".into());
        }
        if self.take(b'+') {
            return self.unary(depth + 1);
        }
        if self.take(b'-') {
            return self.unary(depth + 1)?.negate();
        }
        let base = self.primary(depth)?;
        if self.take(b'^') {
            base.binary(self.unary(depth + 1)?, b'^')
        } else {
            Ok(base)
        }
    }
    fn primary(&mut self, depth: usize) -> Result<Number, String> {
        if self.take(b'(') {
            let value = self.expression(depth + 1)?;
            if !self.take(b')') {
                return Err(self.error("Expected ')'"));
            }
            return Ok(value);
        }
        self.space();
        if self
            .input
            .get(self.pos)
            .is_some_and(u8::is_ascii_alphabetic)
        {
            let start = self.pos;
            while self
                .input
                .get(self.pos)
                .is_some_and(u8::is_ascii_alphanumeric)
            {
                self.pos += 1;
            }
            let name = std::str::from_utf8(&self.input[start..self.pos]).unwrap_or("");
            if !self.take(b'(') {
                return match name {
                    "pi" => Ok(Number::Float(std::f64::consts::PI)),
                    "e" => Ok(Number::Float(std::f64::consts::E)),
                    "tau" => Ok(Number::Float(std::f64::consts::TAU)),
                    _ => Err(self.error("Unknown constant or missing function parentheses")),
                };
            }
            let mut args = Vec::with_capacity(2);
            if !self.take(b')') {
                loop {
                    if args.len() == 2 {
                        return Err(self.error("Functions accept at most two arguments"));
                    }
                    args.push(self.expression(depth + 1)?);
                    if self.take(b')') {
                        break;
                    }
                    if !self.take(b',') {
                        return Err(self.error("Expected ',' or ')'"));
                    }
                }
            }
            return Number::function(name, &args);
        }
        let start = self.pos;
        while self.input.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        if self.input.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            while self.input.get(self.pos).is_some_and(u8::is_ascii_digit) {
                self.pos += 1;
            }
        }
        if start == self.pos {
            return Err(self.error("Expected a number, constant or function"));
        }
        if self
            .input
            .get(self.pos)
            .is_some_and(|b| matches!(b, b'e' | b'E'))
        {
            self.pos += 1;
            if self
                .input
                .get(self.pos)
                .is_some_and(|b| matches!(b, b'+' | b'-'))
            {
                self.pos += 1;
            }
            while self.input.get(self.pos).is_some_and(u8::is_ascii_digit) {
                self.pos += 1;
            }
        }
        let text = std::str::from_utf8(&self.input[start..self.pos]).unwrap_or("");
        if text.bytes().all(|b| b.is_ascii_digit()) {
            return text
                .parse::<i128>()
                .map(Number::Int)
                .map_err(|_| "Integer exceeds the signed 128 bit range.".into());
        }
        let number = text
            .parse::<f64>()
            .map_err(|_| self.error("Invalid number"))?;
        Ok(Number::Float(finite(number)?))
    }
}

/// Expand explicitly requested utility calls before a file is reviewed or written.
pub(crate) fn expand(text: &str, limit: usize) -> Result<(String, Vec<String>), String> {
    const PREFIX: &str = "{{agenthera:";
    let mut rest = text;
    let mut output = String::new();
    let mut notes = Vec::new();
    let mut clock = None;
    while let Some(start) = rest.find(PREFIX) {
        if notes.len() >= MAX_INLINE_CALLS {
            return Err("Too many inline utility calls.".into());
        }
        output.push_str(&rest[..start]);
        rest = &rest[start + PREFIX.len()..];
        let end = rest.find("}}").ok_or("Unterminated inline utility call.")?;
        let call_text = rest[..end].trim();
        let (name, argument) = call_text
            .split_once(char::is_whitespace)
            .unwrap_or((call_text, ""));
        let argument = argument.trim();
        let value = match name {
            "current_time" => {
                clock
                    .get_or_insert_with(Clock::now)
                    .format(if argument.is_empty() {
                        "local"
                    } else {
                        argument
                    })?
            }
            "calculator" => calculate(argument)?,
            _ => return Err(format!("Unknown inline utility: {name}.")),
        };
        if output.len().saturating_add(value.len()) > limit {
            return Err("Expanded content exceeds the file size limit.".into());
        }
        output.push_str(&value);
        notes.push(format!("{call_text} = {value}"));
        rest = &rest[end + 2..];
    }
    if output.len().saturating_add(rest.len()) > limit {
        return Err("Expanded content exceeds the file size limit.".into());
    }
    output.push_str(rest);
    Ok((output, notes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_and_functions() {
        for (expression, expected) in [
            ("2 + 3 * 4", "14"),
            ("(2 + 3) * 4", "20"),
            ("2^3^2", "512"),
            ("-2^2", "-4"),
            ("2^-3", "0.125"),
            ("1e3 + .5", "1000.5"),
            ("sqrt(81) + max(2, 7)", "16"),
            ("5 % 2", "1"),
            ("abs(-3) + floor(2.9)", "5"),
            ("log(100) + ln(e)", "3"),
            ("9007199254740993 + 7", "9007199254741000"),
            ("2^100", "1267650600228229401496703205376"),
            ("100000000000000000000 / 10", "10000000000000000000"),
        ] {
            assert_eq!(calculate(expression).unwrap(), expected, "{expression}");
        }
        assert!(calculate("sin(pi / 2)").unwrap().parse::<f64>().unwrap() > 0.999999);
    }

    #[test]
    fn rejects_invalid_and_excessive_expressions() {
        for expression in [
            "",
            "1/0",
            "1%0",
            "sqrt(-1)",
            "1e999",
            "2+",
            "2 3",
            "unknown(1)",
            "min(1)",
            "2**3",
            "1e",
            ".",
            "2^127",
            "9007199254740993 + 0.5",
        ] {
            assert!(calculate(expression).is_err(), "{expression}");
        }
        assert!(calculate(&format!("{}1{}", "(".repeat(100), ")".repeat(100))).is_err());
        assert!(calculate(&format!("{}1", "-".repeat(100))).is_err());
        assert!(calculate(&format!("{}1", "1^".repeat(100))).is_err());
        assert!(calculate(&"1".repeat(MAX_EXPRESSION + 1)).is_err());
    }

    #[test]
    fn clock_formats_are_consistent() {
        let utc = OffsetDateTime::from_unix_timestamp(0).unwrap();
        let clock = Clock {
            utc,
            local: Some(utc.to_offset(UtcOffset::from_hms(5, 30, 0).unwrap())),
        };
        assert_eq!(clock.format("local").unwrap(), "1970-01-01T05:30:00+05:30");
        assert_eq!(clock.format("utc").unwrap(), "1970-01-01T00:00:00Z");
        assert_eq!(clock.format("date").unwrap(), "1970-01-01");
        assert_eq!(clock.format("unix").unwrap(), "0");
        assert!(Clock { utc, local: None }.format("date").is_err());
        assert!(clock.format("invalid").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn system_local_date_is_available() {
        let date = Clock::now().format("date").unwrap();
        assert_eq!(date.len(), 10);
        assert_eq!(&date[4..5], "-");
        assert_eq!(&date[7..8], "-");
    }

    #[test]
    fn inline_calls_are_bounded_and_explicit() {
        let (text, notes) = expand("value={{agenthera:calculator 6 * 7}}; {{other}}", 100).unwrap();
        assert_eq!(text, "value=42; {{other}}");
        assert_eq!(notes, ["calculator 6 * 7 = 42"]);
        assert!(expand("{{agenthera:calculator 1/0}}", 100).is_err());
        assert!(expand("{{agenthera:current_time", 100).is_err());
        assert!(expand("{{agenthera:unknown}}", 100).is_err());
        assert!(expand("{{agenthera:calculator 12345}}", 4).is_err());
        assert!(expand(
            &"{{agenthera:calculator 1}}".repeat(MAX_INLINE_CALLS + 1),
            1000
        )
        .is_err());
    }
}
