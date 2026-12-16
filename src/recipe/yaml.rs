use anyhow::Result;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use serde_saphyr::options::{DuplicateKeyPolicy, NonFiniteFloatPolicy};
use serde_saphyr::{from_str_with_options, options};
use shlex::split;

const YAML11_TRUE: [&str; 6] = ["yes", "Yes", "YES", "on", "On", "ON"];
const YAML11_FALSE: [&str; 6] = ["no", "No", "NO", "off", "Off", "OFF"];

pub(crate) fn load(text: &str) -> Result<Value> {
    let options = options! {
        strict_booleans: true,
        legacy_octal_numbers: true,
        allow_numeric_underscores: true,
        duplicate_keys: DuplicateKeyPolicy::LastWins,
        non_finite_float_policy: NonFiniteFloatPolicy::AsString,
    };
    let mut value: Value = from_str_with_options(text, options)?;
    yaml11_booleans(&mut value);
    Ok(value)
}

// PyYAML follows YAML 1.1, where yes/no/on/off are booleans. YAML 1.2 parsers keep them as text.
fn yaml11_booleans(value: &mut Value) {
    match value {
        Value::String(text) if YAML11_TRUE.contains(&text.as_str()) => *value = Value::Bool(true),
        Value::String(text) if YAML11_FALSE.contains(&text.as_str()) => *value = Value::Bool(false),
        Value::Array(items) => items.iter_mut().for_each(yaml11_booleans),
        Value::Object(map) => map.values_mut().for_each(yaml11_booleans),
        _ => {}
    }
}

pub(crate) fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn words(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items.iter().map(text).collect(),
        other => split(&text(other)).unwrap_or_default(),
    }
}

pub(crate) fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|v| truthy(v))
}

pub(crate) fn field_text(value: &Value, key: &str) -> Option<String> {
    field(value, key).map(text)
}

macro_rules! loose {
    ($($(#[$meta:meta])* $name:ident($inner:ty) = $convert:path;)*) => {$(
        $(#[$meta])*
        #[derive(Clone, Debug, Default, PartialEq)]
        pub(crate) struct $name(pub(crate) $inner);

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                Value::deserialize(deserializer).map(|value| $name($convert(&value)))
            }
        }
    )*};
}

loose! {
    Text(String) = text;
    Flag(bool) = truthy;
    Words(Vec<String>) = words;
}
