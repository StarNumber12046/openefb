//! The SimConnect data definitions of the original connector.
//!
//! The original connector builds its data definitions with a series of
//! `AddToDataDefinition` calls. The order of the calls is the order of the
//! bytes inside a received sample, so the port keeps the same order and the
//! same names.
//!
//! See `docs/reverse-engineering/simconnect.md` for the recovered contract.

/// The data type of one entry of a data definition.
///
/// The values are the ones of the native `SIMCONNECT_DATATYPE` enumeration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataType {
    /// A `SIMCONNECT_DATATYPE_STRING256` value.
    String256,
    /// A `SIMCONNECT_DATATYPE_FLOAT64` value.
    Float64,
    /// A `SIMCONNECT_DATATYPE_FLOAT32` value.
    Float32,
    /// A `SIMCONNECT_DATATYPE_INT32` value.
    Int32,
    /// A `SIMCONNECT_DATATYPE_INT64` value.
    Int64,
}

impl DataType {
    /// The size of one value of the type in bytes.
    ///
    /// The size does not depend on the length of the string; a `STRING256`
    /// always occupies 256 bytes.
    pub const fn size(self) -> usize {
        match self {
            Self::String256 => 256,
            Self::Float64 | Self::Int64 => 8,
            Self::Float32 | Self::Int32 => 4,
        }
    }

    /// Whether the type carries a string.
    pub const fn is_string(self) -> bool {
        matches!(self, Self::String256)
    }
}

/// One entry of a data definition.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// The name of the SimConnect variable.
    pub name: String,
    /// The unit of the variable. The original passes `null` for the values
    /// that have no unit.
    pub unit: Option<String>,
    /// The data type of the variable.
    pub data_type: DataType,
    /// The size of the variable. The original always passes `0f`.
    pub size: f32,
}

impl Field {
    /// Builds an entry of a data definition.
    pub fn new(name: &str, unit: Option<&str>, data_type: DataType) -> Self {
        Self {
            name: name.to_owned(),
            unit: unit.map(str::to_owned),
            data_type,
            size: 0.0,
        }
    }

    /// The size of the entry in bytes.
    pub fn byte_size(&self) -> usize {
        self.data_type.size()
    }
}

/// A named set of data definition entries.
#[derive(Debug, Clone, PartialEq)]
pub struct DefinitionSet {
    /// The name of the set.
    pub name: String,
    /// The entries of the set, in the order of the original.
    pub fields: Vec<Field>,
}

impl DefinitionSet {
    /// Builds a data definition set.
    pub fn new(name: &str, fields: Vec<Field>) -> Self {
        Self {
            name: name.to_owned(),
            fields,
        }
    }

    /// The size of one sample of the set in bytes.
    pub fn sample_size(&self) -> usize {
        self.fields.iter().map(Field::byte_size).sum()
    }
}

/// The number of payload stations that the original reads.
pub const PAYLOAD_STATION_COUNT: usize = 24;

/// The number of engines that the original reads.
pub const ENGINE_COUNT: usize = 4;

/// The data definition of the aircraft status.
///
/// The original reads the user aircraft once per second and decodes the
/// sample positionally. The order of the entries is therefore part of the
/// contract.
pub fn aircraft_status() -> DefinitionSet {
    let mut fields = vec![
        Field::new("title", None, DataType::String256),
        Field::new("Plane Latitude", Some("degrees"), DataType::Float64),
        Field::new("Plane Longitude", Some("degrees"), DataType::Float64),
        Field::new("SEA LEVEL PRESSURE", Some("Millibars"), DataType::Float64),
        Field::new(
            "PLANE HEADING DEGREES MAGNETIC",
            Some("degrees"),
            DataType::Float64,
        ),
        Field::new(
            "GPS GROUND MAGNETIC TRACK",
            Some("radians"),
            DataType::Float64,
        ),
        Field::new("AIRSPEED INDICATED", Some("Knots"), DataType::Float64),
        Field::new("GROUND VELOCITY", Some("Knots"), DataType::Float64),
        Field::new("MAGVAR", Some("degrees"), DataType::Float64),
        Field::new("PLANE PITCH DEGREES", Some("degrees"), DataType::Float64),
        Field::new("PLANE BANK DEGREES", Some("degrees"), DataType::Float64),
        Field::new("TOTAL WEIGHT", Some("pounds"), DataType::Float64),
        Field::new(
            "FUEL TOTAL QUANTITY WEIGHT",
            Some("pounds"),
            DataType::Float64,
        ),
        Field::new("EMPTY WEIGHT", Some("pounds"), DataType::Float64),
        Field::new("MAX GROSS WEIGHT", Some("pounds"), DataType::Float64),
        Field::new("CG PERCENT", Some("percent over 100"), DataType::Float64),
        Field::new(
            "CG PERCENT LATERAL",
            Some("percent over 100"),
            DataType::Float64,
        ),
        Field::new("CG FWD LIMIT", Some("percent over 100"), DataType::Float64),
        Field::new("CG AFT LIMIT", Some("percent over 100"), DataType::Float64),
        Field::new("PAYLOAD STATION COUNT", Some("number"), DataType::Float64),
    ];

    for index in 1..=PAYLOAD_STATION_COUNT {
        fields.push(Field::new(
            &format!("PAYLOAD STATION NAME:{index}"),
            None,
            DataType::String256,
        ));
        fields.push(Field::new(
            &format!("PAYLOAD STATION WEIGHT:{index}"),
            Some("pounds"),
            DataType::Float64,
        ));
    }

    fields.extend([
        Field::new("ZULU DAY OF YEAR", Some("number"), DataType::Float64),
        Field::new("ZULU TIME", Some("number"), DataType::Float64),
        Field::new("ZULU YEAR", Some("number"), DataType::Float64),
        Field::new("PLANE ALT ABOVE GROUND", Some("feet"), DataType::Float64),
        Field::new("VERTICAL SPEED", Some("feet per second"), DataType::Float64),
        Field::new(
            "PLANE HEADING DEGREES TRUE",
            Some("degrees"),
            DataType::Float64,
        ),
        Field::new("GPS GROUND TRUE TRACK", Some("radians"), DataType::Float64),
        Field::new(
            "GEAR TOTAL PCT EXTENDED",
            Some("Percent"),
            DataType::Float64,
        ),
        Field::new("PLANE ALTITUDE", Some("feet"), DataType::Float64),
        Field::new("INDICATED ALTITUDE", Some("feet"), DataType::Float64),
        Field::new("BRAKE PARKING POSITION", Some("Bool"), DataType::Int32),
        Field::new("SIM ON GROUND", None, DataType::Int32),
        Field::new("SIMULATION RATE", Some("number"), DataType::Float64),
    ]);

    for index in 1..=ENGINE_COUNT {
        fields.push(Field::new(
            &format!("ENG COMBUSTION:{index}"),
            Some("Bool"),
            DataType::Float64,
        ));
    }

    for index in 1..=ENGINE_COUNT {
        fields.push(Field::new(
            &format!("TURB ENG N1:{index}"),
            Some("Percent"),
            DataType::Float64,
        ));
    }

    fields.extend([
        Field::new("AMBIENT WIND DIRECTION", Some("degrees"), DataType::Float64),
        Field::new("AMBIENT WIND VELOCITY", Some("knots"), DataType::Float64),
        Field::new("AMBIENT VISIBILITY", Some("meters"), DataType::Float64),
        Field::new("AMBIENT IN CLOUD", Some("Bool"), DataType::Int32),
        Field::new(
            "ENV CLOUD DENSITY",
            Some("Percent Over 100"),
            DataType::Float64,
        ),
        Field::new(
            "PLANE TOUCHDOWN LATITUDE",
            Some("radians"),
            DataType::Float64,
        ),
        Field::new(
            "PLANE TOUCHDOWN LONGITUDE",
            Some("radians"),
            DataType::Float64,
        ),
        Field::new(
            "PLANE TOUCHDOWN NORMAL VELOCITY",
            Some("feet per second"),
            DataType::Float64,
        ),
        Field::new("FUEL TOTAL CAPACITY", Some("gallons"), DataType::Float64),
    ]);

    DefinitionSet::new("AircraftStatus", fields)
}

/// The data definition of the fuel capacities.
///
/// The original reads the eleven tanks of the aircraft in one sample.
pub fn fuel_capacity_info() -> DefinitionSet {
    let tanks = [
        "FuelTankCenterCapacity",
        "FuelTankCenter2Capacity",
        "FuelTankCenter3Capacity",
        "FuelTankExternal1Capacity",
        "FuelTankExternal2Capacity",
        "FuelTankLeftAuxCapacity",
        "FuelTankLeftMainCapacity",
        "FuelTankLeftTipCapacity",
        "FuelTankRightAuxCapacity",
        "FuelTankRightMainCapacity",
        "FuelTankRightTipCapacity",
    ];

    DefinitionSet::new(
        "FuelCapacityInfo",
        tanks
            .iter()
            .map(|tank| Field::new(tank, Some("gallons"), DataType::Float64))
            .collect(),
    )
}

/// The data definition of the fuel levels.
///
/// The original reads the eleven tanks of the aircraft in one sample.
pub fn fuel_fill_level() -> DefinitionSet {
    let tanks = [
        "FuelTankCenterFill",
        "FuelTankCenter2Fill",
        "FuelTankCenter3Fill",
        "FuelTankExternal1Fill",
        "FuelTankExternal2Fill",
        "FuelTankLeftAuxFill",
        "FuelTankLeftMainFill",
        "FuelTankLeftTipFill",
        "FuelTankRightAuxFill",
        "FuelTankRightMainFill",
        "FuelTankRightTipFill",
    ];

    DefinitionSet::new(
        "FuelFillLevel",
        tanks
            .iter()
            .map(|tank| Field::new(tank, Some("gallons"), DataType::Float64))
            .collect(),
    )
}

/// The eleven fuel tanks of the original, in the order of the enumeration
/// `Data.FuelTank`.
pub const FUEL_TANKS: [&str; 11] = [
    "LEFT",
    "RIGHT",
    "LEFTAUX",
    "RIGHTAUX",
    "CENTER",
    "CENTER2",
    "CENTER3",
    "EXTERNAL1",
    "EXTERNAL2",
    "RIGHTTIP",
    "LEFTTIP",
];

/// The order of the tanks inside the sample of the fuel data.
///
/// The data definitions list the tanks in the order of the SimConnect
/// variables, which is not the order of the enumeration `Data.FuelTank`.
pub const FUEL_TANK_SAMPLE_ORDER: [&str; 11] = [
    "CENTER",
    "CENTER2",
    "CENTER3",
    "EXTERNAL1",
    "EXTERNAL2",
    "LEFTAUX",
    "LEFT",
    "LEFTTIP",
    "RIGHTAUX",
    "RIGHT",
    "RIGHTTIP",
];

/// The SimConnect variable that holds the quantity of every fuel tank.
///
/// The original maps the tank of the enumeration `Data.FuelTank` onto the
/// variable that holds its quantity.
pub const FUEL_TANK_SIM_VARS: [(&str, &str); 11] = [
    ("LEFT", "FUEL TANK LEFT MAIN QUANTITY"),
    ("RIGHT", "FUEL TANK RIGHT MAIN QUANTITY"),
    ("LEFTAUX", "FUEL TANK LEFT AUX QUANTITY"),
    ("RIGHTAUX", "FUEL TANK RIGHT AUX QUANTITY"),
    ("CENTER", "FUEL TANK CENTER QUANTITY"),
    ("CENTER2", "FUEL TANK CENTER2 QUANTITY"),
    ("CENTER3", "FUEL TANK CENTER3 QUANTITY"),
    ("EXTERNAL1", "FUEL TANK EXTERNAL1 QUANTITY"),
    ("EXTERNAL2", "FUEL TANK EXTERNAL2 QUANTITY"),
    ("RIGHTTIP", "FUEL TANK RIGHT TIP QUANTITY"),
    ("LEFTTIP", "FUEL TANK LEFT TIP QUANTITY"),
];

/// The SimConnect variable of one fuel tank.
///
/// The name of the tank is the name of the enumeration `Data.FuelTank`.
pub fn fuel_tank_sim_var(tank: &str) -> Option<&'static str> {
    FUEL_TANK_SIM_VARS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(tank))
        .map(|(_, variable)| *variable)
}

#[cfg(test)]
mod tests {
    use super::{
        aircraft_status, fuel_capacity_info, fuel_fill_level, DataType, DefinitionSet,
        ENGINE_COUNT, PAYLOAD_STATION_COUNT,
    };

    #[test]
    fn builds_the_aircraft_status_in_the_original_order() {
        let definition = aircraft_status();
        assert_eq!(definition.name, "AircraftStatus");
        assert_eq!(definition.fields[0].name, "title");
        assert_eq!(definition.fields[0].data_type, DataType::String256);
        assert_eq!(definition.fields[0].unit, None);
        assert_eq!(definition.fields[1].name, "Plane Latitude");
        assert_eq!(definition.fields[19].name, "PAYLOAD STATION COUNT");

        // The payload stations follow the count, the name and the weight of
        // every station alternate.
        let first_station = 20;
        assert_eq!(
            definition.fields[first_station].name,
            "PAYLOAD STATION NAME:1"
        );
        assert_eq!(
            definition.fields[first_station + 1].name,
            "PAYLOAD STATION WEIGHT:1"
        );
        assert_eq!(
            definition.fields[first_station + (PAYLOAD_STATION_COUNT - 1) * 2].name,
            "PAYLOAD STATION NAME:24"
        );

        let zulu = first_station + PAYLOAD_STATION_COUNT * 2;
        assert_eq!(definition.fields[zulu].name, "ZULU DAY OF YEAR");
        assert_eq!(definition.fields[zulu + 12].name, "SIMULATION RATE");
        assert_eq!(definition.fields[zulu + 13].name, "ENG COMBUSTION:1");
        assert_eq!(
            definition.fields[zulu + 13 + ENGINE_COUNT].name,
            "TURB ENG N1:1"
        );
        assert_eq!(
            definition.fields[zulu + 13 + ENGINE_COUNT * 2].name,
            "AMBIENT WIND DIRECTION"
        );
        assert_eq!(
            definition.fields.last().expect("a field").name,
            "FUEL TOTAL CAPACITY"
        );
        assert_eq!(definition.fields.len(), 98);
    }

    #[test]
    fn keeps_the_sample_size_of_the_original() {
        let definition = aircraft_status();
        // The title and the 24 station names are strings, every other value
        // is a double, and the three integers are four bytes wide.
        let strings = 1 + PAYLOAD_STATION_COUNT;
        let doubles = definition.fields.len() - strings - 3;
        let expected = strings * 256 + doubles * 8 + 3 * 4;
        assert_eq!(definition.sample_size(), expected);
        assert_eq!(definition.sample_size(), 6972);
    }

    #[test]
    fn reads_the_eleven_fuel_tanks() {
        for definition in [fuel_capacity_info(), fuel_fill_level()] {
            assert_eq!(definition.fields.len(), 11);
            assert!(definition
                .fields
                .iter()
                .all(|field| field.data_type == DataType::Float64));
        }
    }

    #[test]
    fn reports_the_size_of_the_types() {
        assert_eq!(DataType::String256.size(), 256);
        assert_eq!(DataType::Float64.size(), 8);
        assert_eq!(DataType::Int32.size(), 4);
        assert!(DataType::String256.is_string());
        assert!(!DataType::Float64.is_string());
    }

    #[test]
    fn names_the_definition_sets_of_the_original() {
        assert_eq!(aircraft_status().name, "AircraftStatus");
        assert_eq!(fuel_capacity_info().name, "FuelCapacityInfo");
        assert_eq!(fuel_fill_level().name, "FuelFillLevel");
        let _: DefinitionSet = aircraft_status();
    }
}
