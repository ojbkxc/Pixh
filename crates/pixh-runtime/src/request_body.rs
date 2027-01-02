//! Original chat request assembly. Move owned transcript bodies and message
//! arrays instead of serializing them into a second owned Value. The same
//! schema, field insertion order, serializer, request hash and bounds apply.
//! Context validation, purge, native approval and dispatch remain upstream.
use serde_json::{Map, Value};

pub(super) fn message(role: &'static str, content: String) -> Value {
    // Preserve the old json! object's insertion order even when serde_json
    // preserve_order is enabled by a native workspace dependency.
    let mut object = Map::new();
    object.insert("role".into(), Value::String(role.to_owned()));
    object.insert("content".into(), Value::String(content));
    Value::Object(object)
}

pub(super) fn chat(model: &str, messages: Vec<Value>) -> Value {
    let mut object = Map::new();
    object.insert("model".into(), Value::String(model.to_owned()));
    object.insert("messages".into(), Value::Array(messages));
    object.insert("stream".into(), Value::Bool(true));
    object.insert("n".into(), Value::from(1u64));
    Value::Object(object)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exact_wire_and_owned_allocations_match_old_macro_grammar() {
        // Nonempty source strings stay alive through the old borrowed macro
        // construction. Distinct addresses establish actual extra allocations
        // without using global allocator instrumentation or timing claims.
        let first = String::from("中文🙂\nquote: \"\u{0001}\\");
        let second = String::from("assistant response\t✨");
        let first_ptr = first.as_ptr();
        let second_ptr = second.as_ptr();
        let old_first = json!({"role":"user","content":first});
        let old_second = json!({"role":"assistant","content":second});
        assert_ne!(old_first["content"].as_str().unwrap().as_ptr(), first_ptr);
        assert_ne!(old_second["content"].as_str().unwrap().as_ptr(), second_ptr);
        let first = message("user", first);
        let second = message("assistant", second);
        assert_eq!(first, old_first);
        assert_eq!(second, old_second);
        assert_eq!(first["content"].as_str().unwrap().as_ptr(), first_ptr);
        assert_eq!(second["content"].as_str().unwrap().as_ptr(), second_ptr);

        let messages = vec![first, second];
        let array_ptr = messages.as_ptr();
        let old_request = json!({
            "model":"fixture-model","messages":messages,"stream":true,"n":1
        });
        assert_ne!(
            old_request["messages"].as_array().unwrap().as_ptr(),
            array_ptr
        );
        assert_ne!(
            old_request["messages"][0]["content"]
                .as_str()
                .unwrap()
                .as_ptr(),
            first_ptr
        );
        let request = chat("fixture-model", messages);
        assert_eq!(request["messages"].as_array().unwrap().as_ptr(), array_ptr);
        assert_eq!(
            request["messages"][0]["content"].as_str().unwrap().as_ptr(),
            first_ptr
        );
        assert_eq!(
            request["messages"][1]["content"].as_str().unwrap().as_ptr(),
            second_ptr
        );
        assert_eq!(request, old_request);
        assert_eq!(
            serde_json::to_vec(&request).unwrap(),
            serde_json::to_vec(&old_request).unwrap()
        );
    }

    #[test]
    fn near_context_bound_preserves_every_retained_text_allocation() {
        // Exactly the existing 1024-entry / 1MiB text cap. Actual bounds
        // enforcement remains in RuntimeOwner::messages, not this helper.
        let mut messages = Vec::with_capacity(super::super::MAX_CONTEXT_ENTRIES);
        let message_bytes =
            super::super::MAX_CONTEXT_TEXT_BYTES / super::super::MAX_CONTEXT_ENTRIES;
        let mut pointers = Vec::with_capacity(super::super::MAX_CONTEXT_ENTRIES);
        for index in 0..super::super::MAX_CONTEXT_ENTRIES {
            let role = if index % 2 == 0 { "user" } else { "assistant" };
            let text = "x".repeat(message_bytes);
            pointers.push(text.as_ptr());
            messages.push(message(role, text));
        }
        let old = json!({"model":"fixture-model","messages":messages,"stream":true,"n":1});
        let array_ptr = messages.as_ptr();
        let new = chat("fixture-model", messages);
        let rows = new["messages"].as_array().unwrap();
        assert_eq!(rows.as_ptr(), array_ptr);
        assert_eq!(rows.len(), pointers.len());
        for (index, row) in rows.iter().enumerate() {
            let text = row["content"].as_str().unwrap();
            assert_eq!(text.len(), message_bytes);
            assert_eq!(text.as_ptr(), pointers[index]);
            assert_ne!(
                old["messages"][index]["content"].as_str().unwrap().as_ptr(),
                pointers[index]
            );
        }
        assert_eq!(
            serde_json::to_vec(&new).unwrap(),
            serde_json::to_vec(&old).unwrap()
        );
    }
}
