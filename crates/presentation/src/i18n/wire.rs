//! Decode snapshots against the generated schema without buffering untyped arrays.
use super::catalog::MAX_TEXT_BYTES;
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeSeed, Error as _, IgnoredAny, SeqAccess, Visitor},
};
use std::fmt;

/// A zero length denotes a scalar; the schema forbids empty arrays.
pub(super) struct Field(pub(super) usize);

impl<'de> DeserializeSeed<'de> for Field {
    type Value = toml::Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        if self.0 == 0 {
            return bounded_text(String::deserialize(deserializer)?);
        }
        deserializer.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Field {
    type Value = toml::Value;

    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "exactly {} translated strings", self.0)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut items = Vec::with_capacity(self.0);
        for index in 0..self.0 {
            let text = seq
                .next_element::<String>()?
                .ok_or_else(|| A::Error::invalid_length(index, &self))?;
            items.push(bounded_text(text)?);
        }
        if seq.next_element::<IgnoredAny>()?.is_some() {
            return Err(A::Error::invalid_length(self.0 + 1, &self));
        }
        Ok(toml::Value::Array(items))
    }
}

fn bounded_text<E: serde::de::Error>(text: String) -> Result<toml::Value, E> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(E::custom("catalog text exceeds the size limit"));
    }
    Ok(toml::Value::String(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::{
        IntoDeserializer,
        value::{Error, SeqDeserializer},
    };

    #[test]
    fn wire_shape_and_maximum_length_follow_the_schema() {
        for (values, valid) in [
            (vec!["one", "two"], true),
            (vec!["one"], false),
            (vec!["one", "two", "three"], false),
        ] {
            assert_eq!(
                Field(2)
                    .deserialize(SeqDeserializer::<_, Error>::new(values.into_iter()))
                    .is_ok(),
                valid
            );
        }
        let text = "a".repeat(MAX_TEXT_BYTES + 1);
        let source: serde::de::value::StringDeserializer<Error> = text.into_deserializer();
        assert!(Field(0).deserialize(source).is_err());
    }
}
