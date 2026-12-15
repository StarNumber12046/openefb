//! The adapter that connects the transport with the lifecycle.
//!
//! The original connector owns one `SimConnect` session and drives it from
//! two loops: the connection loop and the poll loop. This module owns the
//! same state machine, but behind the transport trait, so that it can be
//! tested with a fake transport.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use crate::definition::{aircraft_status, DefinitionSet, ENGINE_COUNT};
use crate::jetway::JetwayData;
use crate::lifecycle::{Lifecycle, RecoveryReason};
use crate::telemetry::{decode_aircraft_status, map_sample, AircraftStatusSample, Telemetry};
use crate::transport::{
    ClientDataRequest, CommBusBroadcast, ObjectRequest, ObjectType, Period, SimConnectTransport,
    SimEvent, TransportError, CONNECTOR_NAME,
};

/// The id of the data definition of the aircraft status.
pub const AIRCRAFT_STATUS_DEFINITION: u32 = 0;

/// The id of the data definition of the fuel capacities.
pub const FUEL_CAPACITY_DEFINITION: u32 = 1;

/// The id of the data definition of the fuel levels.
pub const FUEL_FILL_DEFINITION: u32 = 2;

/// The id of the request of the aircraft status.
pub const AIRCRAFT_DATA_REQUEST: u32 = 0;

/// The id of the request of the fuel capacities.
pub const FUEL_CAPACITY_REQUEST: u32 = 1;

/// The id of the request of the fuel levels.
pub const FUEL_FILL_REQUEST: u32 = 2;

/// The flag of a data request.
pub const DATA_REQUEST_FLAG_DEFAULT: u32 = 0;

/// The id of the data definition that writes the level of one fuel tank.
///
/// The original replaces this definition before every write, so that it
/// always holds exactly one datum.
pub const FUEL_SET_SINGLE_TANK: u32 = 3;

/// The object id of the user aircraft.
pub const OBJECT_ID_USER: u32 = 0;

/// The flag of a data write.
pub const DATA_SET_FLAG_DEFAULT: u32 = 0;

/// The litres in one US gallon.
pub const LITRES_PER_GALLON: f64 = 3.78541;

/// The kilograms of Jet A in one litre.
pub const JET_A_DENSITY_KG_PER_LITRE: f64 = 0.8;

/// The SimConnect variable that holds the weight of a payload station.
///
/// The original writes the weight of the station with this variable and
/// the unit `kilograms`.
pub fn payload_station_weight_sim_var(index: i64) -> String {
    format!("PAYLOAD STATION WEIGHT:{index}")
}

/// The state of the adapter.
#[derive(Debug, Clone, Default)]
pub struct AdapterState {
    /// Whether the session is established.
    pub connected: bool,
    /// Whether the simulator is running.
    pub running: bool,
    /// The title of the loaded aircraft.
    pub title: String,
    /// The telemetry of the aircraft.
    pub telemetry: Telemetry,
    /// The number of failed connection attempts in a row.
    pub consecutive_failures: u32,
}

/// The adapter of the simulator.
///
/// The adapter owns the transport, the lifecycle and the published
/// telemetry. The server reads the telemetry through the shared state.
pub struct Adapter<T: SimConnectTransport> {
    transport: T,
    lifecycle: Arc<Lifecycle>,
    telemetry: Mutex<Telemetry>,
    state: Mutex<AdapterState>,
    definitions_ready: AtomicBool,
    /// The events of the aircraft profiles that the port mapped.
    profile_events: HashMap<u32, u32>,
    /// The next free event of the connector.
    next_profile_event: u32,
    /// The number of the reads of a local variable.
    next_local_variable_read: u32,
    /// The areas of client data that the port mapped.
    client_data_areas: HashMap<String, u32>,
    /// The definitions of the client data that the port installed.
    client_data_definitions: HashMap<u32, (u32, u32)>,
    /// The definitions of the facilities that the port installed.
    facility_definitions: HashMap<u32, bool>,
    /// The facilities of the airports that the port already read.
    ///
    /// The original keeps the parkings of an airport for ten minutes, because
    /// the simulator answers them slowly.
    facility_cache: HashMap<String, (std::time::Instant, Vec<FacilityItem>)>,
    /// The next id of a request of a facility.
    next_facility_request: u32,
    /// The events that the port added to a group of notification.
    notification_groups: HashMap<u32, u32>,
}

impl<T: SimConnectTransport> Adapter<T> {
    /// Builds an adapter around a transport.
    pub fn new(transport: T) -> Self {
        Self::with_lifecycle(transport, Arc::new(Lifecycle::new()))
    }

    /// Builds an adapter around a transport and an existing lifecycle.
    ///
    /// The server shares the lifecycle with its diagnostics routes, so that
    /// they report the same session as the connector.
    pub fn with_lifecycle(transport: T, lifecycle: Arc<Lifecycle>) -> Self {
        Self {
            transport,
            lifecycle,
            telemetry: Mutex::new(Telemetry::default()),
            state: Mutex::new(AdapterState {
                connected: false,
                running: false,
                title: "None".to_owned(),
                telemetry: Telemetry::default(),
                consecutive_failures: 0,
            }),
            definitions_ready: AtomicBool::new(false),
            profile_events: HashMap::new(),
            next_profile_event: FIRST_PROFILE_EVENT,
            next_local_variable_read: 0,
            client_data_areas: HashMap::new(),
            client_data_definitions: HashMap::new(),
            facility_definitions: HashMap::new(),
            facility_cache: HashMap::new(),
            next_facility_request: FIRST_FACILITY_REQUEST,
            notification_groups: HashMap::new(),
        }
    }

    /// The lifecycle of the adapter.
    pub fn lifecycle(&self) -> Arc<Lifecycle> {
        Arc::clone(&self.lifecycle)
    }

    /// The published telemetry.
    pub fn telemetry(&self) -> Telemetry {
        self.telemetry
            .lock()
            .map(|telemetry| telemetry.clone())
            .unwrap_or_default()
    }

    /// The state of the adapter.
    pub fn state(&self) -> AdapterState {
        self.state
            .lock()
            .map(|state| state.clone())
            .unwrap_or_default()
    }

    /// Opens a session and installs the data definitions.
    ///
    /// The original creates the session, registers its callbacks and builds
    /// the data definitions before it reports the session as connected.
    pub fn connect(&mut self) -> Result<(), TransportError> {
        self.transport.open(CONNECTOR_NAME)?;
        let session = self.lifecycle.on_connected();
        self.install_definitions()?;
        self.definitions_ready.store(true, Ordering::Release);
        // The original subscribes to the aircraft status once per second
        // when it builds the data definitions.
        self.request_aircraft_status()?;

        if let Ok(mut state) = self.state.lock() {
            state.connected = true;
            state.running = true;
            state.consecutive_failures = 0;
        }
        tracing::info!(session, "the SimConnect session was opened");
        Ok(())
    }

    /// Closes the session.
    pub fn disconnect(&mut self) {
        self.transport.close();
        self.definitions_ready.store(false, Ordering::Release);
        self.lifecycle.on_disconnected();
        // The original drops the parkings of the airports when the session
        // ends, because they belong to the session that read them.
        self.facility_cache.clear();
        if let Ok(mut state) = self.state.lock() {
            state.connected = false;
            state.running = false;
            state.title = "None".to_owned();
        }
        if let Ok(mut telemetry) = self.telemetry.lock() {
            telemetry.connected = false;
        }
    }

    /// Installs the data definitions of the connector.
    fn install_definitions(&mut self) -> Result<(), TransportError> {
        let definitions = [
            (AIRCRAFT_STATUS_DEFINITION, aircraft_status()),
            (
                FUEL_CAPACITY_DEFINITION,
                crate::definition::fuel_capacity_info(),
            ),
            (FUEL_FILL_DEFINITION, crate::definition::fuel_fill_level()),
        ];

        for (definition_id, definition) in definitions {
            self.add_definition(definition_id, &definition)?;
        }
        Ok(())
    }

    /// Adds one data definition to the session.
    fn add_definition(
        &mut self,
        definition_id: u32,
        definition: &DefinitionSet,
    ) -> Result<(), TransportError> {
        for field in &definition.fields {
            self.transport
                .add_to_data_definition(definition_id, field)?;
        }
        Ok(())
    }

    /// Asks for the data of the user aircraft.
    ///
    /// The original asks for the aircraft status once per second and for the
    /// fuel data on every poll.
    pub fn request_aircraft_status(&mut self) -> Result<(), TransportError> {
        self.transport.request_data_on_sim_object(ObjectRequest {
            request_id: AIRCRAFT_DATA_REQUEST,
            definition_id: AIRCRAFT_STATUS_DEFINITION,
            object_id: 0,
            period: Period::Second,
            flags: DATA_REQUEST_FLAG_DEFAULT,
            origin: 0,
            interval: 50,
            limit: 0,
        })
    }

    /// Asks for the fuel capacities of the user aircraft.
    pub fn request_fuel_capacity(&mut self) -> Result<(), TransportError> {
        self.transport.request_data_on_sim_object_type(
            FUEL_CAPACITY_REQUEST,
            FUEL_CAPACITY_DEFINITION,
            0,
            ObjectType::User,
        )
    }

    /// Asks for the fuel levels of the user aircraft.
    pub fn request_fuel_level(&mut self) -> Result<(), TransportError> {
        self.transport.request_data_on_sim_object_type(
            FUEL_FILL_REQUEST,
            FUEL_FILL_DEFINITION,
            0,
            ObjectType::User,
        )
    }

    /// Asks for one sample of the aircraft status.
    ///
    /// The original asks for the status of the user aircraft on every poll
    /// in addition to the subscription of once per second.
    pub fn request_aircraft_status_once(&mut self) -> Result<(), TransportError> {
        self.transport.request_data_on_sim_object_type(
            AIRCRAFT_DATA_REQUEST,
            AIRCRAFT_STATUS_DEFINITION,
            0,
            ObjectType::User,
        )
    }

    /// Processes the messages of the simulator.
    ///
    /// The original receives the messages in the poll loop and maps a
    /// sample of the aircraft status onto the published telemetry.
    pub fn poll(&mut self) -> Result<Vec<SimEvent>, TransportError> {
        let poll = self.lifecycle.begin_poll();
        let events = match self.transport.call_dispatch() {
            Ok(events) => events,
            Err(error) => {
                self.lifecycle.record_transport_failure();
                self.lifecycle.request_reconnect(
                    self.lifecycle.session_number(),
                    RecoveryReason::OperationTransportFailure,
                );
                return Err(error);
            }
        };
        tracing::trace!(poll, events = events.len(), "the SimConnect poll finished");

        let session = self.lifecycle.session_number();
        for event in &events {
            if let SimEvent::SimObjectData {
                define_id, data, ..
            } = event
            {
                if *define_id == AIRCRAFT_STATUS_DEFINITION {
                    let Some(sample) = decode_aircraft_status(data) else {
                        continue;
                    };
                    self.publish_sample(session, &sample);
                }
                if *define_id == FUEL_CAPACITY_DEFINITION {
                    let Some(tanks) = crate::telemetry::decode_fuel_tanks(data) else {
                        continue;
                    };
                    if let Ok(mut published) = self.telemetry.lock() {
                        published.fuel_tank_capacities_kg = tanks;
                    }
                }
                if *define_id == FUEL_FILL_DEFINITION {
                    let Some(tanks) = crate::telemetry::decode_fuel_tanks(data) else {
                        continue;
                    };
                    if let Ok(mut published) = self.telemetry.lock() {
                        published.fuel_tank_levels_kg = tanks;
                    }
                }
            }
            if let SimEvent::Quit = event {
                self.lifecycle
                    .request_reconnect(session, RecoveryReason::OperationTransportFailure);
            }
        }
        Ok(events)
    }

    /// Publishes a sample of the aircraft status.
    fn publish_sample(&mut self, session: u64, sample: &AircraftStatusSample) {
        let now = SystemTime::now();
        self.lifecycle
            .on_aircraft_callback(session, &sample.title, now);
        let telemetry = map_sample(sample, true);
        if let Ok(mut published) = self.telemetry.lock() {
            // The fuel data arrives in its own samples, so the status
            // publication keeps the tanks that the last fuel sample
            // reported.
            let capacities = published.fuel_tank_capacities_kg;
            let levels = published.fuel_tank_levels_kg;
            *published = telemetry.clone();
            published.fuel_tank_capacities_kg = capacities;
            published.fuel_tank_levels_kg = levels;
        }
        if let Ok(mut state) = self.state.lock() {
            state.title = sample.title.clone();
            state.telemetry = telemetry;
        }
    }

    /// The number of engines that the connector reads.
    pub fn engine_count(&self) -> usize {
        ENGINE_COUNT
    }

    /// Writes the quantity of one fuel tank.
    ///
    /// The original replaces the definition of the single tank, adds the
    /// datum of that tank and writes the value in gallons. The port does the
    /// same and converts the kilograms of the connector into the gallons of
    /// the simulator.
    pub fn set_fuel_tank_quantity(
        &mut self,
        sim_var: &str,
        quantity_kg: f64,
    ) -> Result<(), TransportError> {
        let gallons = quantity_kg / JET_A_DENSITY_KG_PER_LITRE / LITRES_PER_GALLON;
        self.transport.clear_data_definition(FUEL_SET_SINGLE_TANK)?;
        self.transport.add_to_data_definition(
            FUEL_SET_SINGLE_TANK,
            &crate::definition::Field::new(
                sim_var,
                Some("gallons"),
                crate::definition::DataType::Float64,
            ),
        )?;
        self.transport.set_data_on_sim_object(
            FUEL_SET_SINGLE_TANK,
            OBJECT_ID_USER,
            DATA_SET_FLAG_DEFAULT,
            gallons,
        )
    }

    /// Writes one value into the quantity of a payload station.
    ///
    /// The original writes the weight of a payload station in kilograms with
    /// the variable `PAYLOAD STATION WEIGHT:<index>`.
    pub fn set_payload_station_weight(
        &mut self,
        sim_var: &str,
        weight_kg: f64,
    ) -> Result<(), TransportError> {
        self.transport
            .clear_data_definition(PAYLOAD_SET_SINGLE_STATION)?;
        self.transport.add_to_data_definition(
            PAYLOAD_SET_SINGLE_STATION,
            &crate::definition::Field::new(
                sim_var,
                Some("kilograms"),
                crate::definition::DataType::Float64,
            ),
        )?;
        self.transport.set_data_on_sim_object(
            PAYLOAD_SET_SINGLE_STATION,
            OBJECT_ID_USER,
            DATA_SET_FLAG_DEFAULT,
            weight_kg,
        )
    }

    /// Writes a local variable of the simulator.
    ///
    /// The original writes the variables of the ground equipment with the
    /// name of the variable itself and the unit `number`.
    pub fn set_local_variable(&mut self, name: &str, value: f64) -> Result<(), TransportError> {
        self.transport.clear_data_definition(LOCAL_VARIABLE_SET)?;
        self.transport.add_to_data_definition(
            LOCAL_VARIABLE_SET,
            &crate::definition::Field::new(
                name,
                Some("number"),
                crate::definition::DataType::Float64,
            ),
        )?;
        self.transport.set_data_on_sim_object(
            LOCAL_VARIABLE_SET,
            OBJECT_ID_USER,
            DATA_SET_FLAG_DEFAULT,
            value,
        )
    }

    /// Reads a local variable of the simulator.
    ///
    /// The original asks the simulator for the value of a local variable and
    /// waits two seconds for the answer. It reads the register of the fuel of
    /// the electronic flight bag of the TFDi MD-11 this way, before it writes
    /// the fuel into the tanks of the aircraft.
    pub fn read_local_variable(&mut self, name: &str) -> Result<f64, TransportError> {
        self.transport.clear_data_definition(LOCAL_VARIABLE_READ)?;
        self.transport.add_to_data_definition(
            LOCAL_VARIABLE_READ,
            &crate::definition::Field::new(
                name,
                Some("number"),
                crate::definition::DataType::Float64,
            ),
        )?;
        self.next_local_variable_read = self.next_local_variable_read.wrapping_add(1);
        let request_id = LOCAL_VARIABLE_READ_REQUEST.wrapping_add(self.next_local_variable_read);
        self.transport.request_data_on_sim_object_type(
            request_id,
            LOCAL_VARIABLE_READ,
            0,
            ObjectType::User,
        )?;

        let deadline = std::time::Instant::now() + LOCAL_VARIABLE_READ_TIMEOUT;
        while std::time::Instant::now() < deadline {
            let events = self.poll()?;
            for event in &events {
                if let SimEvent::SimObjectData {
                    define_id, data, ..
                } = event
                {
                    if *define_id != LOCAL_VARIABLE_READ {
                        continue;
                    }
                    if let Some(value) = decode_float64(data) {
                        return Ok(value);
                    }
                }
            }
            std::thread::sleep(LOCAL_VARIABLE_READ_INTERVAL);
        }
        Err(TransportError::Timeout {
            operation: "SimConnect_RequestDataOnSimObjectType",
        })
    }

    /// Writes the goal of an interactive point of the aircraft.
    ///
    /// The original writes the variable `INTERACTIVE POINT GOAL:<index>` to
    /// move the doors of the native aircraft of Microsoft Flight
    /// Simulator.
    pub fn set_interactive_point_goal(
        &mut self,
        point_index: i64,
        open: bool,
    ) -> Result<(), TransportError> {
        let variable = format!("INTERACTIVE POINT GOAL:{point_index}");
        self.transport
            .clear_data_definition(INTERACTIVE_POINT_GOAL_SET)?;
        self.transport.add_to_data_definition(
            INTERACTIVE_POINT_GOAL_SET,
            &crate::definition::Field::new(
                &variable,
                Some("number"),
                crate::definition::DataType::Float64,
            ),
        )?;
        self.transport.set_data_on_sim_object(
            INTERACTIVE_POINT_GOAL_SET,
            OBJECT_ID_USER,
            DATA_SET_FLAG_DEFAULT,
            if open { 1.0 } else { 0.0 },
        )
    }

    /// Maps an event of the connector to an event of the simulator.
    ///
    /// The original maps the event of the profile of an aircraft to the
    /// name `#<number>` and keeps the mapping for the session.
    pub fn map_client_event_to_sim_event(
        &mut self,
        event_id: u32,
        name: &str,
    ) -> Result<(), TransportError> {
        self.transport.map_client_event_to_sim_event(event_id, name)
    }

    /// Maps the event of a profile of an aircraft to an event of the
    /// simulator.
    ///
    /// The original keeps the mapping of every event of the profile for
    /// the session and hands out the next free event of the connector.
    pub fn map_profile_event(&mut self, event_id: u32) -> Result<u32, TransportError> {
        if let Some(mapped) = self.profile_events.get(&event_id) {
            return Ok(*mapped);
        }
        let mapped = self.next_profile_event;
        self.transport
            .map_client_event_to_sim_event(mapped, &format!("#{event_id}"))?;
        self.next_profile_event = self.next_profile_event.wrapping_add(1);
        self.profile_events.insert(event_id, mapped);
        Ok(mapped)
    }

    /// Sends an event of the connector to the simulator.
    pub fn transmit_client_event(
        &mut self,
        object_id: u32,
        event_id: u32,
        event_data: u32,
        group_id: u32,
        flags: u32,
    ) -> Result<(), TransportError> {
        self.transport
            .transmit_client_event(object_id, event_id, event_data, group_id, flags)
    }

    /// Sends an event into the CommBus of the simulator.
    ///
    /// The original writes the fuel of the iniBuilds A380 and the fuel of the
    /// iniBuilds A220 into the CommBus of the simulator. The managed wrapper
    /// of SimConnect hands the payload of the event over as a pointer and as
    /// its size in bytes.
    pub fn call_comm_bus_event(
        &mut self,
        event_name: &str,
        broadcast: CommBusBroadcast,
        data: &[u8],
    ) -> Result<(), TransportError> {
        self.transport
            .call_comm_bus_event(event_name, broadcast, data)
    }

    /// Maps an area of client data of the simulator.
    ///
    /// The original maps the screen of the CDU of the PMDG aircraft and the
    /// data of its electronic flight bag before it asks for them.
    pub fn map_client_data_name_to_id(
        &mut self,
        name: &str,
        client_data_id: u32,
    ) -> Result<(), TransportError> {
        if self.client_data_areas.contains_key(name) {
            return Ok(());
        }
        self.transport
            .map_client_data_name_to_id(name, client_data_id)?;
        self.client_data_areas
            .insert(name.to_owned(), client_data_id);
        Ok(())
    }

    /// Installs the definition of an area of client data.
    ///
    /// The original holds the whole screen of the CDU of the PMDG aircraft in
    /// one datum, so the definition only carries the offset and the size of
    /// that datum.
    pub fn add_to_client_data_definition(
        &mut self,
        definition_id: u32,
        offset: u32,
        size_or_type: u32,
    ) -> Result<(), TransportError> {
        if self.client_data_definitions.contains_key(&definition_id) {
            return Ok(());
        }
        self.transport
            .add_to_client_data_definition(definition_id, offset, size_or_type)?;
        self.client_data_definitions
            .insert(definition_id, (offset, size_or_type));
        Ok(())
    }

    /// Removes a definition of the client data from the session.
    pub fn clear_client_data_definition(
        &mut self,
        definition_id: u32,
    ) -> Result<(), TransportError> {
        self.client_data_definitions.remove(&definition_id);
        self.transport.clear_client_data_definition(definition_id)
    }

    /// Installs the definition of a facility.
    ///
    /// The original installs the definition of the airport and of its taxi
    /// parkings once per session of the simulator.
    pub fn add_to_facility_definition(
        &mut self,
        definition_id: u32,
        field: &str,
    ) -> Result<(), TransportError> {
        if self.facility_definitions.contains_key(&definition_id) {
            return Ok(());
        }
        self.transport
            .add_to_facility_definition(definition_id, field)?;
        self.facility_definitions.insert(definition_id, true);
        Ok(())
    }

    /// Asks for the data of an area of client data.
    pub fn request_client_data(
        &mut self,
        request: ClientDataRequest,
    ) -> Result<(), TransportError> {
        self.transport.request_client_data(request)
    }

    /// Adds an event of the connector to a group of notification.
    ///
    /// The original adds the keys of the CDU of the PMDG aircraft to the group
    /// of the events of the aircraft, so that the simulator reports them.
    pub fn add_client_event_to_notification_group(
        &mut self,
        group_id: u32,
        event_id: u32,
        maskable: bool,
    ) -> Result<(), TransportError> {
        if self.notification_groups.get(&event_id) == Some(&group_id) {
            return Ok(());
        }
        self.transport
            .add_client_event_to_notification_group(group_id, event_id, maskable)?;
        self.notification_groups.insert(event_id, group_id);
        Ok(())
    }

    /// Reads the data of an area of client data.
    ///
    /// The original asks the simulator for the screen of the CDU of the PMDG
    /// aircraft and waits two seconds for the answer.
    pub fn read_client_data(
        &mut self,
        request: ClientDataRequest,
        definition_id: u32,
        timeout: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        self.transport.request_client_data(request)?;

        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            let events = self.poll()?;
            for event in &events {
                if let SimEvent::ClientData {
                    request_id,
                    define_id,
                    data,
                } = event
                {
                    if *request_id != request.request_id || *define_id != definition_id {
                        continue;
                    }
                    return Ok(data.clone());
                }
            }
            std::thread::sleep(CLIENT_DATA_READ_INTERVAL);
        }
        Err(TransportError::Timeout {
            operation: "SimConnect_RequestClientData",
        })
    }

    /// Reads the items of a facility of the simulator.
    ///
    /// The original asks the simulator for the airport and for the taxi
    /// parkings of that airport and waits three seconds for the answer.
    pub fn read_facility_data(
        &mut self,
        definition_id: u32,
        request_id: u32,
        icao: &str,
        region: &str,
        timeout: Duration,
    ) -> Result<Vec<FacilityItem>, TransportError> {
        self.transport
            .request_facility_data(definition_id, request_id, icao, region)?;

        let deadline = std::time::Instant::now() + timeout;
        let mut items = Vec::new();
        while std::time::Instant::now() < deadline {
            let events = self.poll()?;
            for event in &events {
                match event {
                    SimEvent::FacilityData {
                        request_id: answered,
                        facility_type,
                        item_index,
                        data,
                        ..
                    } => {
                        if *answered != request_id {
                            continue;
                        }
                        items.push(FacilityItem {
                            facility_type: *facility_type,
                            item_index: *item_index,
                            data: data.clone(),
                        });
                    }
                    SimEvent::FacilityDataEnd {
                        request_id: answered,
                    } if *answered == request_id => {
                        return Ok(items);
                    }
                    _ => {}
                }
            }
            std::thread::sleep(FACILITY_READ_INTERVAL);
        }
        Err(TransportError::Timeout {
            operation: "SimConnect_RequestFacilityData",
        })
    }

    /// Reads the facilities of an airport and keeps them for a while.
    ///
    /// The original keeps the parkings of an airport for ten minutes, because
    /// the simulator answers them slowly and the aircraft stands at the same
    /// stand for a long time.
    pub fn read_airport_facility(
        &mut self,
        definition_id: u32,
        icao: &str,
        region: &str,
        timeout: Duration,
    ) -> Result<Vec<FacilityItem>, TransportError> {
        let key = icao.trim().to_uppercase();
        if let Some((read_at, items)) = self.facility_cache.get(&key) {
            if read_at.elapsed() <= FACILITY_CACHE_LIFETIME {
                return Ok(items.clone());
            }
        }

        // The original counts the requests of the facilities up, so that every
        // request has its own id.
        self.next_facility_request = self.next_facility_request.wrapping_add(1);
        let request_id = self.next_facility_request;
        let items = self.read_facility_data(definition_id, request_id, &key, region, timeout)?;
        self.facility_cache
            .insert(key, (std::time::Instant::now(), items.clone()));
        Ok(items)
    }

    /// Reads the state of the jetways of an airport.
    ///
    /// The original asks the simulator for every jetway of the airport and
    /// keeps the jetways of the stands that the caller names. It waits three
    /// seconds for the answer.
    pub fn read_jetway_data(
        &mut self,
        airport_icao: &str,
        parking_indices: &[i32],
        timeout: Duration,
    ) -> Result<Vec<JetwayData>, TransportError> {
        // The original asks the simulator for every jetway of the airport and
        // picks the jetway of the stand out of the answer itself.
        self.transport.request_jetway_data(airport_icao, &[])?;

        let deadline = std::time::Instant::now() + timeout;
        let mut jetways = Vec::new();
        while std::time::Instant::now() < deadline {
            let events = self.poll()?;
            for event in &events {
                let SimEvent::JetwayData {
                    array_size,
                    entry_number,
                    out_of,
                    data,
                    ..
                } = event
                else {
                    continue;
                };
                jetways.extend(crate::jetway::decode_jetway_data(data));
                // The answer of the simulator arrives in more than one piece
                // when the airport has many jetways. The last piece names the
                // number of the jetways of the answer in total.
                if *out_of == 0 || *entry_number + *array_size >= *out_of {
                    // The original keeps the jetways of the stands that the
                    // caller names and drops the jetways of the other
                    // stands.
                    if parking_indices.is_empty() {
                        return Ok(jetways);
                    }
                    return Ok(jetways
                        .into_iter()
                        .filter(|jetway| parking_indices.contains(&jetway.parking_index))
                        .collect());
                }
            }
            std::thread::sleep(FACILITY_READ_INTERVAL);
        }
        Err(TransportError::Timeout {
            operation: "SimConnect_RequestJetwayData",
        })
    }
}

/// One item of a facility of the simulator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FacilityItem {
    /// The kind of the facility.
    pub facility_type: u32,
    /// The index of the item in its list.
    pub item_index: u32,
    /// The raw bytes of the item.
    pub data: Vec<u8>,
}

/// The first event that the port maps for an aircraft profile.
///
/// The original starts its own events at this number.
pub const FIRST_PROFILE_EVENT: u32 = 1_912_602_624;

/// The id of the data definition that writes one local variable.
///
/// The original replaces this definition before every write, so that it
/// always holds exactly one datum.
pub const LOCAL_VARIABLE_SET: u32 = 5;

/// The id of the data definition that writes the goal of an interactive
/// point.
pub const INTERACTIVE_POINT_GOAL_SET: u32 = 6;

/// The id of the data definition that writes the weight of one payload
/// station.
///
/// The original replaces this definition before every write, so that it
/// always holds exactly one datum.
pub const PAYLOAD_SET_SINGLE_STATION: u32 = 4;

/// The id of the data definition that reads one local variable.
///
/// The original replaces the definition before every read, so that it always
/// holds exactly one datum.
pub const LOCAL_VARIABLE_READ: u32 = 7;

/// The first request that asks for the value of a local variable.
///
/// The original counts its requests of the electronic flight bag of the
/// TFDi MD-11 with its own counter.
pub const LOCAL_VARIABLE_READ_REQUEST: u32 = 100;

/// The time that the original waits for the answer of the simulator.
pub const LOCAL_VARIABLE_READ_TIMEOUT: Duration = Duration::from_secs(2);

/// The delay between two attempts to read the answer of the simulator.
pub const LOCAL_VARIABLE_READ_INTERVAL: Duration = Duration::from_millis(20);

/// The timeout of a read of the data of an area of client data.
///
/// The original waits two seconds for the screen of the CDU of the PMDG
/// aircraft.
pub const CLIENT_DATA_READ_TIMEOUT: Duration = Duration::from_secs(2);

/// The delay between two attempts to read the data of an area of client data.
pub const CLIENT_DATA_READ_INTERVAL: Duration = Duration::from_millis(25);

/// The timeout of a read of a facility of the simulator.
///
/// The original waits three seconds for the parkings of the airport.
pub const FACILITY_READ_TIMEOUT: Duration = Duration::from_secs(3);

/// The delay between two attempts to read a facility of the simulator.
pub const FACILITY_READ_INTERVAL: Duration = Duration::from_millis(25);

/// The time that the port keeps the parkings of an airport.
///
/// The original names this time `AirportParkingFacilityCacheLifetime`.
pub const FACILITY_CACHE_LIFETIME: Duration = Duration::from_secs(600);

/// The first id of a request of a facility.
///
/// The original names this id `AirportParkingFacilityRequests.First` and
/// counts its requests up from it.
pub const FIRST_FACILITY_REQUEST: u32 = 1_162_887_696;

/// The delay before the next poll of a connected session.
pub const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Reads the number of a sample of one datum.
///
/// The original registers a structure with one number for the registers of
/// the electronic flight bag of the TFDi MD-11.
fn decode_float64(data: &[u8]) -> Option<f64> {
    let bytes: [u8; 8] = data.get(..8)?.try_into().ok()?;
    Some(f64::from_le_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::{
        Adapter, AIRCRAFT_DATA_REQUEST, AIRCRAFT_STATUS_DEFINITION, FUEL_CAPACITY_DEFINITION,
        FUEL_CAPACITY_REQUEST, FUEL_FILL_DEFINITION, FUEL_FILL_REQUEST, LOCAL_VARIABLE_READ,
        LOCAL_VARIABLE_READ_REQUEST,
    };
    use crate::definition::{aircraft_status, DataType};
    use crate::transport::{
        ClientDataPeriod, ClientDataRequest, ClientDataRequestFlag, CommBusBroadcast,
        ObjectRequest, ObjectType, SimConnectTransport, SimEvent, TransportError,
    };
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeTransport {
        opened: RefCell<Vec<String>>,
        closed: RefCell<usize>,
        definitions: RefCell<Vec<(u32, String)>>,
        requests: RefCell<Vec<(u32, u32)>>,
        events: RefCell<Vec<Vec<SimEvent>>>,
        comm_bus: RefCell<Vec<(String, CommBusBroadcast, Vec<u8>)>>,
        client_data: RefCell<Vec<(String, u32)>>,
        client_data_definitions: RefCell<Vec<(u32, u32, u32)>>,
        cleared_client_data: RefCell<Vec<u32>>,
        client_data_requests: RefCell<Vec<ClientDataRequest>>,
        notification_groups: RefCell<Vec<(u32, u32, bool)>>,
        facility_definitions: RefCell<Vec<(u32, String)>>,
        facility_requests: RefCell<Vec<(u32, u32, String, String)>>,
        jetway_requests: RefCell<Vec<(String, Vec<i32>)>>,
        fail_open: bool,
    }

    impl SimConnectTransport for FakeTransport {
        fn open(&mut self, name: &str) -> Result<(), TransportError> {
            if self.fail_open {
                return Err(TransportError::Closed);
            }
            self.opened.borrow_mut().push(name.to_owned());
            Ok(())
        }

        fn close(&mut self) {
            *self.closed.borrow_mut() += 1;
        }

        fn add_to_data_definition(
            &mut self,
            definition_id: u32,
            field: &crate::definition::Field,
        ) -> Result<(), TransportError> {
            self.definitions
                .borrow_mut()
                .push((definition_id, field.name.clone()));
            Ok(())
        }

        fn request_data_on_sim_object_type(
            &mut self,
            request_id: u32,
            definition_id: u32,
            _radius_meters: u32,
            _object_type: ObjectType,
        ) -> Result<(), TransportError> {
            self.requests.borrow_mut().push((request_id, definition_id));
            Ok(())
        }

        fn request_data_on_sim_object(
            &mut self,
            request: ObjectRequest,
        ) -> Result<(), TransportError> {
            self.requests
                .borrow_mut()
                .push((request.request_id, request.definition_id));
            Ok(())
        }

        fn call_dispatch(&mut self) -> Result<Vec<SimEvent>, TransportError> {
            let mut queue = self.events.borrow_mut();
            if queue.is_empty() {
                return Ok(Vec::new());
            }
            Ok(queue.remove(0))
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
            event_name: &str,
            broadcast: CommBusBroadcast,
            data: &[u8],
        ) -> Result<(), TransportError> {
            self.comm_bus
                .borrow_mut()
                .push((event_name.to_owned(), broadcast, data.to_vec()));
            Ok(())
        }

        fn map_client_data_name_to_id(
            &mut self,
            name: &str,
            client_data_id: u32,
        ) -> Result<(), TransportError> {
            self.client_data
                .borrow_mut()
                .push((name.to_owned(), client_data_id));
            Ok(())
        }

        fn add_to_client_data_definition(
            &mut self,
            definition_id: u32,
            offset: u32,
            size_or_type: u32,
        ) -> Result<(), TransportError> {
            self.client_data_definitions
                .borrow_mut()
                .push((definition_id, offset, size_or_type));
            Ok(())
        }

        fn clear_client_data_definition(
            &mut self,
            definition_id: u32,
        ) -> Result<(), TransportError> {
            self.cleared_client_data.borrow_mut().push(definition_id);
            Ok(())
        }

        fn request_client_data(
            &mut self,
            request: ClientDataRequest,
        ) -> Result<(), TransportError> {
            self.client_data_requests.borrow_mut().push(request);
            Ok(())
        }

        fn add_client_event_to_notification_group(
            &mut self,
            group_id: u32,
            event_id: u32,
            maskable: bool,
        ) -> Result<(), TransportError> {
            self.notification_groups
                .borrow_mut()
                .push((group_id, event_id, maskable));
            Ok(())
        }

        fn add_to_facility_definition(
            &mut self,
            definition_id: u32,
            field: &str,
        ) -> Result<(), TransportError> {
            self.facility_definitions
                .borrow_mut()
                .push((definition_id, field.to_owned()));
            Ok(())
        }

        fn request_facility_data(
            &mut self,
            definition_id: u32,
            request_id: u32,
            icao: &str,
            region: &str,
        ) -> Result<(), TransportError> {
            self.facility_requests.borrow_mut().push((
                definition_id,
                request_id,
                icao.to_owned(),
                region.to_owned(),
            ));
            Ok(())
        }

        fn request_jetway_data(
            &mut self,
            airport_icao: &str,
            indexes: &[i32],
        ) -> Result<(), TransportError> {
            self.jetway_requests
                .borrow_mut()
                .push((airport_icao.to_owned(), indexes.to_vec()));
            Ok(())
        }
    }

    fn sample_bytes(title: &str) -> Vec<u8> {
        let definition = aircraft_status();
        let mut bytes = vec![0_u8; definition.sample_size()];
        bytes[..title.len()].copy_from_slice(title.as_bytes());
        bytes
    }

    #[test]
    fn opens_a_session_and_installs_the_definitions() {
        let transport = FakeTransport::default();
        let mut adapter = Adapter::new(transport);
        adapter.connect().expect("a session");

        assert_eq!(adapter.lifecycle().session_number(), 1);
        assert!(adapter.state().connected);
        assert!(adapter.state().running);
    }

    #[test]
    fn installs_the_definition_of_the_aircraft_status_in_order() {
        let transport = FakeTransport::default();
        let mut adapter = Adapter::new(transport);
        adapter.connect().expect("a session");

        let definitions = adapter.transport_definitions();
        assert_eq!(definitions[0].0, AIRCRAFT_STATUS_DEFINITION);
        assert_eq!(definitions[0].1, "title");
        assert_eq!(definitions[1].1, "Plane Latitude");
    }

    #[test]
    fn asks_for_the_data_of_the_user_aircraft() {
        let transport = FakeTransport::default();
        let mut adapter = Adapter::new(transport);
        adapter.connect().expect("a session");
        adapter.request_aircraft_status().expect("a request");
        adapter.request_fuel_capacity().expect("a request");
        adapter.request_fuel_level().expect("a request");

        let requests = adapter.transport_requests();
        assert!(requests.contains(&(AIRCRAFT_DATA_REQUEST, AIRCRAFT_STATUS_DEFINITION)));
        assert!(requests.contains(&(FUEL_CAPACITY_REQUEST, FUEL_CAPACITY_DEFINITION)));
        assert!(requests.contains(&(FUEL_FILL_REQUEST, FUEL_FILL_DEFINITION)));
    }

    #[test]
    fn publishes_the_telemetry_of_a_sample() {
        let transport = FakeTransport {
            events: RefCell::new(vec![vec![SimEvent::SimObjectData {
                request_id: AIRCRAFT_DATA_REQUEST,
                object_id: 1,
                define_id: AIRCRAFT_STATUS_DEFINITION,
                data: sample_bytes("PMDG 737"),
            }]]),
            ..FakeTransport::default()
        };
        let mut adapter = Adapter::new(transport);
        adapter.connect().expect("a session");
        adapter.poll().expect("a poll");

        let telemetry = adapter.telemetry();
        assert_eq!(telemetry.title, "PMDG 737");
        assert!(telemetry.connected);
        assert_eq!(adapter.state().title, "PMDG 737");
        assert_eq!(
            adapter.lifecycle().operation_ready_session(),
            Some(adapter.lifecycle().session_number())
        );
    }

    #[test]
    fn ignores_a_sample_of_another_definition() {
        let transport = FakeTransport {
            events: RefCell::new(vec![vec![SimEvent::SimObjectData {
                request_id: FUEL_FILL_REQUEST,
                object_id: 1,
                define_id: FUEL_FILL_DEFINITION,
                data: sample_bytes("PMDG 737"),
            }]]),
            ..FakeTransport::default()
        };
        let mut adapter = Adapter::new(transport);
        adapter.connect().expect("a session");
        adapter.poll().expect("a poll");
        assert_eq!(adapter.telemetry().title, "None");
    }

    #[test]
    fn reads_the_value_of_a_local_variable() {
        let transport = FakeTransport {
            events: RefCell::new(vec![vec![SimEvent::SimObjectData {
                request_id: LOCAL_VARIABLE_READ_REQUEST + 1,
                object_id: 0,
                define_id: LOCAL_VARIABLE_READ,
                data: 1_234.5_f64.to_le_bytes().to_vec(),
            }]]),
            ..FakeTransport::default()
        };
        let mut adapter = Adapter::new(transport);
        adapter.connect().expect("a session");

        let value = adapter
            .read_local_variable("L:MD11_EFB_PAYLOAD_FUEL")
            .expect("the value of the variable");
        assert_eq!(value, 1_234.5);

        let definitions = adapter.transport_definitions();
        assert!(definitions.contains(&(LOCAL_VARIABLE_READ, "L:MD11_EFB_PAYLOAD_FUEL".to_owned())));
        let requests = adapter.transport_requests();
        assert!(requests.contains(&(LOCAL_VARIABLE_READ_REQUEST + 1, LOCAL_VARIABLE_READ)));
    }

    #[test]
    fn reads_the_data_of_an_area_of_client_data() {
        let transport = FakeTransport {
            events: RefCell::new(vec![vec![SimEvent::ClientData {
                request_id: 42,
                define_id: 1313289017,
                data: vec![1, 2, 3],
            }]]),
            ..FakeTransport::default()
        };
        let mut adapter = Adapter::new(transport);
        adapter.connect().expect("a session");

        adapter
            .map_client_data_name_to_id("PMDG_NG3_CDU_1", 1313289014)
            .expect("the area of the client data");
        adapter
            .add_to_client_data_definition(1313289017, 0, 1009)
            .expect("the definition of the client data");

        let data = adapter
            .read_client_data(
                ClientDataRequest {
                    request_id: 42,
                    client_data_id: 1313289014,
                    definition_id: 1313289017,
                    period: ClientDataPeriod::Once,
                    flags: ClientDataRequestFlag::Default,
                    origin: 0,
                    interval: 0,
                    limit: 0,
                },
                1313289017,
                std::time::Duration::from_secs(1),
            )
            .expect("the data of the client data");
        assert_eq!(data, vec![1, 2, 3]);
    }

    #[test]
    fn reads_the_facilities_of_an_airport() {
        let transport = FakeTransport {
            events: RefCell::new(vec![vec![
                SimEvent::FacilityData {
                    request_id: 1162887696,
                    unique_request_id: 1,
                    parent_unique_request_id: 2,
                    facility_type: 0,
                    is_list_item: 0,
                    item_index: 0,
                    list_size: 1,
                    data: vec![1, 2, 3],
                },
                SimEvent::FacilityData {
                    request_id: 1162887696,
                    unique_request_id: 3,
                    parent_unique_request_id: 2,
                    facility_type: 15,
                    is_list_item: 1,
                    item_index: 7,
                    list_size: 40,
                    data: vec![4, 5, 6],
                },
                SimEvent::FacilityDataEnd {
                    request_id: 1162887696,
                },
            ]]),
            ..FakeTransport::default()
        };
        let mut adapter = Adapter::new(transport);
        adapter.connect().expect("a session");

        let items = adapter
            .read_facility_data(
                1162887681,
                1162887696,
                "EGLL",
                "",
                std::time::Duration::from_secs(1),
            )
            .expect("the facilities of the airport");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].facility_type, 0);
        assert_eq!(items[0].data, vec![1, 2, 3]);
        assert_eq!(items[1].facility_type, 15);
        assert_eq!(items[1].item_index, 7);
        assert_eq!(items[1].data, vec![4, 5, 6]);
    }

    #[test]
    fn reads_the_jetways_of_an_airport() {
        let mut jetway = vec![0_u8; crate::jetway::JETWAY_DATA_SIZE];
        jetway[..5].copy_from_slice(b"EGLL\0");
        jetway[8..12].copy_from_slice(&12_i32.to_le_bytes());
        let transport = FakeTransport {
            events: RefCell::new(vec![vec![SimEvent::JetwayData {
                request_id: 1,
                array_size: 1,
                entry_number: 0,
                out_of: 1,
                data: jetway,
            }]]),
            ..FakeTransport::default()
        };
        let mut adapter = Adapter::new(transport);
        adapter.connect().expect("a session");

        let jetways = adapter
            .read_jetway_data("EGLL", &[], std::time::Duration::from_secs(1))
            .expect("the jetways of the airport");
        assert_eq!(jetways.len(), 1);
        assert_eq!(jetways[0].airport_icao, "EGLL");
        assert_eq!(jetways[0].parking_index, 12);
    }

    #[test]
    fn keeps_the_jetways_of_the_named_stands() {
        let mut first = vec![0_u8; crate::jetway::JETWAY_DATA_SIZE];
        first[..5].copy_from_slice(b"EGLL\0");
        first[8..12].copy_from_slice(&12_i32.to_le_bytes());
        let mut second = vec![0_u8; crate::jetway::JETWAY_DATA_SIZE];
        second[..5].copy_from_slice(b"EGLL\0");
        second[8..12].copy_from_slice(&13_i32.to_le_bytes());
        let mut data = first;
        data.extend_from_slice(&second);
        let transport = FakeTransport {
            events: RefCell::new(vec![vec![SimEvent::JetwayData {
                request_id: 1,
                array_size: 2,
                entry_number: 0,
                out_of: 2,
                data,
            }]]),
            ..FakeTransport::default()
        };
        let mut adapter = Adapter::new(transport);
        adapter.connect().expect("a session");

        let jetways = adapter
            .read_jetway_data("EGLL", &[13], std::time::Duration::from_secs(1))
            .expect("the jetways of the airport");
        assert_eq!(jetways.len(), 1);
        assert_eq!(jetways[0].parking_index, 13);
    }

    #[test]
    fn closes_the_session() {
        let transport = FakeTransport::default();
        let mut adapter = Adapter::new(transport);
        adapter.connect().expect("a session");
        adapter.disconnect();
        assert!(!adapter.state().connected);
        assert!(!adapter.state().running);
        assert_eq!(adapter.telemetry().title, "None");
    }

    #[test]
    fn keeps_the_data_type_of_the_definitions() {
        assert_eq!(aircraft_status().fields[0].data_type, DataType::String256);
    }

    #[test]
    fn reports_a_failed_connection() {
        let transport = FakeTransport {
            fail_open: true,
            ..FakeTransport::default()
        };
        let mut adapter = Adapter::new(transport);
        assert!(adapter.connect().is_err());
        assert_eq!(adapter.lifecycle().session_number(), 0);
    }

    #[test]
    fn sends_an_event_into_the_comm_bus_of_the_simulator() {
        let transport = FakeTransport::default();
        let mut adapter = Adapter::new(transport);
        adapter
            .call_comm_bus_event(
                "RefuelEvent",
                CommBusBroadcast::Default,
                b"{\"EventName\":0}",
            )
            .expect("the event of the CommBus");
        let events = adapter.transport_comm_bus();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "RefuelEvent");
        assert_eq!(events[0].1, CommBusBroadcast::Default);
        assert_eq!(events[0].2, b"{\"EventName\":0}");
    }

    // The helper keeps the borrow checker happy in the tests above.
    impl Adapter<FakeTransport> {
        fn transport_definitions(&self) -> Vec<(u32, String)> {
            self.transport.definitions.borrow().clone()
        }

        fn transport_requests(&self) -> Vec<(u32, u32)> {
            self.transport.requests.borrow().clone()
        }

        fn transport_comm_bus(&self) -> Vec<(String, CommBusBroadcast, Vec<u8>)> {
            self.transport.comm_bus.borrow().clone()
        }
    }
}
