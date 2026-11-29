//! Only the public projection goes into a masked upgrade editor. Secrets stay
//! in Rust and are restored at their original mapping paths for review.
use super::{MAX_VALUES, Value, parse_values, sensitive_key, wipe};

const MASK: &str = "•••••";
const EDIT_PROTECTED: &str = "Keep masked fields in place, or show sensitive values to edit them.";

pub(super) struct MaskedUpgrade {
    original: String,
    display: String,
    editable: bool,
}

impl Drop for MaskedUpgrade {
    fn drop(&mut self) {
        wipe(&mut self.original);
    }
}

fn has_sensitive_field(value: &Value) -> bool {
    match value {
        Value::Object(map) => map
            .iter()
            .any(|(k, v)| sensitive_key(k) || has_sensitive_field(v)),
        Value::Array(items) => items.iter().any(has_sensitive_field),
        _ => false,
    }
}

fn protected(key: &str, value: &Value) -> bool {
    // Indices are ambiguous after a sequence is reordered. Protect the entire
    // sequence if one of its entries holds credentials.
    sensitive_key(key) || (value.is_array() && has_sensitive_field(value))
}

fn project(value: &mut Value) {
    if let Value::Object(fields) = value {
        for (key, child) in fields {
            if protected(key, child) {
                *child = MASK.into();
            } else {
                project(child);
            }
        }
    }
}

fn restore_fields(original: Option<&Value>, edited: &mut Value) -> Result<(), String> {
    if let Some(fields) = original.and_then(Value::as_object) {
        for (key, value) in fields {
            if (sensitive_key(key) || has_sensitive_field(value)) && edited.get(key).is_none() {
                return Err(EDIT_PROTECTED.into());
            }
        }
    }
    match edited {
        Value::Object(fields) => {
            for (key, child) in fields {
                let previous = original.and_then(|o| o.get(key));
                if let Some(value) = previous.filter(|v| protected(key, v)) {
                    if child.as_str() != Some(MASK) {
                        return Err(EDIT_PROTECTED.into());
                    }
                    *child = value.clone();
                } else {
                    if sensitive_key(key) || key.contains(MASK) {
                        return Err(EDIT_PROTECTED.into());
                    }
                    restore_fields(previous, child)?;
                }
            }
        }
        Value::Array(items) => {
            for child in items {
                restore_fields(None, child)?;
            }
        }
        Value::String(text) if text.contains(MASK) => return Err(EDIT_PROTECTED.into()),
        _ => {}
    }
    Ok(())
}

impl MaskedUpgrade {
    pub(super) fn new(original: String) -> Self {
        let display = parse_values(&original).and_then(|mut value| {
            project(&mut value);
            serde_saphyr::to_string(&value)
                .ok()
                .filter(|s| s.len() <= MAX_VALUES)
        });
        Self {
            original,
            editable: display.is_some(),
            display: display
                .unwrap_or_else(|| "Cannot safely display these values while masked.".into()),
        }
    }

    pub(super) fn display(&self) -> &str {
        &self.display
    }
    pub(super) fn editable(&self) -> bool {
        self.editable
    }

    pub(super) fn restore(&self, edited: String) -> Result<String, String> {
        if edited == self.display {
            return Ok(self.original.clone());
        }
        let mut object = parse_values(&edited).ok_or("Enter a valid Helm values mapping.")?;
        let original = parse_values(&self.original).ok_or(EDIT_PROTECTED)?;
        restore_fields(Some(&original), &mut object)?;
        let full = serde_saphyr::to_string(&object).map_err(|_| "Cannot encode Helm values.")?;
        if full.len() > MAX_VALUES {
            return Err("Values exceed 1 MiB.".into());
        }
        Ok(full)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unrelated_masked_edits_preserve_nested_and_sequence_credentials() {
        let original = "replicas: 2\nservice:\n  a/b~key: {primary: private-fixture}\naccounts: [{name: one, token: sequence-fixture}]";
        let m = MaskedUpgrade::new(original.into());
        assert!(!m.display().contains("fixture"));
        let edited = m.display().replace("replicas: 2", "replicas: 3");
        let full = parse_values(&m.restore(edited.clone()).unwrap()).unwrap();
        assert_eq!(full["replicas"], 3);
        assert_eq!(full["service"]["a/b~key"]["primary"], "private-fixture");
        assert_eq!(full["accounts"][0]["token"], "sequence-fixture");
        assert!(m.restore(edited.replace(MASK, "different")).is_err());
        assert!(m.restore(format!("{edited}\nextra: {MASK}")).is_err());
        let broken = MaskedUpgrade::new("broken: [private-fixture".into());
        assert!(!broken.editable() && !broken.display().contains("private-fixture"));
        assert_eq!(
            broken.restore(broken.display().into()).unwrap(),
            "broken: [private-fixture"
        );
    }
}
