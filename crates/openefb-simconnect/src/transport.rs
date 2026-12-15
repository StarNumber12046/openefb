//! The seam between the connector and the native SimConnect library.
//!
//! The original connector talks to the managed wrapper of SimConnect. The
//! wrapper sits on top of the native `SimConnect.dll`, which exposes a plain
//! C API. The port binds the native API directly and hides it behind this
//! trait, so that the lifecycle and the mapping of a sample can be tested
//! without a running simulator.

use crate::definition::{DataType, Field};

/// The error of the native transport.
#[derive(Debug, Clone)]
pub enum TransportError {
    /// The native library could not be found.
    LibraryNotFound(String),
    /// The native library does not export a required function.
    MissingExport(&'static str),
    /// The native library reported a failure.
    Native {
        /// The name of the native call.
        operation: &'static str,
        /// The `HRESULT` of the native call.
        hresult: i32,
    },
    /// The native library was called after it was closed.
    Closed,
    /// The simulator did not answer in time.
    ///
    /// The original waits two seconds for the answer of the simulator when it
    /// reads a local variable of an aircraft.
    Timeout {
        /// The name of the native call.
        operation: &'static str,
    },
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LibraryNotFound(path) => {
                write!(formatter, "the SimConnect library was not found at {path}")
            }
            Self::MissingExport(name) => {
                write!(formatter, "the SimConnect library does not export {name}")
            }
            Self::Native { operation, hresult } => {
                write!(
                    formatter,
                    "the SimConnect call {operation} failed with the HRESULT 0x{hresult:08X}"
                )
            }
            Self::Closed => write!(formatter, "the SimConnect session is closed"),
            Self::Timeout { operation } => {
                write!(
                    formatter,
                    "the SimConnect call {operation} did not answer in time"
                )
            }
        }
    }
}

impl std::error::Error for TransportError {}

/// The period of a data request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    /// The data is never requested.
    Never,
    /// The data is requested once.
    Once,
    /// The data is requested once per visual frame.
    VisualFrame,
    /// The data is requested once per simulation frame.
    SimFrame,
    /// The data is requested once per second.
    Second,
}

impl Period {
    /// The value of the native `SIMCONNECT_PERIOD` enumeration.
    pub const fn native_value(self) -> u32 {
        match self {
            Self::Never => 0,
            Self::Once => 1,
            Self::VisualFrame => 2,
            Self::SimFrame => 3,
            Self::Second => 4,
        }
    }
}

/// The object type of a data request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectType {
    /// The object of the user.
    User,
    /// Every object.
    All,
    /// Every aircraft.
    Aircraft,
    /// Every helicopter.
    Helicopter,
    /// Every boat.
    Boat,
    /// Every ground object.
    Ground,
    /// Every hot air balloon.
    HotAirBalloon,
    /// Every animal.
    Animal,
    /// The avatar of the user.
    UserAvatar,
    /// The current object of the user.
    UserCurrent,
}

impl ObjectType {
    /// The value of the native `SIMCONNECT_SIMOBJECT_TYPE` enumeration.
    pub const fn native_value(self) -> u32 {
        match self {
            Self::User => 0,
            Self::All => 1,
            Self::Aircraft => 2,
            Self::Helicopter => 3,
            Self::Boat => 4,
            Self::Ground => 5,
            Self::HotAirBalloon => 6,
            Self::Animal => 7,
            Self::UserAvatar => 8,
            Self::UserCurrent => 9,
        }
    }
}

/// The place where the simulator broadcasts an event of the CommBus.
///
/// The original names the members of the native enumeration
/// `SIMCONNECT_COMM_BUS_BROADCAST_TO`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommBusBroadcast {
    /// Every JavaScript gauge, every WASM gauge and every SimConnect client
    /// except the connector itself.
    ///
    /// The original broadcasts the fuel of the iniBuilds A380 this way.
    Default,
    /// Every WASM gauge.
    ///
    /// The original broadcasts the fuel of the iniBuilds A220 this way.
    Wasm,
    /// Every JavaScript gauge.
    Js,
    /// Every SimConnect client except the connector itself.
    SimConnect,
}

impl CommBusBroadcast {
    /// The value of the native `SIMCONNECT_COMM_BUS_BROADCAST_TO`
    /// enumeration.
    pub const fn native_value(self) -> u32 {
        match self {
            Self::Js => 1,
            Self::Wasm => 2,
            Self::SimConnect => 8,
            // The default is the union of the three places above.
            Self::Default => 11,
        }
    }
}

/// The period of a request of client data.
///
/// The original names the members of the native enumeration
/// `SIMCONNECT_CLIENT_DATA_PERIOD`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientDataPeriod {
    /// The data is never requested.
    Never,
    /// The data is requested once.
    Once,
    /// The data is requested once per visual frame.
    VisualFrame,
    /// The data is requested when the simulator sets it.
    OnSet,
    /// The data is requested once per second.
    Second,
}

impl ClientDataPeriod {
    /// The value of the native `SIMCONNECT_CLIENT_DATA_PERIOD` enumeration.
    pub const fn native_value(self) -> u32 {
        match self {
            Self::Never => 0,
            Self::Once => 1,
            Self::VisualFrame => 2,
            Self::OnSet => 3,
            Self::Second => 4,
        }
    }
}

/// The flags of a request of client data.
///
/// The original names the members of the native enumeration
/// `SIMCONNECT_CLIENT_DATA_REQUEST_FLAG`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientDataRequestFlag {
    /// The simulator sends the data as it is.
    Default,
    /// The simulator sends the data when it changes.
    Changed,
    /// The simulator sends the data with a tag.
    Tagged,
}

impl ClientDataRequestFlag {
    /// The value of the native `SIMCONNECT_CLIENT_DATA_REQUEST_FLAG`
    /// enumeration.
    pub const fn native_value(self) -> u32 {
        match self {
            Self::Default => 0,
            Self::Changed => 1,
            Self::Tagged => 2,
        }
    }
}

/// The parameters of a request of client data.
///
/// The native call takes nine arguments, so they are grouped in a struct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientDataRequest {
    /// The id of the request.
    pub request_id: u32,
    /// The id of the area of client data.
    pub client_data_id: u32,
    /// The id of the data definition.
    pub definition_id: u32,
    /// The period of the request.
    pub period: ClientDataPeriod,
    /// The flags of the request.
    pub flags: ClientDataRequestFlag,
    /// The origin of the request.
    pub origin: u32,
    /// The interval of the request.
    pub interval: u32,
    /// The limit of the request.
    pub limit: u32,
}

/// The identity of the simulator, as the open event reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenInfo {
    /// The name of the simulator.
    pub application_name: String,
    /// The major version of the simulator.
    pub application_version_major: u32,
    /// The minor version of the simulator.
    pub application_version_minor: u32,
    /// The build of the simulator.
    pub application_build_major: u32,
    /// The build of the simulator.
    pub application_build_minor: u32,
    /// The major version of the SimConnect library.
    pub simconnect_version_major: u32,
    /// The minor version of the SimConnect library.
    pub simconnect_version_minor: u32,
    /// The build of the SimConnect library.
    pub simconnect_build_major: u32,
    /// The build of the SimConnect library.
    pub simconnect_build_minor: u32,
}

/// A message that the simulator sent.
#[derive(Debug, Clone)]
pub enum SimEvent {
    /// The session was opened.
    Open(OpenInfo),
    /// The simulator closed the session.
    Quit,
    /// A sample of a data definition arrived.
    SimObjectData {
        /// The id of the request that asked for the sample.
        request_id: u32,
        /// The id of the object that sent the sample.
        object_id: u32,
        /// The id of the data definition of the sample.
        define_id: u32,
        /// The raw bytes of the sample.
        data: Vec<u8>,
    },
    /// The simulator reported an exception.
    Exception {
        /// The kind of the exception.
        exception: u32,
        /// The id of the sent data.
        send_id: u32,
        /// The index of the sent data.
        index: u32,
    },
    /// The simulator sent the data of an area of client data.
    ///
    /// The original reads the screen of the CDU of the PMDG aircraft and the
    /// unit of its weight this way.
    ClientData {
        /// The id of the request that asked for the data.
        request_id: u32,
        /// The id of the data definition of the data.
        define_id: u32,
        /// The raw bytes of the data.
        data: Vec<u8>,
    },
    /// The simulator sent one item of a facility.
    ///
    /// The original reads the airport and the taxi parkings of an airport
    /// this way, so that it can find the stand of the aircraft.
    FacilityData {
        /// The id of the request that asked for the facility.
        request_id: u32,
        /// The id of the unique request of the facility.
        unique_request_id: u32,
        /// The id of the unique request of the parent of the facility.
        parent_unique_request_id: u32,
        /// The kind of the facility.
        facility_type: u32,
        /// Whether the item is an item of a list.
        is_list_item: u32,
        /// The index of the item in its list.
        item_index: u32,
        /// The number of the items of the list.
        list_size: u32,
        /// The raw bytes of the item.
        data: Vec<u8>,
    },
    /// The simulator finished the facility of a request.
    FacilityDataEnd {
        /// The id of the request that asked for the facility.
        request_id: u32,
    },
    /// The simulator sent the state of the jetways of an airport.
    ///
    /// The original reads the state of the native jetway of the aircraft
    /// this way.
    JetwayData {
        /// The id of the request that asked for the jetways.
        request_id: u32,
        /// The number of the jetways in the answer.
        array_size: u32,
        /// The index of the first jetway of the answer.
        entry_number: u32,
        /// The number of the jetways of the answer in total.
        out_of: u32,
        /// The raw bytes of the jetways.
        data: Vec<u8>,
    },
    /// A message that the port does not use.
    Other {
        /// The kind of the message.
        id: u32,
    },
}

/// The kind of a facility of the simulator.
///
/// The original names the members of the native enumeration
/// `SIMCONNECT_FACILITY_DATA_TYPE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FacilityDataType {
    /// The airport itself.
    Airport,
    /// A taxi parking of an airport.
    TaxiParking,
    /// A kind of facility that the port does not use.
    Other(u32),
}

impl FacilityDataType {
    /// The value of the native `SIMCONNECT_FACILITY_DATA_TYPE` enumeration.
    pub const fn native_value(self) -> u32 {
        match self {
            Self::Airport => 0,
            Self::TaxiParking => 15,
            Self::Other(value) => value,
        }
    }

    /// Reads the kind of a facility out of its native value.
    pub const fn from_native_value(value: u32) -> Self {
        match value {
            0 => Self::Airport,
            4 => Self::TaxiParking,
            other => Self::Other(other),
        }
    }
}

/// The parameters of a data request on one object.
///
/// The native call takes nine arguments, so they are grouped in a struct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectRequest {
    /// The id of the request.
    pub request_id: u32,
    /// The id of the data definition.
    pub definition_id: u32,
    /// The id of the object.
    pub object_id: u32,
    /// The period of the request.
    pub period: Period,
    /// The flags of the request.
    pub flags: u32,
    /// The origin of the request.
    pub origin: u32,
    /// The interval of the request.
    pub interval: u32,
    /// The limit of the request.
    pub limit: u32,
}

/// The native transport of the connector.
///
/// The trait is the seam that keeps the lifecycle testable. The Windows
/// implementation binds the native library, the tests use a fake.
pub trait SimConnectTransport: Send {
    /// Opens a session with the given name.
    fn open(&mut self, name: &str) -> Result<(), TransportError>;

    /// Closes the session.
    fn close(&mut self);

    /// Adds one entry to a data definition.
    fn add_to_data_definition(
        &mut self,
        definition_id: u32,
        field: &Field,
    ) -> Result<(), TransportError>;

    /// Asks for the data of every object of a kind.
    fn request_data_on_sim_object_type(
        &mut self,
        request_id: u32,
        definition_id: u32,
        radius_meters: u32,
        object_type: ObjectType,
    ) -> Result<(), TransportError>;

    /// Asks for the data of one object.
    fn request_data_on_sim_object(&mut self, request: ObjectRequest) -> Result<(), TransportError>;

    /// Processes the messages that the simulator sent.
    fn call_dispatch(&mut self) -> Result<Vec<SimEvent>, TransportError>;

    /// Removes one data definition from the session.
    ///
    /// The original replaces the definition of a single tank before it
    /// writes the level of that tank, so that the definition always holds
    /// exactly one datum.
    fn clear_data_definition(&mut self, definition_id: u32) -> Result<(), TransportError>;

    /// Writes one value into the data of an object.
    ///
    /// The original writes the level of a fuel tank this way: the value is
    /// a double in gallons and the definition holds the quantity of the
    /// tank.
    fn set_data_on_sim_object(
        &mut self,
        definition_id: u32,
        object_id: u32,
        flags: u32,
        value: f64,
    ) -> Result<(), TransportError>;

    /// Maps an event of the connector to an event of the simulator.
    ///
    /// The original maps the event of the profile of an aircraft to the
    /// name `#<number>` before it sends the event.
    fn map_client_event_to_sim_event(
        &mut self,
        event_id: u32,
        name: &str,
    ) -> Result<(), TransportError>;

    /// Sends an event of the connector to the simulator.
    ///
    /// The original sends the events of the PMDG aircraft with the group of
    /// the PMDG events and the flag that makes the group a priority.
    fn transmit_client_event(
        &mut self,
        object_id: u32,
        event_id: u32,
        event_data: u32,
        group_id: u32,
        flags: u32,
    ) -> Result<(), TransportError>;

    /// Sends an event into the CommBus of the simulator.
    ///
    /// The original writes the fuel of the iniBuilds A380 and the fuel of the
    /// iniBuilds A220 into the CommBus of the simulator. The managed wrapper
    /// of SimConnect hands the payload of the event to the native library as
    /// a pointer and as its size in bytes.
    fn call_comm_bus_event(
        &mut self,
        event_name: &str,
        broadcast: CommBusBroadcast,
        data: &[u8],
    ) -> Result<(), TransportError>;

    /// Maps the name of an area of client data to its id.
    ///
    /// The original maps the screen of the CDU of the PMDG aircraft and the
    /// data of its electronic flight bag before it asks for them.
    fn map_client_data_name_to_id(
        &mut self,
        name: &str,
        client_data_id: u32,
    ) -> Result<(), TransportError>;

    /// Adds one entry to the definition of the client data.
    ///
    /// The original reads the screen of the CDU of the PMDG aircraft with a
    /// definition that holds the whole screen in one datum.
    fn add_to_client_data_definition(
        &mut self,
        definition_id: u32,
        offset: u32,
        size_or_type: u32,
    ) -> Result<(), TransportError>;

    /// Removes one definition of the client data from the session.
    fn clear_client_data_definition(&mut self, definition_id: u32) -> Result<(), TransportError>;

    /// Asks for the data of an area of client data.
    fn request_client_data(&mut self, request: ClientDataRequest) -> Result<(), TransportError>;

    /// Adds an event of the connector to a group of notification.
    ///
    /// The original adds the keys of the CDU of the PMDG aircraft to the group
    /// of the events of the aircraft, so that the simulator reports them.
    fn add_client_event_to_notification_group(
        &mut self,
        group_id: u32,
        event_id: u32,
        maskable: bool,
    ) -> Result<(), TransportError>;

    /// Adds one entry to a definition of a facility.
    ///
    /// The original reads the airport and the taxi parkings of an airport
    /// with a definition that opens the airport, names its position and opens
    /// the parkings of the airport.
    fn add_to_facility_definition(
        &mut self,
        definition_id: u32,
        field: &str,
    ) -> Result<(), TransportError>;

    /// Asks for the facilities of an airport.
    ///
    /// The original asks for the airport of the aircraft and for the taxi
    /// parkings of that airport.
    fn request_facility_data(
        &mut self,
        definition_id: u32,
        request_id: u32,
        icao: &str,
        region: &str,
    ) -> Result<(), TransportError>;

    /// Asks for the state of the jetways of an airport.
    ///
    /// The original asks for every jetway of the airport and picks the one of
    /// the stand of the aircraft out of the answer. An empty list of indexes
    /// asks for every jetway of the airport.
    fn request_jetway_data(
        &mut self,
        airport_icao: &str,
        indexes: &[i32],
    ) -> Result<(), TransportError>;
}

/// The value of the native `SIMCONNECT_DATATYPE` enumeration.
pub const fn native_data_type(data_type: DataType) -> u32 {
    match data_type {
        DataType::Int32 => 1,
        DataType::Int64 => 2,
        DataType::Float32 => 3,
        DataType::Float64 => 4,
        DataType::String256 => 9,
    }
}

/// The name of the connector in the SimConnect configuration.
///
/// The original connector registers itself under this name, so the
/// configuration file of the user keeps the same entries.
pub const CONNECTOR_NAME: &str = "efbxConnector";

/// The configuration index of the per-user SimConnect configuration.
///
/// The original connector passes `SIMCONNECT_OPEN_CONFIGINDEX_LOCAL`, which
/// is the largest value of the enumeration.
pub const CONFIG_INDEX_LOCAL: u32 = u32::MAX;

/// A transport that is not connected to a simulator.
///
/// The port uses it when the native library is missing, so that the server
/// keeps running and reports that the simulator is not connected.
#[derive(Debug, Default)]
pub struct UnavailableTransport {
    reason: Option<TransportError>,
}

impl UnavailableTransport {
    /// Builds a transport that reports the given reason.
    pub fn with_reason(reason: TransportError) -> Self {
        Self {
            reason: Some(reason),
        }
    }

    /// The reason why the transport is unavailable.
    pub fn reason(&self) -> Option<&TransportError> {
        self.reason.as_ref()
    }
}

impl SimConnectTransport for UnavailableTransport {
    fn open(&mut self, _name: &str) -> Result<(), TransportError> {
        match &self.reason {
            Some(reason) => Err(reason.clone()),
            None => Ok(()),
        }
    }

    fn close(&mut self) {}

    fn add_to_data_definition(
        &mut self,
        _definition_id: u32,
        _field: &Field,
    ) -> Result<(), TransportError> {
        Ok(())
    }

    fn request_data_on_sim_object_type(
        &mut self,
        _request_id: u32,
        _definition_id: u32,
        _radius_meters: u32,
        _object_type: ObjectType,
    ) -> Result<(), TransportError> {
        Ok(())
    }

    fn request_data_on_sim_object(
        &mut self,
        _request: ObjectRequest,
    ) -> Result<(), TransportError> {
        Ok(())
    }

    fn call_dispatch(&mut self) -> Result<Vec<SimEvent>, TransportError> {
        Ok(Vec::new())
    }

    fn clear_data_definition(&mut self, _definition_id: u32) -> Result<(), TransportError> {
        Ok(())
    }

    fn set_data_on_sim_object(
        &mut self,
        _definition_id: u32,
        _object_id: u32,
        _flags: u32,
        _value: f64,
    ) -> Result<(), TransportError> {
        Ok(())
    }

    fn map_client_event_to_sim_event(
        &mut self,
        _event_id: u32,
        _name: &str,
    ) -> Result<(), TransportError> {
        Ok(())
    }

    fn transmit_client_event(
        &mut self,
        _object_id: u32,
        _event_id: u32,
        _event_data: u32,
        _group_id: u32,
        _flags: u32,
    ) -> Result<(), TransportError> {
        Ok(())
    }

    fn call_comm_bus_event(
        &mut self,
        _event_name: &str,
        _broadcast: CommBusBroadcast,
        _data: &[u8],
    ) -> Result<(), TransportError> {
        Ok(())
    }

    fn map_client_data_name_to_id(
        &mut self,
        _name: &str,
        _client_data_id: u32,
    ) -> Result<(), TransportError> {
        Ok(())
    }

    fn add_to_client_data_definition(
        &mut self,
        _definition_id: u32,
        _offset: u32,
        _size_or_type: u32,
    ) -> Result<(), TransportError> {
        Ok(())
    }

    fn clear_client_data_definition(&mut self, _definition_id: u32) -> Result<(), TransportError> {
        Ok(())
    }

    fn request_client_data(&mut self, _request: ClientDataRequest) -> Result<(), TransportError> {
        Ok(())
    }

    fn add_client_event_to_notification_group(
        &mut self,
        _group_id: u32,
        _event_id: u32,
        _maskable: bool,
    ) -> Result<(), TransportError> {
        Ok(())
    }

    fn add_to_facility_definition(
        &mut self,
        _definition_id: u32,
        _field: &str,
    ) -> Result<(), TransportError> {
        Ok(())
    }

    fn request_facility_data(
        &mut self,
        _definition_id: u32,
        _request_id: u32,
        _icao: &str,
        _region: &str,
    ) -> Result<(), TransportError> {
        Ok(())
    }

    fn request_jetway_data(
        &mut self,
        _airport_icao: &str,
        _indexes: &[i32],
    ) -> Result<(), TransportError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        native_data_type, CommBusBroadcast, ObjectRequest, ObjectType, Period, SimConnectTransport,
        UnavailableTransport,
    };
    use crate::definition::{DataType, Field};

    #[test]
    fn maps_the_data_types_to_the_native_values() {
        assert_eq!(native_data_type(DataType::Int32), 1);
        assert_eq!(native_data_type(DataType::Int64), 2);
        assert_eq!(native_data_type(DataType::Float32), 3);
        assert_eq!(native_data_type(DataType::Float64), 4);
        assert_eq!(native_data_type(DataType::String256), 9);
    }

    #[test]
    fn maps_the_periods_and_the_object_types() {
        assert_eq!(Period::Second.native_value(), 4);
        assert_eq!(Period::Never.native_value(), 0);
        assert_eq!(ObjectType::User.native_value(), 0);
        assert_eq!(ObjectType::Aircraft.native_value(), 2);
    }

    #[test]
    fn accepts_every_call_of_an_unavailable_transport() {
        let mut transport = UnavailableTransport::default();
        assert!(transport.open("efbxConnector").is_ok());
        assert!(transport
            .add_to_data_definition(0, &Field::new("title", None, DataType::String256))
            .is_ok());
        assert!(transport
            .request_data_on_sim_object_type(0, 0, 0, ObjectType::User)
            .is_ok());
        assert!(transport
            .request_data_on_sim_object(ObjectRequest {
                request_id: 0,
                definition_id: 0,
                object_id: 0,
                period: Period::Second,
                flags: 0,
                origin: 0,
                interval: 0,
                limit: 0,
            })
            .is_ok());
        assert!(transport.call_dispatch().expect("no events").is_empty());
        transport.close();
    }

    #[test]
    fn maps_the_places_of_the_comm_bus_to_the_native_values() {
        // The original broadcasts the fuel of the iniBuilds A380 to every
        // place and the fuel of the iniBuilds A220 to the WASM gauges.
        assert_eq!(CommBusBroadcast::Default.native_value(), 11);
        assert_eq!(CommBusBroadcast::Wasm.native_value(), 2);
        assert_eq!(CommBusBroadcast::Js.native_value(), 1);
        assert_eq!(CommBusBroadcast::SimConnect.native_value(), 8);
    }
}
