use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::io::{self, IsTerminal, Read};
use std::path::Path;

use super::error::{Fault, Result};

pub const LIMIT: usize = 256 * 1024;

pub fn read(file: &Path) -> Result<String> {
    let mut bytes = Vec::new();
    if file == Path::new("-") {
        if io::stdin().is_terminal() {
            return Err(Fault::Input("stdin"));
        }
        io::stdin()
            .lock()
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut bytes)?;
    } else {
        let meta = std::fs::symlink_metadata(file)?;
        if !meta.is_file() || meta.len() > LIMIT as u64 {
            return Err(Fault::Input("input_file"));
        }
        std::fs::File::open(file)?
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut bytes)?;
    }
    if bytes.len() > LIMIT {
        return Err(Fault::Input("input_size"));
    }
    String::from_utf8(bytes).map_err(|_| Fault::Input("input"))
}

struct Unique(Value);
struct Object;

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        d.deserialize_any(Object)
    }
}

impl<'de> Visitor<'de> for Object {
    type Value = Unique;
    fn expecting(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.write_str("JSON with unique object keys")
    }
    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> std::result::Result<Unique, M::Error> {
        let mut out = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if out.contains_key(&key) {
                return Err(serde::de::Error::custom("duplicate key"));
            }
            out.insert(key, map.next_value::<Unique>()?.0);
        }
        Ok(Unique(Value::Object(out)))
    }
    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> std::result::Result<Unique, S::Error> {
        let mut out = Vec::new();
        while let Some(v) = seq.next_element::<Unique>()? {
            out.push(v.0)
        }
        Ok(Unique(Value::Array(out)))
    }
    fn visit_bool<E>(self, v: bool) -> std::result::Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_str<E>(self, v: &str) -> std::result::Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_f64<E>(self, v: f64) -> std::result::Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_i64<E>(self, v: i64) -> std::result::Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_u64<E>(self, v: u64) -> std::result::Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_unit<E>(self) -> std::result::Result<Unique, E> {
        Ok(Unique(Value::Null))
    }
}

pub fn json(text: &str) -> Result<Value> {
    if text.len() > LIMIT {
        return Err(Fault::Input("input_size"));
    }
    serde_json::from_str::<Unique>(text)
        .map(|v| v.0)
        .map_err(|_| Fault::Input("json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_nested_repeated_keys_and_trailing_data() {
        assert!(json(r#"{"a":[{"x":1,"x":2}]}"#).is_err());
        assert!(json(r#"{"a":[{"x":1,"X":2}]} 2"#).is_err());
        assert_eq!(
            json(r#"{"a":[{"x":1,"y":2.5},false,null]}"#).unwrap()["a"][0]["y"],
            2.5
        );
    }
}
