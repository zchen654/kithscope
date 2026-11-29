//! Explicit single-key reads; payloads never enter shared resource snapshots.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataKey {
    pub name: String,
    pub source: String,
    pub bytes: Option<usize>,
}
impl DataKey {
    pub fn path(&self) -> String {
        format!(
            "/{}/{}",
            self.source,
            self.name.replace('~', "~0").replace('/', "~1")
        )
    }
    pub fn summary(&self) -> String {
        self.bytes.map_or_else(
            || format!("Size unavailable · {}", self.source),
            |n| format!("{n} bytes · {}", self.source),
        )
    }
}
pub struct DataKeyValue {
    pub text: String,
    pub encoding: &'static str,
    pub bytes: usize,
}
pub fn data_key_inventory(object: &Value) -> Vec<DataKey> {
    if object["apiVersion"] != "v1"
        || !matches!(object["kind"].as_str(), Some("Secret" | "ConfigMap"))
    {
        return vec![];
    }
    let mut keys = Vec::new();
    for source in ["data", "binaryData", "stringData"] {
        if let Some(values) = object.get(source).and_then(Value::as_object) {
            for (name, value) in values {
                if keys.len() >= 128 {
                    return keys;
                }
                let encoded =
                    source == "binaryData" || (source == "data" && object["kind"] == "Secret");
                let bytes = value.as_str().and_then(|v| {
                    if encoded {
                        STANDARD.decode(v).ok().map(|v| v.len())
                    } else {
                        Some(v.len())
                    }
                });
                keys.push(DataKey {
                    name: name.chars().take(1024).collect(),
                    source: source.into(),
                    bytes,
                });
            }
        }
    }
    keys
}
impl Connection {
    /// Explicit user intent for one key on the captured connection/UID. Returns
    /// decoded UTF-8 when possible and labelled base64 for binary content.
    pub async fn resource_data_key(
        &self,
        target: &ResourceTarget,
        key: &DataKey,
    ) -> Result<DataKeyValue, Error> {
        if !target.resource.group.is_empty()
            || !matches!(target.resource.kind.as_str(), "Secret" | "ConfigMap")
            || !["data", "binaryData", "stringData"].contains(&key.source.as_str())
            || key.name.len() > 1024
        {
            return Err(err(
                ErrorKind::Validation,
                "This resource does not support a configuration key read.",
            ));
        }
        let object = self.resource_get_raw(target).await?;
        let raw = object
            .get(&key.source)
            .and_then(|v| v.get(&key.name))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                err(
                    ErrorKind::NotFound,
                    "The selected key is no longer reported. Refresh the key inventory.",
                )
            })?;
        if raw.len() > 2 * 1024 * 1024 {
            return Err(err(
                ErrorKind::Capacity,
                "The selected value exceeds the 2 MiB viewer limit.",
            ));
        }
        let encoded = key.source == "binaryData"
            || (key.source == "data" && target.resource.kind == "Secret");
        let bytes = if encoded {
            STANDARD.decode(raw).map_err(|_| {
                err(
                    ErrorKind::Validation,
                    "The selected value is not valid base64.",
                )
            })?
        } else {
            raw.as_bytes().to_vec()
        };
        let len = bytes.len();
        let (text, encoding) = match String::from_utf8(bytes) {
            Ok(text)
                if text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) =>
            {
                (STANDARD.encode(text.as_bytes()), "Base64 · binary content")
            }
            Ok(text) => (text, if encoded { "Decoded UTF-8" } else { "UTF-8" }),
            Err(binary) => (
                STANDARD.encode(binary.as_bytes()),
                "Base64 · binary content",
            ),
        };
        Ok(DataKeyValue {
            text,
            encoding,
            bytes: len,
        })
    }
}
