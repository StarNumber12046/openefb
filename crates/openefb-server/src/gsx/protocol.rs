//! The frames of the Remote API v2 of GSX.
//!
//! The original connector talks to Couatl through a WebSocket. It sends a
//! frame for every command and reads a frame for every answer, every change
//! of the state and every message of the menu.
//!
//! The port keeps the same frame shapes, so that GSX answers the commands of
//! the original in the same way.

use serde_json::{Map, Value};

/// The result of a command of the Remote API v2 of GSX.
///
/// The original serializes this structure with the names of its fields,
/// because the frontend of efbX reads `Success`, `Error` and `Connected`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CommandResult {
    /// Whether the command succeeded.
    pub success: bool,
    /// Whether the command reached GSX.
    pub sent: bool,
    /// Whether the session with GSX exists.
    pub connected: bool,
    /// The port of the remote server of GSX.
    pub port: u16,
    /// The identifier of the command.
    pub id: String,
    /// The verb of the command.
    pub verb: String,
    /// The message of the failure.
    pub error: String,
    /// The code of the failure.
    pub code: String,
    /// The answer of GSX.
    pub payload: Option<Value>,
    /// The whole frame of the answer.
    pub raw: Option<Value>,
}

impl CommandResult {
    /// The answer of the connector.
    ///
    /// The original writes the fields of the result with the names of the
    /// structure of the managed code.
    pub fn to_json(&self) -> Value {
        let mut document = Map::new();
        document.insert("Success".to_owned(), Value::Bool(self.success));
        document.insert("Sent".to_owned(), Value::Bool(self.sent));
        document.insert("Connected".to_owned(), Value::Bool(self.connected));
        document.insert("Port".to_owned(), Value::from(self.port));
        document.insert("Id".to_owned(), Value::String(self.id.clone()));
        document.insert("Verb".to_owned(), Value::String(self.verb.clone()));
        document.insert("Error".to_owned(), Value::String(self.error.clone()));
        document.insert("Code".to_owned(), Value::String(self.code.clone()));
        document.insert(
            "Payload".to_owned(),
            self.payload.clone().unwrap_or(Value::Null),
        );
        document.insert("Raw".to_owned(), self.raw.clone().unwrap_or(Value::Null));
        Value::Object(document)
    }
}

/// Whether the frame answers a command.
///
/// The original accepts the types `result`, `response`, `reply`,
/// `command.result` and `commandResult`. It also accepts a frame that names
/// an answer without a type.
pub fn is_result_frame(frame_type: &str, frame: &Value) -> bool {
    let id = frame.get("id").and_then(Value::as_str).unwrap_or_default();
    if id.trim().is_empty() {
        return false;
    }
    let frame_type = frame_type.to_ascii_lowercase();
    if matches!(
        frame_type.as_str(),
        "result" | "response" | "reply" | "command.result" | "commandresult"
    ) {
        return true;
    }
    if frame.get("ok").is_none()
        && frame.get("success").is_none()
        && frame.get("error").is_none()
        && frame.get("payload").is_none()
    {
        return frame.get("result").is_some();
    }
    true
}

/// Builds the result of a command from the frame that answered it.
///
/// The original reads the success from `ok` or `success` and falls back to
/// the presence of an error. It reads the answer from `payload`, `result`,
/// `settings` or `state`.
pub fn result_from_frame(seed: CommandResult, frame: &Value) -> CommandResult {
    let error_token = frame.get("error");
    let ok_token = frame.get("ok").or_else(|| frame.get("success"));
    let success = match ok_token {
        None | Some(Value::Null) => match error_token {
            None | Some(Value::Null) => true,
            Some(Value::Bool(flag)) => !flag,
            Some(_) => false,
        },
        Some(value) => value.as_bool().unwrap_or(false),
    };

    let mut result = seed;
    result.raw = Some(frame.clone());
    result.payload = frame
        .get("payload")
        .or_else(|| frame.get("result"))
        .or_else(|| frame.get("settings"))
        .or_else(|| frame.get("state"))
        .cloned();
    result.success = success;
    result.code = if success {
        String::new()
    } else {
        read_error_code(error_token, frame)
    };
    result.error = if success {
        String::new()
    } else {
        read_error_text(error_token, frame)
    };
    if !result.success && result.error.trim().is_empty() {
        result.error = if result.code.trim().is_empty() {
            "GSX Remote API v2 command failed.".to_owned()
        } else {
            result.code.clone()
        };
    }
    result
}

/// The code of the failure of a command.
///
/// The original reads the code of an error object and falls back to the name
/// of the error, then to the code and the status of the frame.
pub fn read_error_code(error: Option<&Value>, frame: &Value) -> String {
    if let Some(Value::Object(error)) = error {
        if let Some(code) = error.get("code").and_then(Value::as_str) {
            return code.to_owned();
        }
        return error
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
    }
    frame
        .get("code")
        .and_then(Value::as_str)
        .or_else(|| frame.get("status").and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned()
}

/// The message of the failure of a command.
///
/// The original reads the message of an error object and falls back to its
/// detail and its code. It then reads the message, the detail and the reason
/// of the frame.
pub fn read_error_text(error: Option<&Value>, frame: &Value) -> String {
    if let Some(Value::Object(error)) = error {
        for key in ["message", "detail", "code"] {
            if let Some(text) = error.get(key).and_then(Value::as_str) {
                if !text.trim().is_empty() {
                    return text.to_owned();
                }
            }
        }
    }
    if let Some(error) = error {
        if !error.is_null() {
            return match error {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
        }
    }
    for key in ["message", "detail", "reason"] {
        if let Some(text) = frame.get(key).and_then(Value::as_str) {
            return text.to_owned();
        }
    }
    String::new()
}

/// Applies a patch of the state of GSX.
///
/// The original applies the patch with a JSON pointer, so the segments of the
/// path are separated with a slash and the characters `~1` and `~0` stand for
/// a slash and a tilde.
pub fn apply_snapshot_patch(snapshot: &mut Value, path: &str, value: Option<&Value>) {
    let segments: Vec<String> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(|segment| segment.replace("~1", "/").replace("~0", "~"))
        .collect();
    if segments.is_empty() {
        return;
    }

    let mut current = snapshot;
    for index in 0..segments.len() - 1 {
        let segment = &segments[index];
        let next_is_index = segments[index + 1].parse::<usize>().is_ok();
        match current {
            Value::Object(object) => {
                let entry = object.entry(segment.clone()).or_insert_with(|| {
                    if next_is_index {
                        Value::Array(Vec::new())
                    } else {
                        Value::Object(Map::new())
                    }
                });
                if entry.is_null() {
                    *entry = if next_is_index {
                        Value::Array(Vec::new())
                    } else {
                        Value::Object(Map::new())
                    };
                }
                current = entry;
            }
            Value::Array(array) => {
                let Ok(index) = segment.parse::<usize>() else {
                    return;
                };
                while array.len() <= index {
                    array.push(Value::Null);
                }
                if array[index].is_null() {
                    array[index] = if next_is_index {
                        Value::Array(Vec::new())
                    } else {
                        Value::Object(Map::new())
                    };
                }
                current = &mut array[index];
            }
            _ => return,
        }
    }

    let final_segment = segments.last().expect("the path has a segment");
    match current {
        Value::Object(object) => match value {
            None | Some(Value::Null) => {
                object.remove(final_segment);
            }
            Some(value) => {
                object.insert(final_segment.clone(), value.clone());
            }
        },
        Value::Array(array) => {
            let Ok(index) = final_segment.parse::<usize>() else {
                return;
            };
            match value {
                None | Some(Value::Null) => {
                    if index < array.len() {
                        array.remove(index);
                    }
                }
                Some(value) => {
                    while array.len() <= index {
                        array.push(Value::Null);
                    }
                    array[index] = value.clone();
                }
            }
        }
        _ => {}
    }
}

/// The service of the snapshot of GSX with the given identifier.
///
/// The original reads the services of the snapshot and compares their
/// identifier without regard to the case.
pub fn find_service(snapshot: Option<&Value>, service_id: &str) -> Option<Value> {
    let services = snapshot?.get("services")?.as_array()?;
    services
        .iter()
        .find(|service| {
            service
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| id.eq_ignore_ascii_case(service_id))
        })
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::{
        apply_snapshot_patch, find_service, is_result_frame, result_from_frame, CommandResult,
    };
    use serde_json::json;

    #[test]
    fn accepts_the_frames_that_answer_a_command() {
        assert!(is_result_frame("result", &json!({ "id": "efbx-1" })));
        assert!(is_result_frame("reply", &json!({ "id": "efbx-1" })));
        assert!(!is_result_frame("snapshot", &json!({ "id": "efbx-1" })));
        assert!(!is_result_frame("result", &json!({})));
        assert!(is_result_frame(
            "",
            &json!({ "id": "efbx-1", "result": {} })
        ));
    }

    #[test]
    fn reads_the_success_of_a_command() {
        let seed = CommandResult {
            id: "efbx-1".to_owned(),
            verb: "menu.open".to_owned(),
            ..CommandResult::default()
        };
        let result = result_from_frame(seed, &json!({ "ok": true, "payload": { "a": 1 } }));
        assert!(result.success);
        assert_eq!(result.payload, Some(json!({ "a": 1 })));
        assert_eq!(result.error, "");
    }

    #[test]
    fn reads_the_failure_of_a_command() {
        let seed = CommandResult::default();
        let result = result_from_frame(
            seed,
            &json!({ "error": { "code": "busy", "message": "GSX is busy." } }),
        );
        assert!(!result.success);
        assert_eq!(result.code, "busy");
        assert_eq!(result.error, "GSX is busy.");
    }

    #[test]
    fn applies_a_patch_of_the_state() {
        let mut snapshot = json!({ "services": [ { "id": "Refueling" } ] });
        apply_snapshot_patch(&mut snapshot, "/services/0/canTrigger", Some(&json!(true)));
        assert_eq!(snapshot["services"][0]["canTrigger"], json!(true));
        apply_snapshot_patch(&mut snapshot, "/services/0/canTrigger", None);
        assert_eq!(snapshot["services"][0].get("canTrigger"), None);
    }

    #[test]
    fn finds_the_service_of_the_snapshot() {
        let snapshot = json!({ "services": [ { "id": "Boarding" }, { "id": "Refueling" } ] });
        assert_eq!(
            find_service(Some(&snapshot), "refueling"),
            Some(json!({ "id": "Refueling" }))
        );
        assert_eq!(find_service(Some(&snapshot), "Departure"), None);
    }
}
