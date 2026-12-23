// SPDX-License-Identifier: MPL-2.0

pub mod json;

use json::Json;
pub fn text<'a>(obj: &'a Json, name: &str) -> Option<&'a str> {
    obj.get(name)?.as_str()
}
pub fn keys(obj: &Json, allowed: &[&str]) -> bool {
    matches!(obj, Json::Object(pairs) if pairs.iter().all(|(k,_)| allowed.contains(&k.as_str())))
}
