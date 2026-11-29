use std::fmt;

use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};

use crate::{Diagnostic, MAX_DEPTH};

pub(crate) fn parse(input: &[u8]) -> Result<Value, Diagnostic> {
    let input = std::str::from_utf8(input)
        .map_err(|_| Diagnostic::new("", "BE0102", "contract must use UTF-8"))?;
    let mut parser = serde_json::Deserializer::from_str(input);
    let mut violation = None;
    let parsed = Node {
        pointer: String::new(),
        depth: 0,
        violation: &mut violation,
    }
    .deserialize(&mut parser)
    .and_then(|value| parser.end().map(|()| value));
    parsed.map_err(|error| {
        violation.unwrap_or_else(|| Diagnostic::new("", "BE0102", error.to_string()))
    })
}

pub(crate) fn pointer(parent: &str, key: &str) -> String {
    format!("{parent}/{}", key.replace('~', "~0").replace('/', "~1"))
}

struct Node<'a> {
    pointer: String,
    depth: usize,
    violation: &'a mut Option<Diagnostic>,
}

impl Node<'_> {
    fn child(&mut self, key: &str) -> Node<'_> {
        Node {
            pointer: pointer(&self.pointer, key),
            depth: self.depth + 1,
            violation: &mut *self.violation,
        }
    }

    fn fail<E: de::Error>(&mut self, code: &'static str, message: &'static str) -> E {
        *self.violation = Some(Diagnostic::new(&self.pointer, code, message));
        E::custom(message)
    }
}

impl<'de> DeserializeSeed<'de> for Node<'_> {
    type Value = Value;

    fn deserialize<D: de::Deserializer<'de>>(mut self, deserializer: D) -> Result<Value, D::Error> {
        if self.depth > MAX_DEPTH {
            return Err(self.fail("BE0101", "contract JSON exceeds depth 32"));
        }
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Node<'_> {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Value, E> {
        Ok(Value::String(value.to_owned()))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Value, E> {
        Ok(Value::Number(value.into()))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Value, E> {
        Ok(Value::Number(value.into()))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Value, E> {
        // ServiceContract numeric members are bounded to u32 or smaller.
        if value.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&value) {
            return Ok(Value::Number((value as u32).into()));
        }
        Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| E::custom("non-finite JSON number"))
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = seq.next_element_seed(self.child(&values.len().to_string()))? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<Value, A::Error> {
        let mut values = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            let mut child = self.child(&key);
            if values.contains_key(&key) {
                return Err(child.fail("BE0103", "duplicate JSON member"));
            }
            let value = map.next_value_seed(child)?;
            values.insert(key, value);
        }
        Ok(Value::Object(values))
    }
}
