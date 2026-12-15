//! The jetways and the parkings of the simulator.
//!
//! The original connector reads the stand of the aircraft out of the
//! facilities of the simulator and reads the state of the native jetway out
//! of the jetway data of the simulator. Both packets carry a fixed layout,
//! so this module decodes them into the structures that the server uses.
//!
//! The layout is the one of the managed wrapper of SimConnect, whose
//! structures are packed and whose members are listed in the order of the
//! definition of the facility.

/// The size of one item of the jetway data.
pub const JETWAY_DATA_SIZE: usize = 160;

/// The size of the item of an airport.
pub const AIRPORT_FACILITY_SIZE: usize = 24;

/// The size of the item of a taxi parking.
pub const TAXI_PARKING_FACILITY_SIZE: usize = 32;

/// A position of the simulator in degrees and feet.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LatLonAlt {
    /// The latitude in degrees.
    pub latitude: f64,
    /// The longitude in degrees.
    pub longitude: f64,
    /// The altitude in feet.
    pub altitude: f64,
}

/// The orientation of an object of the simulator.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PitchBankHeading {
    /// The pitch in degrees.
    pub pitch: f32,
    /// The bank in degrees.
    pub bank: f32,
    /// The heading in degrees.
    pub heading: f32,
}

/// A point of the simulator in meters.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    /// The first axis.
    pub x: f64,
    /// The second axis.
    pub y: f64,
    /// The third axis.
    pub z: f64,
}

/// One jetway of the simulator.
///
/// The original reads the fields of the item of the native library into the
/// structure `SIMCONNECT_JETWAY_DATA`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JetwayData {
    /// The identifier of the airport of the jetway.
    pub airport_icao: String,
    /// The index of the parking of the jetway.
    pub parking_index: i32,
    /// The position of the jetway.
    pub position: LatLonAlt,
    /// The orientation of the jetway.
    pub orientation: PitchBankHeading,
    /// The state of the jetway.
    pub status: i32,
    /// The door of the aircraft that the jetway serves.
    pub door: i32,
    /// The position of the door of the aircraft relative to the jetway.
    pub exit_door_relative_position: Point,
    /// The position of the main handle of the jetway.
    pub main_handle_position: Point,
    /// The position of the secondary handle of the jetway.
    pub secondary_handle: Point,
    /// The position of the lock of the wheels of the jetway.
    pub wheel_ground_lock: Point,
    /// The object of the simulator that holds the jetway.
    pub jetway_object_id: u32,
    /// The object of the simulator that the jetway serves.
    pub attached_object_id: u32,
}

/// The airport of a facility.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AirportFacility {
    /// The latitude of the airport in degrees.
    pub latitude: f64,
    /// The longitude of the airport in degrees.
    pub longitude: f64,
    /// The identifier of the airport.
    pub icao: String,
}

/// A taxi parking of an airport.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TaxiParkingFacility {
    /// The kind of the parking.
    pub parking_type: i32,
    /// The name of the parking.
    pub name: i32,
    /// The suffix of the parking.
    pub suffix: i32,
    /// The number of the parking.
    pub number: u32,
    /// The heading of the parking in degrees.
    pub heading: f32,
    /// The radius of the parking in meters.
    pub radius: f32,
    /// The offset of the parking along the first axis in meters.
    pub bias_x: f32,
    /// The offset of the parking along the third axis in meters.
    pub bias_z: f32,
}

/// Decodes the items of the jetway data.
///
/// The packet of the jetways holds the items one after another. A packet
/// that is too short holds no item.
pub fn decode_jetway_data(bytes: &[u8]) -> Vec<JetwayData> {
    let (chunks, _) = bytes.as_chunks::<JETWAY_DATA_SIZE>();
    chunks.iter().map(|chunk| decode_jetway(chunk)).collect()
}

/// Decodes one item of the jetway data.
fn decode_jetway(bytes: &[u8]) -> JetwayData {
    JetwayData {
        airport_icao: read_string(bytes, 0, 8),
        parking_index: read_i32(bytes, 8),
        position: LatLonAlt {
            latitude: read_f64(bytes, 12),
            longitude: read_f64(bytes, 20),
            altitude: read_f64(bytes, 28),
        },
        orientation: PitchBankHeading {
            pitch: read_f32(bytes, 36),
            bank: read_f32(bytes, 40),
            heading: read_f32(bytes, 44),
        },
        status: read_i32(bytes, 48),
        door: read_i32(bytes, 52),
        exit_door_relative_position: read_point(bytes, 56),
        main_handle_position: read_point(bytes, 80),
        secondary_handle: read_point(bytes, 104),
        wheel_ground_lock: read_point(bytes, 128),
        jetway_object_id: read_u32(bytes, 152),
        attached_object_id: read_u32(bytes, 156),
    }
}

/// Decodes the item of an airport.
pub fn decode_airport_facility(bytes: &[u8]) -> AirportFacility {
    AirportFacility {
        latitude: read_f64(bytes, 0),
        longitude: read_f64(bytes, 8),
        icao: read_string(bytes, 16, 8),
    }
}

/// Decodes the item of a taxi parking.
pub fn decode_taxi_parking_facility(bytes: &[u8]) -> TaxiParkingFacility {
    TaxiParkingFacility {
        parking_type: read_i32(bytes, 0),
        name: read_i32(bytes, 4),
        suffix: read_i32(bytes, 8),
        number: read_u32(bytes, 12),
        heading: read_f32(bytes, 16),
        radius: read_f32(bytes, 20),
        bias_x: read_f32(bytes, 24),
        bias_z: read_f32(bytes, 28),
    }
}

/// Reads one unsigned integer of an item.
fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    bytes
        .get(offset..offset + 4)
        .and_then(|slice| slice.try_into().ok())
        .map(u32::from_le_bytes)
        .unwrap_or(0)
}

/// Reads one signed integer of an item.
fn read_i32(bytes: &[u8], offset: usize) -> i32 {
    read_u32(bytes, offset) as i32
}

/// Reads one single precision number of an item.
fn read_f32(bytes: &[u8], offset: usize) -> f32 {
    bytes
        .get(offset..offset + 4)
        .and_then(|slice| slice.try_into().ok())
        .map(f32::from_le_bytes)
        .unwrap_or(0.0)
}

/// Reads one double precision number of an item.
fn read_f64(bytes: &[u8], offset: usize) -> f64 {
    bytes
        .get(offset..offset + 8)
        .and_then(|slice| slice.try_into().ok())
        .map(f64::from_le_bytes)
        .unwrap_or(0.0)
}

/// Reads one point of an item.
fn read_point(bytes: &[u8], offset: usize) -> Point {
    Point {
        x: read_f64(bytes, offset),
        y: read_f64(bytes, offset + 8),
        z: read_f64(bytes, offset + 16),
    }
}

/// Reads a fixed size, null terminated string of an item.
///
/// The original trims the spaces and the null bytes of the end of the
/// string.
fn read_string(bytes: &[u8], offset: usize, length: usize) -> String {
    let slice = bytes.get(offset..offset + length).unwrap_or_default();
    let end = slice
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end])
        .trim_end_matches(['\0', ' '])
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::{
        decode_airport_facility, decode_jetway_data, decode_taxi_parking_facility, JetwayData,
        JETWAY_DATA_SIZE,
    };

    /// Builds one item of the jetway data.
    fn jetway_bytes() -> Vec<u8> {
        let mut bytes = vec![0_u8; JETWAY_DATA_SIZE];
        bytes[..8].copy_from_slice(b"EGLL\0\0\0\0");
        bytes[8..12].copy_from_slice(&12_i32.to_le_bytes());
        bytes[12..20].copy_from_slice(&51.5_f64.to_le_bytes());
        bytes[20..28].copy_from_slice(&(-0.2_f64).to_le_bytes());
        bytes[28..36].copy_from_slice(&120.0_f64.to_le_bytes());
        bytes[36..40].copy_from_slice(&1.5_f32.to_le_bytes());
        bytes[40..44].copy_from_slice(&(-2.5_f32).to_le_bytes());
        bytes[44..48].copy_from_slice(&270.0_f32.to_le_bytes());
        bytes[48..52].copy_from_slice(&7_i32.to_le_bytes());
        bytes[52..56].copy_from_slice(&2_i32.to_le_bytes());
        bytes[56..64].copy_from_slice(&0.5_f64.to_le_bytes());
        bytes[64..72].copy_from_slice(&1.5_f64.to_le_bytes());
        bytes[72..80].copy_from_slice(&2.5_f64.to_le_bytes());
        bytes[152..156].copy_from_slice(&99_u32.to_le_bytes());
        bytes[156..160].copy_from_slice(&100_u32.to_le_bytes());
        bytes
    }

    #[test]
    fn decodes_the_item_of_a_jetway() {
        let decoded = decode_jetway_data(&jetway_bytes());
        assert_eq!(decoded.len(), 1);
        let jetway: &JetwayData = &decoded[0];
        assert_eq!(jetway.airport_icao, "EGLL");
        assert_eq!(jetway.parking_index, 12);
        assert_eq!(jetway.position.latitude, 51.5);
        assert_eq!(jetway.position.longitude, -0.2);
        assert_eq!(jetway.position.altitude, 120.0);
        assert_eq!(jetway.orientation.pitch, 1.5);
        assert_eq!(jetway.orientation.bank, -2.5);
        assert_eq!(jetway.orientation.heading, 270.0);
        assert_eq!(jetway.status, 7);
        assert_eq!(jetway.door, 2);
        assert_eq!(jetway.exit_door_relative_position.x, 0.5);
        assert_eq!(jetway.exit_door_relative_position.y, 1.5);
        assert_eq!(jetway.exit_door_relative_position.z, 2.5);
        assert_eq!(jetway.jetway_object_id, 99);
        assert_eq!(jetway.attached_object_id, 100);
    }

    #[test]
    fn decodes_the_items_of_a_jetway_packet() {
        let mut bytes = jetway_bytes();
        bytes.extend_from_slice(&jetway_bytes());
        assert_eq!(decode_jetway_data(&bytes).len(), 2);
    }

    #[test]
    fn ignores_a_packet_that_is_too_short() {
        assert!(decode_jetway_data(&jetway_bytes()[..JETWAY_DATA_SIZE - 1]).is_empty());
    }

    #[test]
    fn decodes_the_item_of_an_airport() {
        let mut bytes = vec![0_u8; 24];
        bytes[0..8].copy_from_slice(&51.5_f64.to_le_bytes());
        bytes[8..16].copy_from_slice(&(-0.2_f64).to_le_bytes());
        bytes[16..21].copy_from_slice(b"EGLL\0");

        let airport = decode_airport_facility(&bytes);
        assert_eq!(airport.latitude, 51.5);
        assert_eq!(airport.longitude, -0.2);
        assert_eq!(airport.icao, "EGLL");
    }

    #[test]
    fn decodes_the_item_of_a_taxi_parking() {
        let mut bytes = vec![0_u8; 32];
        bytes[0..4].copy_from_slice(&10_i32.to_le_bytes());
        bytes[4..8].copy_from_slice(&15_i32.to_le_bytes());
        bytes[8..12].copy_from_slice(&3_i32.to_le_bytes());
        bytes[12..16].copy_from_slice(&42_u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&90.0_f32.to_le_bytes());
        bytes[20..24].copy_from_slice(&15.5_f32.to_le_bytes());
        bytes[24..28].copy_from_slice(&1.5_f32.to_le_bytes());
        bytes[28..32].copy_from_slice(&2.5_f32.to_le_bytes());

        let parking = decode_taxi_parking_facility(&bytes);
        assert_eq!(parking.parking_type, 10);
        assert_eq!(parking.name, 15);
        assert_eq!(parking.suffix, 3);
        assert_eq!(parking.number, 42);
        assert_eq!(parking.heading, 90.0);
        assert_eq!(parking.radius, 15.5);
        assert_eq!(parking.bias_x, 1.5);
        assert_eq!(parking.bias_z, 2.5);
    }
}
