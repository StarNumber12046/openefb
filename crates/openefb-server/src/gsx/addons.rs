//! The addons file of the installation of GSX.
//!
//! The original connector writes the verbosity of the menu of GSX into the
//! `CouatlAddons.ini` of the roaming application data of the current user.
//! The file belongs to the installation of GSX, so the connector only changes
//! the one key of the menu and keeps the rest of the file.

use serde_json::{json, Value};

use crate::sim_probe::{couatl_addons_path, couatl_addons_snapshot};

/// Writes the verbosity of the menu of GSX.
///
/// The original refuses a value outside of zero, one and two, refuses to
/// write when the file does not exist and answers with the state of the file
/// before and after the write.
pub fn set_ui_verbosity(requested: i32) -> Value {
    let path = couatl_addons_path();
    let exists = path.is_file();
    let mut result = json!({
        "Path": path.to_string_lossy(),
        "Exists": exists,
        "Success": false,
        "RequestedUiVerbosity": requested,
        "PreviousUiVerbosityRaw": "",
        "PreviousUiVerbosity": Value::Null,
        "UiVerbosityRaw": "",
        "UiVerbosity": Value::Null,
        "UiVerbosityIs2": false,
        "KeyFound": false,
        "KeyAdded": false,
        "Changed": false,
        "Utf8BomRemoved": false,
        "Error": "",
    });

    if !(0..=2).contains(&requested) {
        result["Error"] = json!("Invalid ui_verbosity value. Allowed values are 0, 1, or 2.");
        return result;
    }
    if !exists {
        result["Error"] = json!("CouatlAddons.ini not found");
        return result;
    }

    let Ok(bytes) = std::fs::read(&path) else {
        result["Error"] = json!("CouatlAddons.ini not found");
        return result;
    };
    let had_bom = bytes.starts_with(&[0xEF, 0xBB, 0xBF]);
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);

    let (updated, previous_raw, previous_value, key_found, key_added) =
        replace_ui_verbosity(text, requested);
    result["PreviousUiVerbosityRaw"] = json!(previous_raw);
    result["PreviousUiVerbosity"] = previous_value
        .map(|value| json!(value))
        .unwrap_or(Value::Null);
    result["KeyFound"] = json!(key_found);
    result["KeyAdded"] = json!(key_added);
    result["Utf8BomRemoved"] = json!(had_bom);

    let changed = had_bom || text != updated;
    result["Changed"] = json!(changed);
    if changed {
        if let Err(error) = std::fs::write(&path, updated.as_bytes()) {
            result["Error"] = json!(error.to_string());
            return result;
        }
    }

    let after = couatl_addons_snapshot();
    result["Exists"] = json!(after.exists);
    result["UiVerbosityRaw"] = json!(after.ui_verbosity_raw);
    result["UiVerbosity"] = after
        .ui_verbosity
        .map(|value| json!(value))
        .unwrap_or(Value::Null);
    result["UiVerbosityIs2"] = json!(after.ui_verbosity_is_2);
    if after.ui_verbosity == Some(i64::from(requested)) {
        result["Success"] = json!(true);
        result["Error"] = json!("");
    } else {
        result["Success"] = json!(false);
        result["Error"] = json!(if after.error.trim().is_empty() {
            format!("ui_verbosity write did not verify as {requested}")
        } else {
            after.error.clone()
        });
    }
    result
}

/// Replaces the value of the key of the verbosity of the menu.
///
/// The original replaces the first line that names the key and keeps the
/// spaces and the comment of the line. It appends the key when the file does
/// not name it.
fn replace_ui_verbosity(text: &str, requested: i32) -> (String, String, Option<i64>, bool, bool) {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let value_text = requested.to_string();
    let mut previous_raw = String::new();
    let mut previous_value = None;
    let mut key_found = false;
    let mut replaced = false;

    let mut lines: Vec<String> = Vec::new();
    for line in text.split_inclusive(['\r', '\n']) {
        let content = line.trim_end_matches(['\r', '\n']);
        let ending = &line[content.len()..];
        if !replaced {
            if let Some(equals) = content.find('=') {
                let key = content[..equals].trim();
                if key.eq_ignore_ascii_case("ui_verbosity") {
                    let right = &content[equals + 1..];
                    let leading = &right[..right.len() - right.trim_start().len()];
                    let rest = &right[leading.len()..];
                    let comment_index = rest.find([';', '#']);
                    let value_end = comment_index.unwrap_or(rest.len());
                    let value = &rest[..value_end];
                    let trailing = &value[value.trim_end().len()..];
                    let comment = comment_index.map(|index| &rest[index..]);
                    previous_raw = value.trim().to_owned();
                    previous_value = previous_raw.parse::<i64>().ok();
                    key_found = true;
                    replaced = true;
                    lines.push(format!(
                        "{}{}{}{}{}",
                        &content[..equals + 1],
                        leading,
                        value_text,
                        trailing,
                        comment.unwrap_or("")
                    ));
                    lines.push(ending.to_owned());
                    continue;
                }
            }
        }
        lines.push(line.to_owned());
    }

    if replaced {
        return (
            lines.concat(),
            previous_raw,
            previous_value,
            key_found,
            false,
        );
    }

    let mut updated = lines.concat();
    if !updated.is_empty()
        && !updated.ends_with("\r\n")
        && !updated.ends_with('\n')
        && !updated.ends_with('\r')
    {
        updated.push_str(newline);
    }
    updated.push_str(&format!("ui_verbosity={value_text}{newline}"));
    (updated, previous_raw, previous_value, key_found, true)
}

#[cfg(test)]
mod tests {
    use super::replace_ui_verbosity;

    #[test]
    fn replaces_the_value_of_the_key() {
        let (updated, previous, value, found, added) =
            replace_ui_verbosity("ui_verbosity=1\nother=2\n", 2);
        assert_eq!(updated, "ui_verbosity=2\nother=2\n");
        assert_eq!(previous, "1");
        assert_eq!(value, Some(1));
        assert!(found);
        assert!(!added);
    }

    #[test]
    fn keeps_the_comment_of_the_line() {
        let (updated, previous, _, _, _) = replace_ui_verbosity("ui_verbosity = 1 ; the menu\n", 0);
        assert_eq!(updated, "ui_verbosity = 0 ; the menu\n");
        assert_eq!(previous, "1");
    }

    #[test]
    fn adds_the_key_when_the_file_does_not_name_it() {
        let (updated, previous, _, found, added) = replace_ui_verbosity("other=2\n", 2);
        assert_eq!(updated, "other=2\nui_verbosity=2\n");
        assert_eq!(previous, "");
        assert!(!found);
        assert!(added);
    }
}
