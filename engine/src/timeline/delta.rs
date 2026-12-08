use std::collections::BTreeMap;
use std::io;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::storage::invalid_data;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Checkpoint {
    pub(super) previous: Option<u64>,
    pub(super) at_ms: u64,
    #[serde(flatten)]
    pub(super) payload: Payload,
}

#[derive(Clone, Copy, Deserialize)]
pub(super) struct CheckpointLink {
    pub(super) previous: Option<u64>,
    pub(super) at_ms: u64,
}

impl From<&Checkpoint> for CheckpointLink {
    fn from(checkpoint: &Checkpoint) -> Self {
        Self {
            previous: checkpoint.previous,
            at_ms: checkpoint.at_ms,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum Payload {
    Full { state: Value },
    Delta { delta: Delta },
}

impl Payload {
    pub(super) fn restore(self, previous: Option<Value>) -> io::Result<Value> {
        match self {
            Self::Full { state } => Ok(state),
            Self::Delta { delta } => {
                let mut state = previous.ok_or_else(|| invalid_data("delta has no keyframe"))?;
                delta.apply(&mut state)?;
                Ok(state)
            }
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) enum Delta {
    Replace(Value),
    Object {
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        set: BTreeMap<String, Delta>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        remove: Vec<String>,
    },
    Array(Vec<(usize, Delta)>),
    Unchanged,
}

impl Delta {
    pub(super) fn between(before: &Value, after: &Value) -> Self {
        match (before, after) {
            (Value::Object(before), Value::Object(after)) => {
                let set: BTreeMap<_, _> = after
                    .iter()
                    .filter_map(|(key, value)| {
                        let delta = before.get(key).map_or_else(
                            || Self::Replace(value.clone()),
                            |previous| Self::between(previous, value),
                        );
                        (!matches!(delta, Self::Unchanged)).then(|| (key.clone(), delta))
                    })
                    .collect();
                let remove: Vec<_> = before
                    .keys()
                    .filter(|key| !after.contains_key(*key))
                    .cloned()
                    .collect();
                if set.is_empty() && remove.is_empty() {
                    Self::Unchanged
                } else {
                    Self::Object { set, remove }
                }
            }
            (Value::Array(before), Value::Array(after)) if before.len() == after.len() => {
                let set: Vec<_> = before
                    .iter()
                    .zip(after)
                    .enumerate()
                    .filter_map(|(index, (before, after))| {
                        let delta = Self::between(before, after);
                        (!matches!(delta, Self::Unchanged)).then_some((index, delta))
                    })
                    .collect();
                if set.is_empty() {
                    Self::Unchanged
                } else {
                    Self::Array(set)
                }
            }
            (Value::Number(before), Value::Number(after)) if before.is_f64() && after.is_f64() => {
                if before.as_f64().map(f64::to_bits) == after.as_f64().map(f64::to_bits) {
                    Self::Unchanged
                } else {
                    Self::Replace(Value::Number(after.clone()))
                }
            }
            (before, after) if before == after => Self::Unchanged,
            (_, after) => Self::Replace(after.clone()),
        }
    }

    pub(super) fn apply(self, value: &mut Value) -> io::Result<()> {
        match self {
            Self::Replace(next) => *value = next,
            Self::Object { set, remove } => {
                let object = value
                    .as_object_mut()
                    .ok_or_else(|| invalid_data("expected object for delta"))?;
                for key in remove {
                    object
                        .remove(&key)
                        .ok_or_else(|| invalid_data("missing field removed by delta"))?;
                }
                for (key, change) in set {
                    change.apply(object.entry(key).or_insert(Value::Null))?;
                }
            }
            Self::Array(set) => {
                let array = value
                    .as_array_mut()
                    .ok_or_else(|| invalid_data("expected array for delta"))?;
                for (index, change) in set {
                    change.apply(
                        array
                            .get_mut(index)
                            .ok_or_else(|| invalid_data("delta index out of bounds"))?,
                    )?;
                }
            }
            Self::Unchanged => {}
        }
        Ok(())
    }
}
