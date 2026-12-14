//! The aircraft status sample and its mapping onto the published telemetry.
//!
//! The original connector decodes the SimConnect sample positionally and
//! fills the static `Location` class. This module owns the same mapping,
//! including the .NET rounding rules.

use crate::definition::{DataType, DefinitionSet, ENGINE_COUNT, PAYLOAD_STATION_COUNT};

/// The number of pounds in one kilogram.
pub const POUNDS_PER_KILOGRAM: f64 = 0.453_592_37;

/// The number of litres in one US gallon.
pub const LITRES_PER_GALLON: f64 = 3.78541;

/// The kilograms of Jet A in one litre.
///
/// The original converts the gallons of the simulator into kilograms with
/// this density.
pub const JET_A_DENSITY_KG_PER_LITRE: f64 = 0.8;

/// One raw sample of the aircraft status.
#[derive(Debug, Clone, Default)]
pub struct AircraftStatusSample {
    /// The title of the loaded aircraft.
    pub title: String,
    /// The latitude in degrees.
    pub latitude: f64,
    /// The longitude in degrees.
    pub longitude: f64,
    /// The sea level pressure in millibars.
    pub pressure: f64,
    /// The magnetic heading in degrees.
    pub heading: f64,
    /// The magnetic ground track in radians.
    pub track: f64,
    /// The indicated airspeed in knots.
    pub speed: f64,
    /// The ground speed in knots.
    pub ground_speed: f64,
    /// The magnetic variation in degrees.
    pub magnetic_variation: f64,
    /// The pitch in degrees.
    pub pitch: f64,
    /// The roll in degrees.
    pub roll: f64,
    /// The gross weight in pounds.
    pub gross_weight: f64,
    /// The fuel on board in pounds.
    pub fuel_on_board: f64,
    /// The empty weight in pounds.
    pub empty_weight: f64,
    /// The maximum gross weight in pounds.
    pub max_gross_weight: f64,
    /// The centre of gravity, as a fraction over one.
    pub centre_of_gravity: f64,
    /// The lateral centre of gravity, as a fraction over one.
    pub centre_of_gravity_lateral: f64,
    /// The forward centre of gravity limit, as a fraction over one.
    pub centre_of_gravity_forward_limit: f64,
    /// The aft centre of gravity limit, as a fraction over one.
    pub centre_of_gravity_aft_limit: f64,
    /// The number of payload stations that the aircraft reported.
    pub payload_station_count: f64,
    /// The names of the payload stations.
    pub payload_station_names: Vec<String>,
    /// The weights of the payload stations in pounds.
    pub payload_station_weights: Vec<f64>,
    /// The day of the year of the simulated time.
    pub day: f64,
    /// The seconds of the simulated time.
    pub time: f64,
    /// The year of the simulated time.
    pub year: f64,
    /// The height above ground in feet.
    pub above_ground_level: f64,
    /// The vertical speed in feet per second.
    pub vertical_speed: f64,
    /// The true heading in degrees.
    pub heading_true: f64,
    /// The true ground track in radians.
    pub track_true: f64,
    /// The percentage of the gear that is extended.
    pub gear: f64,
    /// The altitude above mean sea level in feet.
    pub altitude_amsl: f64,
    /// The indicated altitude in feet.
    pub indicated_altitude: f64,
    /// Whether the parking brake is set.
    pub parking_brake_set: bool,
    /// Whether the aircraft is on the ground.
    pub on_ground: bool,
    /// The simulation rate.
    pub simulation_rate: f64,
    /// The combustion state of the four engines.
    pub engine_combustion: [f64; ENGINE_COUNT],
    /// The N1 of the four engines in percent.
    pub engine_n1: [f64; ENGINE_COUNT],
    /// The ambient wind direction in degrees.
    pub ambient_wind_direction: f64,
    /// The ambient wind speed in knots.
    pub ambient_wind_velocity: f64,
    /// The ambient visibility in metres.
    pub ambient_visibility: f64,
    /// Whether the aircraft is in cloud.
    pub ambient_in_cloud: bool,
    /// The cloud density, as a percentage over one hundred.
    pub cloud_density: f64,
    /// The latitude of the last touchdown in radians.
    pub touchdown_latitude: f64,
    /// The longitude of the last touchdown in radians.
    pub touchdown_longitude: f64,
    /// The normal speed of the last touchdown in feet per second.
    pub touchdown_normal_velocity: f64,
    /// The total fuel capacity of the aircraft in gallons.
    pub fuel_total_capacity: f64,
}

impl AircraftStatusSample {
    /// The names of the payload stations.
    pub fn payload_station_names(&self) -> &[String] {
        &self.payload_station_names
    }

    /// The weights of the payload stations.
    pub fn payload_station_weights(&self) -> &[f64] {
        &self.payload_station_weights
    }
}

/// One payload station of the aircraft.
#[derive(Debug, Clone, PartialEq)]
pub struct PayloadStation {
    /// The one based index of the station.
    pub index: i64,
    /// The name of the station.
    pub name: String,
    /// The weight of the station in pounds.
    pub weight_pounds: f64,
}

/// The telemetry that the connector publishes.
///
/// The fields mirror the static `Location` class of the original connector.
#[derive(Debug, Clone)]
pub struct Telemetry {
    /// Whether the SimConnect session is established.
    pub connected: bool,
    /// The title of the loaded aircraft.
    pub title: String,
    /// The latitude in degrees.
    pub latitude: f64,
    /// The longitude in degrees.
    pub longitude: f64,
    /// The sea level pressure in millibars.
    pub pressure: f64,
    /// The prevailing visibility in metres.
    pub visibility_metres: Option<f64>,
    /// The magnetic heading in degrees.
    pub heading: f64,
    /// The magnetic ground track in degrees.
    pub track: f64,
    /// The indicated airspeed in knots.
    pub speed: f64,
    /// The ground speed in knots.
    pub ground_speed: f64,
    /// The magnetic variation in degrees.
    pub magnetic_variation: f64,
    /// The pitch in degrees.
    pub pitch: f64,
    /// The roll in degrees.
    pub roll: f64,
    /// The gross weight in pounds.
    pub gross_weight: f64,
    /// The fuel on board in pounds.
    pub fuel_on_board: f64,
    /// The total fuel capacity in gallons.
    pub fuel_total_capacity_gallons: Option<f64>,
    /// The empty weight in pounds.
    pub empty_weight: f64,
    /// The maximum gross weight in pounds.
    pub max_gross_weight: f64,
    /// The centre of gravity, as a fraction over one.
    pub centre_of_gravity: f64,
    /// The lateral centre of gravity, as a fraction over one.
    pub centre_of_gravity_lateral: f64,
    /// The forward centre of gravity limit, as a fraction over one.
    pub centre_of_gravity_forward_limit: f64,
    /// The aft centre of gravity limit, as a fraction over one.
    pub centre_of_gravity_aft_limit: f64,
    /// The number of payload stations that the aircraft reported.
    pub payload_station_count: f64,
    /// The payload stations of the aircraft.
    pub payload_stations: Vec<PayloadStation>,
    /// The day of the year of the simulated time.
    pub day: f64,
    /// The seconds of the simulated time.
    pub time: f64,
    /// The year of the simulated time.
    pub year: f64,
    /// The height above ground in feet.
    pub above_ground_level: f64,
    /// The vertical speed in feet per second.
    pub vertical_speed: f64,
    /// The true heading in degrees.
    pub heading_true: f64,
    /// The true ground track in degrees.
    pub track_true: f64,
    /// The percentage of the gear that is extended.
    pub gear: f64,
    /// The altitude above mean sea level in feet.
    pub altitude_amsl: f64,
    /// The indicated altitude in feet.
    pub indicated_altitude: f64,
    /// Whether the parking brake is set.
    pub parking_brake_set: bool,
    /// Whether the aircraft is on the ground.
    pub on_ground: bool,
    /// The simulation rate.
    pub simulation_rate: f64,
    /// The landing rate in feet per second.
    pub landing_rate: f64,
    /// Whether the four engines are running.
    pub engines_running: [bool; ENGINE_COUNT],
    /// The capacity of the eleven fuel tanks in kilograms.
    ///
    /// The order of the tanks is the order of `FUEL_TANK_SAMPLE_ORDER`.
    pub fuel_tank_capacities_kg: [f64; 11],
    /// The level of the eleven fuel tanks in kilograms.
    ///
    /// The order of the tanks is the order of `FUEL_TANK_SAMPLE_ORDER`.
    pub fuel_tank_levels_kg: [f64; 11],
    /// The direction of the ambient wind in degrees.
    ///
    /// The original folds the direction of the wind into the range of zero
    /// to 360 degrees and drops the value when the simulator does not report
    /// a finite direction.
    pub ambient_wind_direction_deg_true: Option<f64>,
    /// The speed of the ambient wind in knots.
    ///
    /// The original drops the value when the simulator does not report a
    /// finite speed or reports a negative one.
    pub ambient_wind_speed_kt: Option<f64>,
    /// The latitude of the last touchdown in degrees.
    pub touchdown_latitude_deg: Option<f64>,
    /// The longitude of the last touchdown in degrees.
    pub touchdown_longitude_deg: Option<f64>,
    /// The normal speed of the last touchdown in feet per second.
    pub touchdown_normal_velocity_fps: Option<f64>,
}

impl Default for Telemetry {
    /// The defaults of the static `Location` class of the original.
    fn default() -> Self {
        Self {
            connected: false,
            title: "None".to_owned(),
            latitude: 0.0,
            longitude: 0.0,
            pressure: 0.0,
            visibility_metres: None,
            heading: 0.0,
            track: 0.0,
            speed: 0.0,
            ground_speed: 0.0,
            magnetic_variation: 0.0,
            pitch: 0.0,
            roll: 0.0,
            gross_weight: 0.0,
            fuel_on_board: 0.0,
            fuel_total_capacity_gallons: None,
            empty_weight: 0.0,
            max_gross_weight: 0.0,
            centre_of_gravity: 0.0,
            centre_of_gravity_lateral: 0.0,
            centre_of_gravity_forward_limit: 0.0,
            centre_of_gravity_aft_limit: 0.0,
            payload_station_count: 0.0,
            payload_stations: Vec::new(),
            day: 0.0,
            time: 0.0,
            year: 0.0,
            above_ground_level: 0.0,
            vertical_speed: 0.0,
            heading_true: 0.0,
            track_true: 0.0,
            gear: 0.0,
            altitude_amsl: 0.0,
            indicated_altitude: 0.0,
            parking_brake_set: false,
            on_ground: false,
            simulation_rate: 1.0,
            landing_rate: 0.0,
            engines_running: [false; ENGINE_COUNT],
            fuel_tank_capacities_kg: [0.0; 11],
            fuel_tank_levels_kg: [0.0; 11],
            ambient_wind_direction_deg_true: None,
            ambient_wind_speed_kt: None,
            touchdown_latitude_deg: None,
            touchdown_longitude_deg: None,
            touchdown_normal_velocity_fps: None,
        }
    }
}

/// Decodes one sample of the fuel data.
///
/// The original reads the eleven tanks of the aircraft in one sample of
/// doubles. The simulator reports the values in gallons, so the port
/// converts them into kilograms with the density of Jet A.
pub fn decode_fuel_tanks(data: &[u8]) -> Option<[f64; 11]> {
    if data.len() < 11 * 8 {
        return None;
    }
    let mut tanks = [0.0_f64; 11];
    for (index, tank) in tanks.iter_mut().enumerate() {
        let offset = index * 8;
        let bytes: [u8; 8] = data[offset..offset + 8].try_into().ok()?;
        let gallons = f64::from_le_bytes(bytes);
        *tank = if gallons.is_finite() {
            gallons * LITRES_PER_GALLON * JET_A_DENSITY_KG_PER_LITRE
        } else {
            0.0
        };
    }
    Some(tanks)
}

/// Maps a raw sample onto the published telemetry.
///
/// The rules are the ones of `simConnect_OnRecvSimobjectDataBytype` of the
/// original connector.
pub fn map_sample(sample: &AircraftStatusSample, connected: bool) -> Telemetry {
    let payload_station_count = sample.payload_station_count.max(0.0);
    let rounded_station_count = round_to_even(payload_station_count, 0) as i64;

    let mut payload_stations = Vec::new();
    for index in 0..PAYLOAD_STATION_COUNT {
        let name = sample
            .payload_station_names
            .get(index)
            .map(String::as_str)
            .unwrap_or_default();
        let weight = sample
            .payload_station_weights
            .get(index)
            .copied()
            .unwrap_or(0.0);
        add_payload_station(
            &mut payload_stations,
            index as i64 + 1,
            name,
            weight,
            rounded_station_count,
        );
    }

    let mut engines_running = [false; ENGINE_COUNT];
    for index in 0..ENGINE_COUNT {
        engines_running[index] =
            is_engine_running(sample.engine_combustion[index], sample.engine_n1[index]);
    }

    Telemetry {
        connected,
        title: sample.title.clone(),
        latitude: sample.latitude,
        longitude: sample.longitude,
        pressure: round_to_even(sample.pressure, 2),
        visibility_metres: calculate_prevailing_visibility_metres(
            sample.ambient_visibility,
            sample.ambient_in_cloud,
            sample.cloud_density,
        ),
        heading: sample.heading,
        track: radians_to_degrees_if_valid(sample.track, true).unwrap_or(0.0),
        speed: round_to_even(sample.speed, 0),
        ground_speed: sample.ground_speed,
        magnetic_variation: sample.magnetic_variation,
        pitch: sample.pitch,
        roll: sample.roll,
        gross_weight: sample.gross_weight,
        fuel_on_board: sample.fuel_on_board,
        fuel_total_capacity_gallons: if sample.fuel_total_capacity.is_finite() {
            Some(sample.fuel_total_capacity)
        } else {
            None
        },
        empty_weight: sample.empty_weight,
        max_gross_weight: sample.max_gross_weight,
        centre_of_gravity: sample.centre_of_gravity,
        centre_of_gravity_lateral: sample.centre_of_gravity_lateral,
        centre_of_gravity_forward_limit: sample.centre_of_gravity_forward_limit,
        centre_of_gravity_aft_limit: sample.centre_of_gravity_aft_limit,
        payload_station_count: sample.payload_station_count,
        payload_stations,
        day: sample.day,
        time: sample.time,
        year: sample.year,
        above_ground_level: round_to_even(sample.above_ground_level, 0),
        vertical_speed: sample.vertical_speed,
        heading_true: sample.heading_true,
        track_true: radians_to_degrees_if_valid(sample.track_true, true).unwrap_or(0.0),
        gear: sample.gear,
        altitude_amsl: sample.altitude_amsl,
        indicated_altitude: sample.indicated_altitude,
        parking_brake_set: sample.parking_brake_set,
        on_ground: sample.on_ground,
        simulation_rate: if sample.simulation_rate.is_finite() && sample.simulation_rate > 0.0 {
            round_to_even(sample.simulation_rate, 3)
        } else {
            1.0
        },
        landing_rate: sample.vertical_speed,
        engines_running,
        fuel_tank_capacities_kg: [0.0; 11],
        fuel_tank_levels_kg: [0.0; 11],
        // The original folds the direction of the wind into the range of
        // zero to 360 degrees and drops the values that the simulator does
        // not report.
        ambient_wind_direction_deg_true: if sample.ambient_wind_direction.is_finite() {
            let direction = sample.ambient_wind_direction % 360.0;
            Some(if direction < 0.0 {
                direction + 360.0
            } else {
                direction
            })
        } else {
            None
        },
        ambient_wind_speed_kt: if sample.ambient_wind_velocity.is_finite()
            && sample.ambient_wind_velocity >= 0.0
        {
            Some(sample.ambient_wind_velocity)
        } else {
            None
        },
        // The simulator reports the position of the last touchdown in
        // radians.
        touchdown_latitude_deg: radians_to_degrees_if_valid(sample.touchdown_latitude, false),
        touchdown_longitude_deg: radians_to_degrees_if_valid(sample.touchdown_longitude, false),
        touchdown_normal_velocity_fps: if sample.touchdown_normal_velocity.is_finite() {
            Some(sample.touchdown_normal_velocity)
        } else {
            None
        },
    }
}

/// Adds a payload station the way the original does.
///
/// A station beyond the reported count is only kept when it has a name or a
/// weight. The name of a station without a name is `Station <index>` and the
/// weight is rounded to one decimal.
fn add_payload_station(
    stations: &mut Vec<PayloadStation>,
    index: i64,
    name: &str,
    weight: f64,
    station_count: i64,
) {
    let blank = name.trim().is_empty();
    // The original branches away when the weight is greater than zero or
    // when it is not a number at all.
    let has_weight = weight > 0.0 || weight.is_nan();
    if index > station_count && blank && !has_weight {
        return;
    }

    stations.push(PayloadStation {
        index,
        name: if blank {
            format!("Station {index}")
        } else {
            name.trim().to_owned()
        },
        weight_pounds: round_to_even(weight, 1),
    });
}

/// Whether an engine is running.
///
/// An engine that burns fuel is running. An engine that does not burn fuel
/// counts as running when it reports an N1 above ten percent.
pub fn is_engine_running(combustion: f64, n1_percent: f64) -> bool {
    if combustion == 0.0 {
        if n1_percent.is_finite() {
            return n1_percent > 10.0;
        }
        return false;
    }
    true
}

/// The prevailing visibility in metres.
///
/// In cloud the visibility is the smaller of the ambient visibility and the
/// visibility that the cloud density implies. The result is rounded away
/// from zero.
pub fn calculate_prevailing_visibility_metres(
    ambient_visibility: f64,
    ambient_in_cloud: bool,
    cloud_density: f64,
) -> Option<f64> {
    let ambient = if ambient_visibility.is_finite() && ambient_visibility >= 0.0 {
        Some(ambient_visibility)
    } else {
        None
    };

    if ambient_in_cloud && cloud_density.is_finite() && cloud_density > 0.0 {
        let cloud_visibility = 60.0 / cloud_density;
        if cloud_visibility.is_finite() && cloud_visibility >= 0.0 {
            return Some(round_away_from_zero(match ambient {
                Some(value) => value.min(cloud_visibility),
                None => cloud_visibility,
            }));
        }
    }

    ambient.map(round_away_from_zero)
}

/// Converts radians into degrees.
///
/// With `normalise_to_360` the result is folded into the range of zero to
/// 360 degrees, otherwise a value outside of minus 180 to 180 degrees is
/// rejected.
pub fn radians_to_degrees_if_valid(value: f64, normalise_to_360: bool) -> Option<f64> {
    if value.is_nan() || value.is_infinite() {
        return None;
    }

    let mut degrees = value * 180.0 / std::f64::consts::PI;
    if normalise_to_360 {
        degrees %= 360.0;
        if degrees < 0.0 {
            degrees += 360.0;
        }
        return Some(degrees);
    }

    if !(-180.0..=180.0).contains(&degrees) {
        return None;
    }
    Some(degrees)
}

/// Rounds a value the way .NET's `Math.Round` does.
///
/// The original rounds with `Math.Round`, which uses the midpoint-to-even
/// rule. Rust's `round` rounds halfway cases away from zero, so the
/// midpoint is resolved here explicitly.
pub fn round_to_even(value: f64, digits: u32) -> f64 {
    if !value.is_finite() {
        return value;
    }

    let factor = 10f64.powi(digits as i32);
    let scaled = value * factor;
    if !scaled.is_finite() {
        return value;
    }

    let floor = scaled.floor();
    let fraction = scaled - floor;
    let midpoint = (fraction - 0.5).abs() <= f64::EPSILON * scaled.abs().max(1.0);
    let rounded = if midpoint {
        if (floor as i64) % 2 == 0 {
            floor
        } else {
            floor + 1.0
        }
    } else {
        scaled.round()
    };

    rounded / factor
}

/// Rounds a value the way .NET's `Math.Round` with `MidpointRounding.AwayFromZero` does.
pub fn round_away_from_zero(value: f64) -> f64 {
    if !value.is_finite() {
        return value;
    }
    let rounded = value.round();
    if (value - value.trunc()).abs() == 0.5 {
        if value > 0.0 {
            return (value.trunc() + 1.0).trunc();
        }
        return (value.trunc() - 1.0).trunc();
    }
    rounded
}

/// The decoded values of one sample of a data definition.
#[derive(Debug, Clone)]
pub enum SampleValue {
    /// A string value.
    Text(String),
    /// A floating point value.
    Number(f64),
}

impl SampleValue {
    /// The string of the value, if it is one.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(value) => Some(value),
            Self::Number(_) => None,
        }
    }

    /// The number of the value, if it is one.
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Text(_) => None,
            Self::Number(value) => Some(*value),
        }
    }
}

/// Decodes one sample of a data definition.
///
/// The sample is decoded positionally, exactly like the managed wrapper of
/// the original connector.
pub fn decode_sample(definition: &DefinitionSet, bytes: &[u8]) -> Option<Vec<SampleValue>> {
    if bytes.len() < definition.sample_size() {
        return None;
    }

    let mut values = Vec::with_capacity(definition.fields.len());
    let mut offset = 0_usize;
    for field in &definition.fields {
        let size = field.byte_size();
        let slice = &bytes[offset..offset + size];
        offset += size;
        values.push(match field.data_type {
            DataType::String256 => SampleValue::Text(decode_string(slice)),
            DataType::Float64 => SampleValue::Number(f64::from_le_bytes(slice.try_into().ok()?)),
            DataType::Float32 => {
                SampleValue::Number(f32::from_le_bytes(slice.try_into().ok()?) as f64)
            }
            DataType::Int32 => {
                SampleValue::Number(i32::from_le_bytes(slice.try_into().ok()?) as f64)
            }
            DataType::Int64 => {
                SampleValue::Number(i64::from_le_bytes(slice.try_into().ok()?) as f64)
            }
        });
    }

    Some(values)
}

/// Decodes a fixed size string of a sample.
///
/// The native library sends a null terminated string that is padded with
/// zeros.
fn decode_string(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// Takes the next number of a decoded sample.
fn take_number(values: &[SampleValue], index: &mut usize) -> f64 {
    let value = values.get(*index).and_then(SampleValue::as_number);
    *index += 1;
    value.unwrap_or(0.0)
}

/// Takes the next string of a decoded sample.
fn take_text(values: &[SampleValue], index: &mut usize) -> String {
    let value = values
        .get(*index)
        .and_then(SampleValue::as_text)
        .unwrap_or_default()
        .to_owned();
    *index += 1;
    value
}

/// Decodes an aircraft status sample.
pub fn decode_aircraft_status(bytes: &[u8]) -> Option<AircraftStatusSample> {
    let definition = crate::definition::aircraft_status();
    let values = decode_sample(&definition, bytes)?;

    let mut index = 0_usize;
    let title = take_text(&values, &mut index);
    let latitude = take_number(&values, &mut index);
    let longitude = take_number(&values, &mut index);
    let pressure = take_number(&values, &mut index);
    let heading = take_number(&values, &mut index);
    let track = take_number(&values, &mut index);
    let speed = take_number(&values, &mut index);
    let ground_speed = take_number(&values, &mut index);
    let magnetic_variation = take_number(&values, &mut index);
    let pitch = take_number(&values, &mut index);
    let roll = take_number(&values, &mut index);
    let gross_weight = take_number(&values, &mut index);
    let fuel_on_board = take_number(&values, &mut index);
    let empty_weight = take_number(&values, &mut index);
    let max_gross_weight = take_number(&values, &mut index);
    let centre_of_gravity = take_number(&values, &mut index);
    let centre_of_gravity_lateral = take_number(&values, &mut index);
    let centre_of_gravity_forward_limit = take_number(&values, &mut index);
    let centre_of_gravity_aft_limit = take_number(&values, &mut index);
    let payload_station_count = take_number(&values, &mut index);

    let mut payload_station_names = Vec::with_capacity(PAYLOAD_STATION_COUNT);
    let mut payload_station_weights = Vec::with_capacity(PAYLOAD_STATION_COUNT);
    for _ in 0..PAYLOAD_STATION_COUNT {
        payload_station_names.push(take_text(&values, &mut index));
        payload_station_weights.push(take_number(&values, &mut index));
    }

    let day = take_number(&values, &mut index);
    let time = take_number(&values, &mut index);
    let year = take_number(&values, &mut index);
    let above_ground_level = take_number(&values, &mut index);
    let vertical_speed = take_number(&values, &mut index);
    let heading_true = take_number(&values, &mut index);
    let track_true = take_number(&values, &mut index);
    let gear = take_number(&values, &mut index);
    let altitude_amsl = take_number(&values, &mut index);
    let indicated_altitude = take_number(&values, &mut index);
    let parking_brake_set = take_number(&values, &mut index) != 0.0;
    let on_ground = take_number(&values, &mut index) != 0.0;
    let simulation_rate = take_number(&values, &mut index);

    let mut engine_combustion = [0.0; ENGINE_COUNT];
    for value in &mut engine_combustion {
        *value = take_number(&values, &mut index);
    }
    let mut engine_n1 = [0.0; ENGINE_COUNT];
    for value in &mut engine_n1 {
        *value = take_number(&values, &mut index);
    }

    let ambient_wind_direction = take_number(&values, &mut index);
    let ambient_wind_velocity = take_number(&values, &mut index);
    let ambient_visibility = take_number(&values, &mut index);
    let ambient_in_cloud = take_number(&values, &mut index) != 0.0;
    let cloud_density = take_number(&values, &mut index);
    let touchdown_latitude = take_number(&values, &mut index);
    let touchdown_longitude = take_number(&values, &mut index);
    let touchdown_normal_velocity = take_number(&values, &mut index);
    let fuel_total_capacity = take_number(&values, &mut index);

    Some(AircraftStatusSample {
        title,
        latitude,
        longitude,
        pressure,
        heading,
        track,
        speed,
        ground_speed,
        magnetic_variation,
        pitch,
        roll,
        gross_weight,
        fuel_on_board,
        empty_weight,
        max_gross_weight,
        centre_of_gravity,
        centre_of_gravity_lateral,
        centre_of_gravity_forward_limit,
        centre_of_gravity_aft_limit,
        payload_station_count,
        payload_station_names,
        payload_station_weights,
        day,
        time,
        year,
        above_ground_level,
        vertical_speed,
        heading_true,
        track_true,
        gear,
        altitude_amsl,
        indicated_altitude,
        parking_brake_set,
        on_ground,
        simulation_rate,
        engine_combustion,
        engine_n1,
        ambient_wind_direction,
        ambient_wind_velocity,
        ambient_visibility,
        ambient_in_cloud,
        cloud_density,
        touchdown_latitude,
        touchdown_longitude,
        touchdown_normal_velocity,
        fuel_total_capacity,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        calculate_prevailing_visibility_metres, decode_aircraft_status, is_engine_running,
        map_sample, radians_to_degrees_if_valid, round_away_from_zero, round_to_even,
        AircraftStatusSample, SampleValue,
    };
    use crate::definition::{aircraft_status, DataType};

    #[test]
    fn rounds_midpoints_towards_the_even_neighbour() {
        assert_eq!(round_to_even(2.5, 0), 2.0);
        assert_eq!(round_to_even(3.5, 0), 4.0);
        assert_eq!(round_to_even(-2.5, 0), -2.0);
        assert_eq!(round_to_even(1.25, 1), 1.2);
        assert_eq!(round_to_even(123.456, 1), 123.5);
    }

    #[test]
    fn rounds_midpoints_away_from_zero() {
        assert_eq!(round_away_from_zero(0.5), 1.0);
        assert_eq!(round_away_from_zero(1.5), 2.0);
        assert_eq!(round_away_from_zero(2.5), 3.0);
        assert_eq!(round_away_from_zero(-0.5), -1.0);
        assert_eq!(round_away_from_zero(-1.5), -2.0);
        assert_eq!(round_away_from_zero(2.4), 2.0);
    }

    #[test]
    fn converts_radians_into_degrees() {
        assert_eq!(
            radians_to_degrees_if_valid(std::f64::consts::PI, true),
            Some(180.0)
        );
        assert_eq!(
            radians_to_degrees_if_valid(-std::f64::consts::FRAC_PI_2, true),
            Some(270.0)
        );
        assert_eq!(radians_to_degrees_if_valid(f64::NAN, true), None);
        assert_eq!(radians_to_degrees_if_valid(f64::INFINITY, false), None);
        assert_eq!(radians_to_degrees_if_valid(10.0, false), None);
        assert_eq!(
            radians_to_degrees_if_valid(1.0, false),
            Some(57.29577951308232)
        );
    }

    #[test]
    fn reports_an_engine_as_running_when_it_burns_fuel() {
        assert!(is_engine_running(1.0, 0.0));
        assert!(!is_engine_running(0.0, 0.0));
        assert!(is_engine_running(0.0, 25.0));
        assert!(!is_engine_running(0.0, 10.0));
        assert!(!is_engine_running(0.0, f64::NAN));
    }

    #[test]
    fn reports_the_prevailing_visibility() {
        assert_eq!(
            calculate_prevailing_visibility_metres(10_000.0, false, 0.0),
            Some(10_000.0)
        );
        // In cloud the visibility is the smaller of the two values.
        assert_eq!(
            calculate_prevailing_visibility_metres(10_000.0, true, 0.2),
            Some(300.0)
        );
        assert_eq!(
            calculate_prevailing_visibility_metres(100.0, true, 0.2),
            Some(100.0)
        );
        assert_eq!(
            calculate_prevailing_visibility_metres(f64::NAN, false, 0.0),
            None
        );
        assert_eq!(
            calculate_prevailing_visibility_metres(-1.0, false, 0.0),
            None
        );
    }

    #[test]
    fn maps_a_sample_onto_the_telemetry() {
        let sample = AircraftStatusSample {
            title: "A320".to_owned(),
            latitude: 51.4,
            longitude: -0.19,
            pressure: 1013.456,
            speed: 250.5,
            above_ground_level: 10_000.4,
            simulation_rate: 2.0,
            ambient_visibility: 10_000.0,
            payload_station_count: 2.0,
            payload_station_names: vec!["FWD HOLD".to_owned(), "   ".to_owned()],
            payload_station_weights: vec![1_000.04, 0.0],
            engine_combustion: [1.0, 0.0, 0.0, 0.0],
            engine_n1: [90.0, 0.0, 0.0, 0.0],
            ..AircraftStatusSample::default()
        };

        let telemetry = map_sample(&sample, true);

        assert_eq!(telemetry.title, "A320");
        assert_eq!(telemetry.pressure, 1013.46);
        assert_eq!(telemetry.speed, 250.0);
        assert_eq!(telemetry.above_ground_level, 10_000.0);
        assert_eq!(telemetry.simulation_rate, 2.0);
        assert_eq!(telemetry.visibility_metres, Some(10_000.0));
        assert_eq!(telemetry.engines_running, [true, false, false, false]);
        // The aircraft reported two stations, so both are kept. The second
        // one has no name and gets the fallback of the original.
        assert_eq!(telemetry.payload_stations.len(), 2);
        assert_eq!(telemetry.payload_stations[0].name, "FWD HOLD");
        assert_eq!(telemetry.payload_stations[0].weight_pounds, 1_000.0);
        assert_eq!(telemetry.payload_stations[1].name, "Station 2");
    }

    #[test]
    fn keeps_a_station_beyond_the_count_when_it_has_a_weight() {
        let sample = AircraftStatusSample {
            payload_station_count: 1.0,
            payload_station_names: vec!["A".to_owned(), "".to_owned()],
            payload_station_weights: vec![0.0, 12.0],
            ..AircraftStatusSample::default()
        };
        let telemetry = map_sample(&sample, true);
        assert_eq!(telemetry.payload_stations.len(), 2);
        assert_eq!(telemetry.payload_stations[1].name, "Station 2");
    }

    #[test]
    fn replaces_a_missing_simulation_rate_with_one() {
        let sample = AircraftStatusSample {
            simulation_rate: 0.0,
            ..AircraftStatusSample::default()
        };
        assert_eq!(map_sample(&sample, true).simulation_rate, 1.0);
    }

    #[test]
    fn decodes_a_sample_positionally() {
        let definition = aircraft_status();
        let mut bytes = vec![0_u8; definition.sample_size()];
        // The title is the first entry and is a null terminated string.
        bytes[..5].copy_from_slice(b"PMDG ");
        let mut offset = 256_usize;
        let mut put = |offset: &mut usize, value: f64| {
            bytes[*offset..*offset + 8].copy_from_slice(&value.to_le_bytes());
            *offset += 8;
        };
        put(&mut offset, 51.5);
        put(&mut offset, -0.25);
        // Skip the pressure, the heading and the track.
        offset += 24;
        put(&mut offset, 240.0);

        let sample = decode_aircraft_status(&bytes).expect("a decoded sample");
        assert_eq!(sample.title, "PMDG ");
        assert_eq!(sample.latitude, 51.5);
        assert_eq!(sample.longitude, -0.25);
        assert_eq!(sample.speed, 240.0);
    }

    #[test]
    fn rejects_a_short_sample() {
        assert!(decode_aircraft_status(&[0_u8; 16]).is_none());
    }

    #[test]
    fn reports_the_kind_of_a_decoded_value() {
        let value = SampleValue::Text("A320".to_owned());
        assert_eq!(value.as_text(), Some("A320"));
        assert_eq!(value.as_number(), None);
        let value = SampleValue::Number(1.0);
        assert_eq!(value.as_number(), Some(1.0));
        assert!(!DataType::Float64.is_string());
    }
}
