use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};

/// The measured ids, so every body names them the same way.
pub(crate) const GAME: &str = "gopR6Cufr3";
const BIZ: &str = "hk4e_global";

/// A JSON value whose **object keys keep the order they were written in**.
///
/// `serde_json::json!` cannot do this: it builds a `Value`, a `Value`'s object is
/// a `BTreeMap`, and a `BTreeMap` sorts. That is invisible to the tool and fatal
/// to the claim this mock exists to support - "the body is stored exactly as
/// served" is only checkable if the server had an order to preserve. So the mock
/// keeps object entries in a `Vec<(String, J)>` and writes them through a local
/// `Serialize` impl that calls `serialize_map` in insertion order; `serde_json`
/// only renders the result.
///
/// No `serde_json/preserve_order` is enabled: that is a workspace-wide feature
/// which would reorder `Value` objects for unrelated consumers. Escaping is the
/// serializer's job too, so the bodies are not string literals with hand-counted
/// braces or a hand-written escaper that could disagree with it.
#[derive(Debug, Clone)]
pub enum J {
    /// `true` / `false`.
    Bool(bool),
    /// A non-negative integer.
    Num(u64),
    /// A string.
    Str(String),
    /// An array.
    Arr(Vec<J>),
    /// An object, in the order given.
    Obj(Vec<(String, J)>),
}

impl J {
    /// A string value.
    pub(crate) fn s(v: impl Into<String>) -> J {
        J::Str(v.into())
    }

    /// An array of strings.
    pub(crate) fn strings<I: IntoIterator<Item = S>, S: Into<String>>(items: I) -> J {
        J::Arr(items.into_iter().map(|i| J::Str(i.into())).collect())
    }

    /// Render compactly, the way a server sends a response body.
    ///
    /// This value holds only primitives, arrays and string-keyed maps, so
    /// serialization cannot fail; the expectation keeps a future change local to
    /// the mock instead of surfacing as a confusing parse error downstream.
    pub fn render(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("the mock's own body is valid JSON")
    }
}

impl Serialize for J {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            J::Bool(b) => serializer.serialize_bool(*b),
            J::Num(n) => serializer.serialize_u64(*n),
            J::Str(s) => serializer.serialize_str(s),
            J::Arr(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            J::Obj(entries) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (key, value) in entries {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
    }
}

/// `{"retcode":0,"message":"OK","data":…}`, the wrapper every endpoint returns.
pub(crate) fn envelope(data: J) -> J {
    J::Obj(vec![
        ("retcode".into(), J::Num(0)),
        ("message".into(), J::s("OK")),
        ("data".into(), data),
    ])
}

/// `data.game` - the game id, in the order the measured bodies carry it.
pub(crate) fn game_ref() -> J {
    J::Obj(vec![("id".into(), J::s(GAME)), ("biz".into(), J::s(BIZ))])
}
