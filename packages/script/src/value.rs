//! Values on the script door.

use aris_host::HostVal;
use boa_engine::{JsBigInt, JsNativeError, JsResult, JsString, JsValue};

/// Offer a host value to the script guest. A handle is a `bigint`; an absent
/// value is `undefined`.
pub(crate) fn to_js(value: HostVal) -> JsValue {
    match value {
        HostVal::None | HostVal::Unit | HostVal::OptStr(None) | HostVal::OptU64(None) => {
            JsValue::undefined()
        }
        HostVal::Bool(flag) => JsValue::from(flag),
        HostVal::U64(number) | HostVal::OptU64(Some(number)) => {
            JsValue::from(JsBigInt::from(number))
        }
        HostVal::Str(text) | HostVal::OptStr(Some(text)) => {
            JsValue::from(JsString::from(text.as_str()))
        }
    }
}

/// Read one script argument: `undefined` or `null` (none), a `bigint` that fits a
/// `u64` (a handle), a string, or a boolean. Anything else is refused by name.
pub(crate) fn from_js(argument: &JsValue) -> JsResult<HostVal> {
    if argument.is_undefined() || argument.is_null() {
        return Ok(HostVal::None);
    }
    if let Some(handle) = argument.as_bigint() {
        return u64::try_from(handle.to_i128())
            .map(HostVal::U64)
            .map_err(|_| {
                JsNativeError::typ()
                    .with_message(format!(
                        "handle out of range: {}",
                        handle.to_string_radix(10)
                    ))
                    .into()
            });
    }
    if let Some(text) = argument.as_string() {
        return Ok(HostVal::Str(text.to_std_string_escaped()));
    }
    if let Some(flag) = argument.as_boolean() {
        return Ok(HostVal::Bool(flag));
    }
    Err(JsNativeError::typ()
        .with_message(format!(
            "expected a bigint handle, a string, a boolean or undefined, got {}",
            argument.display()
        ))
        .into())
}
