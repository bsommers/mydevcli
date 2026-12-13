//! Enum spellings on the wire. Where a newer peer may send a value we do not
//! know, it decodes to the safest meaning and is logged.

use mcli_core::{Decision, Mode};

macro_rules! codec {
    ($module:ident, $type:ty, { $($variant:path = $name:literal,)* } $(, unknown = $safe:path)?) => {
        pub(crate) mod $module {
            #[allow(unused_imports)]
            use super::*;

            pub fn serialize<S: serde::Serializer>(v: &$type, s: S) -> Result<S::Ok, S::Error> {
                match v {
                    $($variant => s.serialize_str($name),)*
                    #[allow(unreachable_patterns)]
                    other => Err(serde::ser::Error::custom(format!("{other:?} is not sent"))),
                }
            }

            pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<$type, D::Error> {
                let text = <String as serde::Deserialize>::deserialize(d)?;
                match text.as_str() {
                    $($name => Ok($variant),)*
                    other => {
                        $(
                            tracing::warn!(
                                value = %other.escape_debug(),
                                kind = stringify!($module),
                                "unknown value from peer"
                            );
                            return Ok($safe);
                        )?
                        #[allow(unreachable_code)]
                        Err(serde::de::Error::custom(format!(
                            "unknown {}: {other:?}",
                            stringify!($module)
                        )))
                    }
                }
            }
        }
    };
}
pub(crate) use codec;

codec!(decision, Decision, {
    Decision::Allow = "allow",
    Decision::Patch = "patch",
    Decision::Escalate = "escalate",
    Decision::Deny = "deny",
}, unknown = Decision::Deny);

// `off` rules do not run, so a response never carries it.
codec!(mode, Mode, {
    Mode::Shadow = "shadow",
    Mode::Warn = "warn",
    Mode::Enforce = "enforce",
}, unknown = Mode::Enforce);
