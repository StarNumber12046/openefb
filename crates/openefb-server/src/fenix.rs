//! The client of the GraphQL service of the Fenix aircraft.
//!
//! The original connector talks to the simulator of the Fenix aircraft
//! through a GraphQL service that runs on the loopback interface. The
//! service reads and writes the data references of the aircraft, so the
//! doors and the ground power unit of the Fenix aircraft are operated
//! through it.
//!
//! The port keeps the same contract: the service answers a document with a
//! `data` object, and it reports its own errors in an `errors` array.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::sync::OnceCell;

/// The address of the GraphQL service of the Fenix aircraft.
pub const FENIX_GRAPHQL_URL: &str = "http://localhost:8083/graphql";

/// The query that reads the state of the doors of the Fenix aircraft.
const DOOR_STATES_QUERY: &str = "query EfbxDoorStates {
          dataRef {
            l1: dataRef(name: \"doors.control.d1l\") { value }
            r1: dataRef(name: \"doors.control.d1r\") { value }
            l2: dataRef(name: \"doors.control.d4l\") { value }
            r2: dataRef(name: \"doors.control.d4r\") { value }
            forwardCargo: dataRef(name: \"doors.cargo.forward\") { value }
            aftCargo: dataRef(name: \"doors.cargo.aft\") { value }
          }
        }";

/// The mutation that opens a passenger door of the Fenix aircraft.
const PASSENGER_DOOR_MUTATION: &str = "mutation EfbxGsxPassengerDoor($name: String!, $value: Int!) { dataRef { writeInt(name: $name, value: $value) } }";

/// The mutation that opens a cargo door of the Fenix aircraft.
const CARGO_DOOR_MUTATION: &str = "mutation EfbxGsxCargoDoor($name: String!, $value: Boolean!) { dataRef { writeBool(name: $name, value: $value) } }";

/// The mutation that switches the ground power unit of the Fenix aircraft.
const GROUND_POWER_MUTATION: &str = "mutation EfbxSetGroundPower($connected: Boolean!) {
  dataRef {
    gpu: writeBool(name: \"groundservice.groundpower\", value: $connected)
  }
}";

/// The client of the GraphQL service of the Fenix aircraft.
///
/// The original keeps one HTTP client for the service. The port builds the
/// client when it is needed, because the service only exists while the
/// simulator of the Fenix aircraft runs.
#[derive(Clone, Default)]
pub struct FenixClient {
    http: Arc<OnceCell<reqwest::Client>>,
}

impl FenixClient {
    /// Builds a client.
    pub fn new() -> Self {
        Self::default()
    }

    /// The HTTP client of the service.
    async fn client(&self) -> Result<&reqwest::Client, String> {
        self.http
            .get_or_try_init(|| async {
                reqwest::Client::builder()
                    .timeout(Duration::from_secs(15))
                    .build()
                    .map_err(|error| error.to_string())
            })
            .await
    }

    /// Sends a query to the service of the Fenix aircraft.
    ///
    /// The original refuses a response that is not a successful status
    /// code, a body that is not a JSON document and a document that holds
    /// errors.
    pub async fn send(&self, query: &str, variables: Value) -> Result<Value, String> {
        self.send_with_timeout(query, variables, Duration::from_secs(15))
            .await
    }

    /// Sends a query to the service of the Fenix aircraft with a timeout.
    pub async fn send_with_timeout(
        &self,
        query: &str,
        variables: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let client = self.client().await?;
        let response = client
            .post(FENIX_GRAPHQL_URL)
            .timeout(timeout)
            .json(&json!({ "query": query, "variables": variables }))
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = response.status();
        let body = response.text().await.map_err(|error| error.to_string())?;
        if !status.is_success() {
            return Err(format!(
                "Fenix GraphQL returned HTTP {}: {body}",
                status.as_u16()
            ));
        }
        let document: Value = serde_json::from_str(&body)
            .map_err(|_| "Fenix GraphQL returned an invalid JSON response.".to_owned())?;
        if let Some(errors) = document.get("errors").and_then(Value::as_array) {
            if !errors.is_empty() {
                let detail = errors
                    .iter()
                    .filter_map(|error| error.get("message").and_then(Value::as_str))
                    .filter(|message| !message.trim().is_empty())
                    .collect::<Vec<_>>()
                    .join("; ");
                return Err(if detail.is_empty() {
                    "Fenix GraphQL rejected the request.".to_owned()
                } else {
                    format!("Fenix GraphQL rejected the request: {detail}")
                });
            }
        }
        Ok(document)
    }

    /// Reads the state of the doors of the Fenix aircraft.
    ///
    /// The original reads the doors with a timeout of four seconds and
    /// reports the position of every door as a fraction between zero and
    /// one. A door that the aircraft does not report has no fraction.
    pub async fn door_fractions(&self) -> Result<Vec<(String, Option<f64>)>, String> {
        let document = self
            .send_with_timeout(DOOR_STATES_QUERY, json!({}), Duration::from_secs(4))
            .await?;
        let values = document
            .get("data")
            .and_then(|data| data.get("dataRef"))
            .ok_or_else(|| "Fenix did not return door state data.".to_owned())?;
        Ok(vec![
            ("point_0".to_owned(), passenger_fraction(values, "l1")),
            ("point_4".to_owned(), passenger_fraction(values, "r1")),
            ("point_3".to_owned(), passenger_fraction(values, "l2")),
            ("point_7".to_owned(), passenger_fraction(values, "r2")),
            ("point_8".to_owned(), cargo_fraction(values, "forwardCargo")),
            ("point_9".to_owned(), cargo_fraction(values, "aftCargo")),
        ])
    }

    /// Opens or closes a door of the Fenix aircraft.
    ///
    /// The original writes an integer for a passenger door and a boolean for
    /// a cargo door. The passenger door uses one for a closed door and two
    /// for an open door.
    pub async fn set_door(&self, data_ref: &str, open: bool) -> Result<(), String> {
        let passenger = data_ref.to_ascii_lowercase().starts_with("doors.control.");
        let (query, variables) = if passenger {
            (
                PASSENGER_DOOR_MUTATION,
                json!({ "name": data_ref, "value": if open { 2 } else { 1 } }),
            )
        } else {
            (
                CARGO_DOOR_MUTATION,
                json!({ "name": data_ref, "value": open }),
            )
        };
        let document = self.send(query, variables).await?;
        let field = if passenger { "writeInt" } else { "writeBool" };
        let accepted = document
            .get("data")
            .and_then(|data| data.get("dataRef"))
            .and_then(|data_ref| data_ref.get(field))
            .and_then(Value::as_bool);
        if accepted != Some(true) {
            return Err(format!(
                "Fenix did not accept the door command for {data_ref}."
            ));
        }
        Ok(())
    }

    /// Switches the ground power unit of the Fenix aircraft.
    pub async fn set_gpu(&self, connected: bool) -> Result<(), String> {
        let document = self
            .send(GROUND_POWER_MUTATION, json!({ "connected": connected }))
            .await?;
        let accepted = document
            .get("data")
            .and_then(|data| data.get("dataRef"))
            .and_then(|data_ref| data_ref.get("gpu"))
            .and_then(Value::as_bool);
        if accepted == Some(false) {
            return Err("Fenix did not accept the ground power command.".to_owned());
        }
        Ok(())
    }
}

/// The text of the value of a data reference.
///
/// The original reads the value with `ToString()`, so a string keeps its
/// text and a number keeps its digits.
fn reference_text(values: &Value, key: &str) -> Option<String> {
    match values.get(key).and_then(|value| value.get("value")) {
        Some(Value::String(text)) => Some(text.trim().to_owned()),
        Some(Value::Null) | None => None,
        Some(other) => Some(other.to_string().trim().to_owned()),
    }
}

/// The fraction of a passenger door of the Fenix aircraft.
///
/// The original reads one for a closed door and two for an open door. Every
/// other value means that the aircraft did not report the door.
fn passenger_fraction(values: &Value, key: &str) -> Option<f64> {
    match reference_text(values, key).as_deref() {
        Some("1") => Some(0.0),
        Some("2") => Some(1.0),
        _ => None,
    }
}

/// The fraction of a cargo door of the Fenix aircraft.
///
/// The original reads false or zero for a closed door and true or one for
/// an open door. Every other value means that the aircraft did not report
/// the door.
fn cargo_fraction(values: &Value, key: &str) -> Option<f64> {
    match reference_text(values, key)
        .as_deref()
        .map(str::to_lowercase)
        .as_deref()
    {
        Some("false") | Some("0") => Some(0.0),
        Some("true") | Some("1") => Some(1.0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{cargo_fraction, passenger_fraction};
    use serde_json::json;

    #[test]
    fn reads_the_fraction_of_a_passenger_door() {
        let values = json!({ "l1": { "value": "1" }, "r1": { "value": "2" } });
        assert_eq!(passenger_fraction(&values, "l1"), Some(0.0));
        assert_eq!(passenger_fraction(&values, "r1"), Some(1.0));
        assert_eq!(passenger_fraction(&values, "missing"), None);
    }

    #[test]
    fn reads_the_fraction_of_a_cargo_door() {
        let values = json!({
            "forwardCargo": { "value": "false" },
            "aftCargo": { "value": "TRUE" }
        });
        assert_eq!(cargo_fraction(&values, "forwardCargo"), Some(0.0));
        assert_eq!(cargo_fraction(&values, "aftCargo"), Some(1.0));
        assert_eq!(cargo_fraction(&values, "missing"), None);
    }
}
