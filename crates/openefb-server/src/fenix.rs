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

/// The query that reads the settings of the Fenix aircraft.
///
/// The original reads the settings of the aircraft to know its type and the
/// number of its auxiliary tanks.
const FUEL_CONFIGURATION_QUERY: &str =
    "query EfbxFenixFuelConfiguration { settings { state { settings { key value } } } }";

/// The mutation that writes the planned fuel of the Fenix aircraft.
const PLANNED_FUEL_MUTATION: &str = "mutation EfbxFenixPlannedFuel($value: Int!) {
  dataRef {
    writeInt(name: \"fenix.efb.ui.plannedFuel\", value: $value)
  }
}";

/// The mutation that writes the fuel target of the Fenix aircraft.
const FUEL_TARGET_MUTATION: &str = "mutation EfbxFenixFuelTarget($value: Float!) {
  dataRef {
    writeFloat(name: \"aircraft.refuel.fuelTarget.kg\", value: $value)
  }
}";

/// The mutation that writes the target of the fuel of the Fenix aircraft.
///
/// The original writes the target of the fuel with this mutation when it
/// starts the refuelling of the aircraft.
const FUEL_TARGET_SET_MUTATION: &str = "mutation EfbxSetFuelTarget($targetFuelKg: Float!) {
  dataRef {
    fuelTarget: writeFloat(name: \"aircraft.refuel.fuelTarget.kg\", value: $targetFuelKg)
  }
}";

/// The query that reads the planned fuel and the fuel target back.
const PLANNED_FUEL_READBACK_QUERY: &str = "query {
  dataRef {
    planned: dataRef(name: \"fenix.efb.ui.plannedFuel\") { value }
    target: dataRef(name: \"aircraft.refuel.fuelTarget.kg\") { value }
  }
}";

/// The mutation that switches the refuelling power of the Fenix aircraft.
const REFUELING_POWER_MUTATION: &str = "mutation EfbxSetRefuelingPower($enabled: Boolean!) {
  dataRef {
    refuelingPower: writeBool(name: \"aircraft.refuel.refuelingPower\", value: $enabled)
  }
}";

/// The mutation that writes the total fuel of the Fenix aircraft.
const TOTAL_FUEL_MUTATION: &str = "mutation EfbxSetTotalFuel($totalFuelKg: Float!) {
  dataRef {
    totalFuel: writeFloat(name: \"aircraft.fuel.total.amount.kg\", value: $totalFuelKg)
  }
}";

/// The query that reads the total fuel of the Fenix aircraft.
const CURRENT_FUEL_QUERY: &str = "query EfbxCurrentFuel {
  dataRef {
    totalFuelKG: dataRef(name: \"aircraft.fuel.total.amount.kg\") { value }
  }
}";

/// The mutation that names the account of SimBrief in the settings of the
/// electronic flight bag of the Fenix aircraft.
///
/// The original writes the account of the pilot before it starts the import
/// of the plan, so that the electronic flight bag of the aircraft fetches
/// the same plan.
const SET_SIMBRIEF_ID_MUTATION: &str = "mutation SetSetting($setSetting: SetSettingInput!) { settings { setSetting(setSetting: $setSetting) { success } } }";

/// The mutation that clears the marker of the plan that the electronic flight
/// bag of the Fenix aircraft applied.
const CLEAR_APPLIED_PLAN_MUTATION: &str = "mutation { dataRef { writeString(name: \"fenix.efb.ui.appliedSimbriefPlanId\", value: \"\") } }";

/// The query that reads the type of the aircraft of the Fenix aircraft.
const AIRCRAFT_TYPE_QUERY: &str =
    "query { dataRef { type: dataRef(name: \"fenix.efb.aircraft.type\") { value } } }";

/// The query that reads the capacity of the cabin of the Fenix aircraft.
const PASSENGER_CAPACITY_QUERY: &str = "query EfbxPassengerCapacity {
  dataRef {
    z1: dataRef(name: \"aircraft.passengers.zone1.capacity\") { value }
    z2: dataRef(name: \"aircraft.passengers.zone2.capacity\") { value }
    z3: dataRef(name: \"aircraft.passengers.zone3.capacity\") { value }
    z4: dataRef(name: \"aircraft.passengers.zone4.capacity\") { value }
  }
}";

/// The query that reads the booking of the cabin of the Fenix aircraft.
const BOOKED_LOAD_QUERY: &str = "query { dataRef { id: dataRef(name: \"fenix.efb.ui.appliedSimbriefPlanId\") { value } p: dataRef(name: \"fenix.efb.ui.plannedPassengerCount\") { value } seats: dataRef(name: \"fenix.efb.passengers.booked.string\") { value } } }";

/// The query that reads the plan that the aircraft applied and the seats
/// that it booked.
///
/// The original reads the booking of the cabin with this query before it
/// starts the import of the plan of SimBrief.
const BOOKING_BEFORE_IMPORT_QUERY: &str = "query { dataRef { id: dataRef(name: \"fenix.efb.ui.appliedSimbriefPlanId\") { value } seats: dataRef(name: \"fenix.efb.passengers.booked.string\") { value } } }";

/// The query that reads the seats that the electronic flight bag booked.
///
/// The original reads the layout of the booked seats before it starts the
/// boarding, so that it does not move a passenger to another seat.
const BOOKED_SEAT_LAYOUT_QUERY: &str =
    "query { dataRef { booked: dataRef(name: \"fenix.efb.passengers.booked.string\") { value } } }";

/// The mutation that writes the load of the Fenix aircraft.
///
/// The original writes the seats of the cabin and the weight of the three
/// holds of the aircraft with one mutation.
const SET_PAYLOAD_MUTATION: &str = "mutation EfbxSetPayload(
  $occupiedSeats: String!,
  $forwardCargoKg: Float!,
  $aftCargoKg: Float!,
  $bulkCargoKg: Float!
) {
  dataRef {
    passengers: writeString(name: \"aircraft.passengers.seatOccupation.string\", value: $occupiedSeats)
    forwardCargo: writeFloat(name: \"aircraft.cargo.forward.amount\", value: $forwardCargoKg)
    aftCargo: writeFloat(name: \"aircraft.cargo.aft.amount\", value: $aftCargoKg)
    bulkCargo: writeFloat(name: \"aircraft.cargo.bulk.amount\", value: $bulkCargoKg)
  }
}";

/// The capacity of the fuel of a Fenix aircraft.
///
/// The original reads the type of the aircraft and the number of its
/// auxiliary tanks from the settings of the aircraft and computes the
/// capacity of the fuel from them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FenixFuelCapacity {
    /// The type of the aircraft, in upper case.
    pub type_code: String,
    /// The number of the auxiliary tanks of the aircraft.
    pub act_count: i32,
    /// The capacity of the fuel of the aircraft in kilograms.
    pub capacity_kg: i32,
}

/// The client of the GraphQL service of the Fenix aircraft.
///
/// The original keeps one HTTP client for the service. The port builds the
/// client when it is needed, because the service only exists while the
/// simulator of the Fenix aircraft runs.
#[derive(Clone, Default)]
pub struct FenixClient {
    http: Arc<OnceCell<reqwest::Client>>,
    graphql_url: Arc<std::sync::RwLock<String>>,
}

impl FenixClient {
    /// Builds a client.
    pub fn new() -> Self {
        Self::default()
    }

    /// Selects the address of the GraphQL service.
    ///
    /// The address of the service is configurable so that the tests can
    /// point the routes at a mock service.
    pub fn set_graphql_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.graphql_url.write() {
            *configured = url.unwrap_or_else(|| FENIX_GRAPHQL_URL.to_owned());
        }
    }

    /// The address of the GraphQL service.
    fn graphql_url(&self) -> String {
        self.graphql_url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| FENIX_GRAPHQL_URL.to_owned())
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
        self.send_classified(query, variables, timeout)
            .await
            .map_err(|failure| failure.message().to_owned())
    }

    /// Sends a query to the service of the Fenix aircraft and tells why the
    /// request failed.
    ///
    /// The original answers a request that cannot reach the service with a
    /// status of `503` and a request that times out with a status of `504`.
    /// A service that refuses the request fails the order of the caller.
    pub async fn send_classified(
        &self,
        query: &str,
        variables: Value,
        timeout: Duration,
    ) -> Result<Value, FenixFailure> {
        let client = self.client().await.map_err(FenixFailure::Unavailable)?;
        let response = client
            .post(self.graphql_url())
            .timeout(timeout)
            .json(&json!({ "query": query, "variables": variables }))
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    FenixFailure::Timeout(error.to_string())
                } else {
                    FenixFailure::Unavailable(error.to_string())
                }
            })?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|error| FenixFailure::Unavailable(error.to_string()))?;
        if !status.is_success() {
            return Err(FenixFailure::Rejected(format!(
                "Fenix GraphQL returned HTTP {}: {body}",
                status.as_u16()
            )));
        }
        let document: Value = serde_json::from_str(&body).map_err(|_| {
            FenixFailure::Rejected("Fenix GraphQL returned an invalid JSON response.".to_owned())
        })?;
        if let Some(errors) = document.get("errors").and_then(Value::as_array) {
            if !errors.is_empty() {
                let detail = errors
                    .iter()
                    .filter_map(|error| error.get("message").and_then(Value::as_str))
                    .filter(|message| !message.trim().is_empty())
                    .collect::<Vec<_>>()
                    .join("; ");
                return Err(FenixFailure::Rejected(if detail.is_empty() {
                    "Fenix GraphQL rejected the request.".to_owned()
                } else {
                    format!("Fenix GraphQL rejected the request: {detail}")
                }));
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

    /// Reads the capacity of the fuel of the Fenix aircraft.
    ///
    /// The original reads the settings of the aircraft with a timeout of
    /// five seconds and refuses an aircraft whose type it does not know.
    pub async fn fuel_capacity(&self) -> Result<FenixFuelCapacity, String> {
        let document = self
            .send_with_timeout(FUEL_CONFIGURATION_QUERY, json!({}), Duration::from_secs(5))
            .await?;
        let settings = document
            .get("data")
            .and_then(|data| data.get("settings"))
            .and_then(|settings| settings.get("state"))
            .and_then(|state| state.get("settings"))
            .and_then(Value::as_array)
            .ok_or_else(|| "Fenix did not return its aircraft settings.".to_owned())?;

        let type_code = read_setting(settings, "type_code")
            .unwrap_or_default()
            .trim()
            .to_uppercase();
        let act_value = read_setting(settings, "act_count");
        let mut act_count = 0;
        let capacity_kg = match type_code.as_str() {
            "A319" | "A320" => 19_004,
            "A321" => {
                act_count = act_value
                    .as_deref()
                    .and_then(|value| value.trim().parse::<i32>().ok())
                    .filter(|count| (0..=2).contains(count))
                    .ok_or_else(|| "Fenix returned an unsupported A321 ACT count.".to_owned())?;
                18_644 + 2_349 * act_count
            }
            other => {
                return Err(format!(
                    "Fenix returned an unsupported aircraft type: {other}"
                ))
            }
        };
        Ok(FenixFuelCapacity {
            type_code,
            act_count,
            capacity_kg,
        })
    }

    /// Writes the planned fuel of the Fenix aircraft.
    ///
    /// The original writes the planned fuel of the electronic flight bag and
    /// the fuel target of the aircraft and reads both of them back. It
    /// refuses the write when the aircraft does not report the value that
    /// was written.
    pub async fn write_planned_fuel(&self, fuel_kg: i32) -> Result<(), String> {
        let document = self
            .send(PLANNED_FUEL_MUTATION, json!({ "value": fuel_kg }))
            .await?;
        if !write_accepted(&document, "writeInt") {
            return Err("Fenix rejected fenix.efb.ui.plannedFuel".to_owned());
        }

        let document = self
            .send(FUEL_TARGET_MUTATION, json!({ "value": fuel_kg as f64 }))
            .await?;
        if !write_accepted(&document, "writeFloat") {
            return Err("Fenix rejected aircraft.refuel.fuelTarget.kg".to_owned());
        }

        let document = self.send(PLANNED_FUEL_READBACK_QUERY, json!({})).await?;
        let values = document.get("data").and_then(|data| data.get("dataRef"));
        let planned = values
            .and_then(|values| values.get("planned"))
            .and_then(|reference| reference.get("value"))
            .and_then(read_number);
        let target = values
            .and_then(|values| values.get("target"))
            .and_then(|reference| reference.get("value"))
            .and_then(read_number);
        let target_kg = fuel_kg as f64;
        let planned_matches = planned.is_some_and(|value| (value - target_kg).abs() < 1.0);
        let target_matches = target.is_some_and(|value| (value - target_kg).abs() < 1.0);
        if !planned_matches || !target_matches {
            return Err(
                "Fenix planned-fuel readback did not match the confirmed tanks value.".to_owned(),
            );
        }
        Ok(())
    }

    /// Switches the refuelling power of the Fenix aircraft.
    ///
    /// The original switches the refuelling power of the aircraft before it
    /// writes the target of the fuel and switches it off when the fuel has
    /// settled. It does not read the answer of the write, so the port only
    /// reports a failure of the request itself.
    pub async fn set_refueling_power(&self, enabled: bool) -> Result<(), String> {
        self.send(REFUELING_POWER_MUTATION, json!({ "enabled": enabled }))
            .await
            .map(|_| ())
    }

    /// Writes the target of the fuel of the Fenix aircraft.
    ///
    /// The original writes the target of the fuel of the aircraft when it
    /// starts the refuelling. It does not read the answer of the write, so
    /// the port only reports a failure of the request itself.
    pub async fn set_fuel_target(&self, fuel_kg: f64) -> Result<(), String> {
        self.send(FUEL_TARGET_SET_MUTATION, json!({ "targetFuelKg": fuel_kg }))
            .await
            .map(|_| ())
    }

    /// Writes the total fuel of the Fenix aircraft.
    ///
    /// The original writes the total fuel of the aircraft after it has
    /// written the target of the fuel. It does not read the answer of the
    /// write, so the port only reports a failure of the request itself.
    pub async fn set_total_fuel(&self, fuel_kg: f64) -> Result<(), String> {
        self.send(TOTAL_FUEL_MUTATION, json!({ "totalFuelKg": fuel_kg }))
            .await
            .map(|_| ())
    }

    /// Reads the total fuel of the Fenix aircraft.
    ///
    /// The original reads the amount of the fuel of the aircraft and refuses
    /// an amount that is not a number that is not negative.
    pub async fn total_fuel_kg(&self) -> Result<f64, String> {
        let document = self.send(CURRENT_FUEL_QUERY, json!({})).await?;
        let value = document
            .get("data")
            .and_then(|data| data.get("dataRef"))
            .and_then(|data_ref| data_ref.get("totalFuelKG"))
            .and_then(|reference| reference.get("value"))
            .and_then(read_number);
        match value {
            Some(value) if value.is_finite() && value >= 0.0 => Ok(value),
            _ => Err("Fenix did not report a valid current total fuel quantity.".to_owned()),
        }
    }

    /// Names the account of SimBrief in the electronic flight bag of the
    /// Fenix aircraft.
    ///
    /// The original writes the account of the pilot before it starts the
    /// import of the plan and refuses the import when the aircraft does not
    /// confirm the account.
    pub async fn set_simbrief_id(&self, account: &str) -> Result<(), String> {
        let document = self
            .send(
                SET_SIMBRIEF_ID_MUTATION,
                json!({
                    "setSetting": {
                        "key": "simbrief_id",
                        "value": account,
                        "persist": false,
                    }
                }),
            )
            .await?;
        let accepted = document
            .get("data")
            .and_then(|data| data.get("settings"))
            .and_then(|settings| settings.get("setSetting"))
            .and_then(|setting| setting.get("success"))
            .and_then(Value::as_bool);
        if accepted != Some(true) {
            return Err("Fenix did not confirm its SimBrief username update.".to_owned());
        }
        Ok(())
    }

    /// Reads the type of the aircraft of the Fenix aircraft.
    ///
    /// The original reads the type before it starts the import of the plan
    /// and refuses the import when the aircraft does not report a type that
    /// it supports.
    pub async fn aircraft_type(&self) -> Result<String, String> {
        let document = self.send(AIRCRAFT_TYPE_QUERY, json!({})).await?;
        let values = document
            .get("data")
            .and_then(|data| data.get("dataRef"))
            .ok_or_else(|| "Fenix did not return the type of its aircraft.".to_owned())?;
        Ok(reference_text(values, "type").unwrap_or_default())
    }

    /// Reads the capacity of the cabin of the Fenix aircraft.
    ///
    /// The original adds the capacity of the four zones of the cabin and
    /// refuses an aircraft that does not report a capacity between one and
    /// three hundred passengers.
    pub async fn passenger_capacity(&self) -> Result<i32, String> {
        self.passenger_capacity_classified()
            .await
            .map_err(|failure| failure.message().to_owned())
    }

    /// Reads the capacity of the cabin of the Fenix aircraft and tells why
    /// the request failed.
    pub async fn passenger_capacity_classified(&self) -> Result<i32, FenixFailure> {
        let document = self
            .send_classified(PASSENGER_CAPACITY_QUERY, json!({}), Duration::from_secs(15))
            .await?;
        let values = document
            .get("data")
            .and_then(|data| data.get("dataRef"))
            .ok_or_else(|| {
                FenixFailure::Rejected("Fenix did not return passenger capacity data.".to_owned())
            })?;
        let capacity = ["z1", "z2", "z3", "z4"]
            .iter()
            .map(|key| {
                values
                    .get(*key)
                    .and_then(|reference| reference.get("value"))
                    .and_then(read_number)
                    .unwrap_or(0.0)
            })
            .sum::<f64>();
        let capacity = round_away_from_zero(capacity) as i32;
        if capacity <= 0 || capacity > 300 {
            return Err(FenixFailure::Rejected(
                "Fenix did not report a valid passenger capacity.".to_owned(),
            ));
        }
        Ok(capacity)
    }

    /// Reads the booking of the cabin of the Fenix aircraft.
    ///
    /// The original reads the plan that the aircraft applied, the number of
    /// the passengers that the electronic flight bag planned and the seats
    /// that the aircraft booked.
    pub async fn booked_load(&self) -> Result<FenixBookedLoad, String> {
        let document = self.send(BOOKED_LOAD_QUERY, json!({})).await?;
        let values = document
            .get("data")
            .and_then(|data| data.get("dataRef"))
            .ok_or_else(|| "Fenix did not return the booked load of its cabin.".to_owned())?;
        Ok(FenixBookedLoad {
            applied_plan_id: reference_text(values, "id").unwrap_or_default(),
            planned_passengers: values
                .get("p")
                .and_then(|reference| reference.get("value"))
                .and_then(read_number),
            booked_seats: reference_text(values, "seats")
                .unwrap_or_default()
                .split(',')
                .map(|seat| seat.trim().to_owned())
                .collect(),
        })
    }

    /// Reads the booking of the cabin before the import of the plan of
    /// SimBrief.
    ///
    /// The original reads the plan that the aircraft applied and the seats
    /// that it booked before it starts the import, so it can clear the
    /// marker of a plan that does not belong to the plan that it imports.
    pub async fn booking_before_import(&self) -> Result<FenixBookedLoad, String> {
        let document = self.send(BOOKING_BEFORE_IMPORT_QUERY, json!({})).await?;
        let values = document
            .get("data")
            .and_then(|data| data.get("dataRef"))
            .ok_or_else(|| "Fenix did not return the booked load of its cabin.".to_owned())?;
        Ok(FenixBookedLoad {
            applied_plan_id: reference_text(values, "id").unwrap_or_default(),
            planned_passengers: None,
            booked_seats: reference_text(values, "seats")
                .unwrap_or_default()
                .split(',')
                .map(|seat| seat.trim().to_owned())
                .collect(),
        })
    }

    /// Clears the marker of the plan that the electronic flight bag of the
    /// Fenix aircraft applied.
    ///
    /// The original clears the marker when the aircraft reports a booking
    /// that does not belong to the plan that it imports.
    pub async fn clear_applied_plan(&self) -> Result<(), String> {
        let document = self.send(CLEAR_APPLIED_PLAN_MUTATION, json!({})).await?;
        if !write_accepted(&document, "writeString") {
            return Err("Fenix did not clear its stale applied-plan marker.".to_owned());
        }
        Ok(())
    }

    /// Reads the seats that the electronic flight bag of the Fenix aircraft
    /// booked.
    ///
    /// The original reads the layout of the booked seats before it starts the
    /// boarding, so that it does not move a passenger to another seat.
    pub async fn booked_seat_layout(&self) -> Result<Vec<String>, FenixFailure> {
        let document = self
            .send_classified(BOOKED_SEAT_LAYOUT_QUERY, json!({}), Duration::from_secs(15))
            .await?;
        let values = document
            .get("data")
            .and_then(|data| data.get("dataRef"))
            .ok_or_else(|| {
                FenixFailure::Rejected("Fenix did not return its booked-seat layout.".to_owned())
            })?;
        Ok(reference_text(values, "booked")
            .unwrap_or_default()
            .split(',')
            .map(|seat| seat.trim().to_owned())
            .collect())
    }

    /// Writes the load of the Fenix aircraft.
    ///
    /// The original writes the seats of the cabin and the weight of the three
    /// holds of the aircraft with one mutation. It does not read the answer
    /// of the write, so the port only reports a failure of the request.
    pub async fn set_payload(
        &self,
        occupied_seats: &str,
        forward_cargo_kg: f64,
        aft_cargo_kg: f64,
        bulk_cargo_kg: f64,
    ) -> Result<(), FenixFailure> {
        self.send_classified(
            SET_PAYLOAD_MUTATION,
            json!({
                "occupiedSeats": occupied_seats,
                "forwardCargoKg": forward_cargo_kg,
                "aftCargoKg": aft_cargo_kg,
                "bulkCargoKg": bulk_cargo_kg,
            }),
            Duration::from_secs(15),
        )
        .await
        .map(|_| ())
    }
}

/// The booking of the cabin of the Fenix aircraft.
#[derive(Debug, Clone, PartialEq)]
pub struct FenixBookedLoad {
    /// The identifier of the plan that the aircraft applied.
    pub applied_plan_id: String,
    /// The number of the passengers that the electronic flight bag planned.
    pub planned_passengers: Option<f64>,
    /// The seats of the cabin, one entry for every seat.
    pub booked_seats: Vec<String>,
}

/// The failure of a request to the GraphQL service of the Fenix aircraft.
///
/// The original answers a request that cannot reach the service with a status
/// of `503` and a request that times out with a status of `504`. A service
/// that refuses the request fails the order of the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FenixFailure {
    /// The service could not be reached.
    Unavailable(String),
    /// The service did not answer in time.
    Timeout(String),
    /// The service refused the request.
    Rejected(String),
}

impl FenixFailure {
    /// The message of the failure.
    pub fn message(&self) -> &str {
        match self {
            Self::Unavailable(message) | Self::Timeout(message) | Self::Rejected(message) => {
                message
            }
        }
    }
}

/// Rounds a number away from zero.
///
/// The original rounds the capacity of the cabin of the aircraft away from
/// zero, while the rest of the connector rounds to the nearest even number.
fn round_away_from_zero(value: f64) -> f64 {
    if value >= 0.0 {
        (value + 0.5).floor()
    } else {
        (value - 0.5).ceil()
    }
}

/// Whether the Fenix aircraft accepted a write.
///
/// The original reads the field of the mutation and refuses the write when
/// the field is not `true`.
fn write_accepted(document: &Value, field: &str) -> bool {
    document
        .get("data")
        .and_then(|data| data.get("dataRef"))
        .and_then(|data_ref| data_ref.get(field))
        .and_then(Value::as_bool)
        == Some(true)
}

/// Reads a setting of the Fenix aircraft.
///
/// The original looks for the first setting whose key matches the name of
/// the setting, ignoring the case, and reads its value as text.
fn read_setting(settings: &[Value], key: &str) -> Option<String> {
    settings
        .iter()
        .filter_map(Value::as_object)
        .find(|setting| {
            setting
                .get("key")
                .map(|value| token_text(value).eq_ignore_ascii_case(key))
                .unwrap_or(false)
        })
        .and_then(|setting| setting.get("value"))
        .map(token_text)
}

/// The text of a value of the document of the Fenix aircraft.
///
/// The original reads the values with `ToString()`, so a string keeps its
/// text and a number keeps its digits.
fn token_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Bool(flag) => {
            if *flag {
                "True".to_owned()
            } else {
                "False".to_owned()
            }
        }
        other => other.to_string(),
    }
}

/// Reads a number of the document of the Fenix aircraft.
///
/// The original reads the numbers with the invariant culture, so a number
/// keeps its value and a text that holds a number is read as one.
fn read_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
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
    use super::{cargo_fraction, passenger_fraction, round_away_from_zero};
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

    #[test]
    fn rounds_the_capacity_away_from_zero() {
        assert_eq!(round_away_from_zero(180.4), 180.0);
        assert_eq!(round_away_from_zero(180.5), 181.0);
        assert_eq!(round_away_from_zero(-180.5), -181.0);
    }
}
