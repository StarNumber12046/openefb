//! The Windows transport that binds the native `SimConnect.dll`.
//!
//! The original connector uses the managed wrapper of SimConnect. The
//! wrapper sits on top of the native library, which exposes a plain C API
//! that this module binds directly:
//!
//! ```c
//! HRESULT SimConnect_Open(void **phSimConnect, const char *szName,
//!                          HWND hWnd, DWORD UserEventWin32,
//!                          HANDLE hEventHandle, DWORD ConfigIndex);
//! HRESULT SimConnect_AddToDataDefinition(HANDLE hSimConnect, DWORD DefinitionID,
//!                                       const char *szDataDef, const char *szUnits,
//!                                       SIMCONNECT_DATATYPE DatumType,
//!                                       float fEpsilon, DWORD DatumID);
//! HRESULT SimConnect_RequestDataOnSimObjectType(HANDLE hSimConnect, DWORD RequestID,
//!                                               DWORD DefinitionID, DWORD dwRadiusMeters,
//!                                               SIMCONNECT_SIMOBJECT_TYPE type);
//! HRESULT SimConnect_CallDispatch(HANDLE hSimConnect,
//!                                 void (*pfnCallDispatch)(SIMCONNECT_RECV *, DWORD, void *),
//!                                 void *pContext);
//! HRESULT SimConnect_CallCommBusEvent(HANDLE hSimConnect, const char * EventName,
//!                                     SIMCONNECT_COMM_BUS_BROADCAST_TO BroadcastTo,
//!                                     DWORD BufferSize, const char * Data);
//! HRESULT SimConnect_Close(HANDLE hSimConnect);
//! ```
//!
//! The port passes the same values as the original: no window, no event
//! handle, the local configuration and the name `efbxConnector`.

use std::ffi::{c_char, c_void, CString};
use std::path::{Path, PathBuf};
use std::ptr;

#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;

use crate::definition::Field;
use crate::transport::{
    native_data_type, ClientDataRequest, CommBusBroadcast, ObjectRequest, ObjectType,
    SimConnectTransport, SimEvent, TransportError, CONFIG_INDEX_LOCAL, CONNECTOR_NAME,
};

/// The value of the native `SIMCONNECT_UNUSED` constant.
pub const SIMCONNECT_UNUSED: u32 = u32::MAX;

/// The size of the header that every received packet starts with.
const RECV_HEADER_SIZE: usize = 12;

/// The size of the header of a data sample.
const RECV_DATA_HEADER_SIZE: usize = 40;

/// The id of the exception packet.
const RECV_ID_EXCEPTION: u32 = 1;

/// The id of the open packet.
const RECV_ID_OPEN: u32 = 2;

/// The id of the quit packet.
const RECV_ID_QUIT: u32 = 3;

/// The id of the data packet.
const RECV_ID_SIMOBJECT_DATA: u32 = 8;

/// The id of the data packet of a definition with a type.
const RECV_ID_SIMOBJECT_DATA_BYTYPE: u32 = 9;

/// The id of the packet of the client data.
///
/// The managed wrapper of SimConnect names the packet of the client data
/// `SIMCONNECT_RECV_CLIENT_DATA` and gives it the id sixteen.
const RECV_ID_CLIENT_DATA: u32 = 16;

/// The id of the packet of a facility.
///
/// The managed wrapper of SimConnect names the packet of a facility
/// `SIMCONNECT_RECV_FACILITY_DATA` and gives it the id twenty-nine.
const RECV_ID_FACILITY_DATA: u32 = 29;

/// The id of the packet that ends the facilities of a request.
const RECV_ID_FACILITY_DATA_END: u32 = 30;

/// The id of the packet of the jetways.
///
/// The managed wrapper of SimConnect names the packet of the jetways
/// `SIMCONNECT_RECV_JETWAY_DATA` and gives it the id thirty-one.
const RECV_ID_JETWAY_DATA: u32 = 31;

/// The size of the header of a list of items.
///
/// The packet of the facilities and the packet of the jetways carry four
/// counters behind the common header.
const RECV_LIST_HEADER_SIZE: usize = RECV_HEADER_SIZE + 16;

/// The size of the header of a facility.
///
/// The packet of a facility carries seven counters behind the common header.
const RECV_FACILITY_HEADER_SIZE: usize = RECV_HEADER_SIZE + 28;

/// The largest number of dispatch rounds of one call.
///
/// The native library dispatches the messages that are waiting in its queue.
/// The loop stops as soon as a round delivers nothing, so the limit only
/// protects against a simulator that sends data without a pause.
const MAX_DISPATCH_ROUNDS: usize = 64;

/// The path of the environment variable that overrides the library.
pub const LIBRARY_PATH_VARIABLE: &str = "OPENEFB_SIMCONNECT_DLL";

type OpenFn =
    unsafe extern "system" fn(*mut *mut c_void, *const c_char, isize, u32, *mut c_void, u32) -> i32;
type CloseFn = unsafe extern "system" fn(*mut c_void) -> i32;
type AddToDataDefinitionFn =
    unsafe extern "system" fn(*mut c_void, u32, *const c_char, *const c_char, u32, f32, u32) -> i32;
type RequestDataOnSimObjectTypeFn =
    unsafe extern "system" fn(*mut c_void, u32, u32, u32, u32) -> i32;
type RequestDataOnSimObjectFn =
    unsafe extern "system" fn(*mut c_void, u32, u32, u32, u32, u32, u32, u32, u32) -> i32;
type CallDispatchFn = unsafe extern "system" fn(
    *mut c_void,
    Option<unsafe extern "system" fn(*mut c_void, u32, *mut c_void)>,
    *mut c_void,
) -> i32;
type ClearDataDefinitionFn = unsafe extern "system" fn(*mut c_void, u32) -> i32;
type MapClientEventToSimEventFn = unsafe extern "system" fn(*mut c_void, u32, *const c_char) -> i32;
type TransmitClientEventFn = unsafe extern "system" fn(*mut c_void, u32, u32, u32, u32, u32) -> i32;

// The client data of the simulator carries the screen of the CDU of the PMDG
// aircraft and the unit of its weight. The native API of the client data
// takes the offset and the size of the datum in bytes, so the port passes
// them the way the original does.
type MapClientDataNameToIdFn = unsafe extern "system" fn(*mut c_void, *const c_char, u32) -> i32;
type AddToClientDataDefinitionFn =
    unsafe extern "system" fn(*mut c_void, u32, u32, u32, f32, u32) -> i32;
type ClearClientDataDefinitionFn = unsafe extern "system" fn(*mut c_void, u32) -> i32;
type RequestClientDataFn =
    unsafe extern "system" fn(*mut c_void, u32, u32, u32, u32, u32, u32, u32, u32) -> i32;
type AddClientEventToNotificationGroupFn =
    unsafe extern "system" fn(*mut c_void, u32, u32, u32) -> i32;

// The facilities of the simulator hold the airport and the taxi parkings of
// the airport. The jetways of the simulator hold the state of the native
// jetway of the aircraft. Both calls only exist in a library of Microsoft
// Flight Simulator 2024, so the port keeps working with an older library and
// only refuses the jetways.
type AddToFacilityDefinitionFn = unsafe extern "system" fn(*mut c_void, u32, *const c_char) -> i32;
type RequestFacilityDataFn =
    unsafe extern "system" fn(*mut c_void, u32, u32, *const c_char, *const c_char) -> i32;
type RequestJetwayDataFn =
    unsafe extern "system" fn(*mut c_void, *const c_char, u32, *const i32) -> i32;

// The native call of `SimConnect_CallCommBusEvent` takes the payload of the
// event as a pointer and as its size in bytes. The managed wrapper of
// SimConnect hands the string of the event over the same way, so the port
// does the same.
type CallCommBusEventFn =
    unsafe extern "system" fn(*mut c_void, *const c_char, u32, u32, *const u8) -> i32;

// The native call of `SimConnect_SetDataOnSimObject` is a C variadic
// function. The original registers a structure with a single double and
// passes that double, so the port declares the same shape and passes the
// value in the named argument.
type SetDataOnSimObjectFn = unsafe extern "system" fn(*mut c_void, u32, u32, u32, f64, ...) -> i32;

/// The native library that the transport binds.
struct NativeLibrary {
    module: windows::Win32::Foundation::HMODULE,
    open: OpenFn,
    close: CloseFn,
    add_to_data_definition: AddToDataDefinitionFn,
    request_data_on_sim_object_type: RequestDataOnSimObjectTypeFn,
    request_data_on_sim_object: RequestDataOnSimObjectFn,
    call_dispatch: CallDispatchFn,
    clear_data_definition: ClearDataDefinitionFn,
    set_data_on_sim_object: SetDataOnSimObjectFn,
    map_client_event_to_sim_event: MapClientEventToSimEventFn,
    transmit_client_event: TransmitClientEventFn,
    map_client_data_name_to_id: MapClientDataNameToIdFn,
    add_to_client_data_definition: AddToClientDataDefinitionFn,
    clear_client_data_definition: ClearClientDataDefinitionFn,
    request_client_data: RequestClientDataFn,
    add_client_event_to_notification_group: AddClientEventToNotificationGroupFn,
    // The CommBus of the simulator only exists in the library of Microsoft
    // Flight Simulator 2024. An older library keeps the rest of the
    // transport working and only refuses the events of the CommBus.
    call_comm_bus_event: Option<CallCommBusEventFn>,
    // The facilities and the jetways of the simulator only exist in the
    // library of Microsoft Flight Simulator 2024 as well.
    add_to_facility_definition: Option<AddToFacilityDefinitionFn>,
    request_facility_data: Option<RequestFacilityDataFn>,
    request_jetway_data: Option<RequestJetwayDataFn>,
}

// The library handle is only used to resolve the exports. The library itself
// stays loaded for the lifetime of the process, so the function pointers
// remain valid.
unsafe impl Send for NativeLibrary {}

impl NativeLibrary {
    /// Loads the native library from the given path.
    fn load(path: &Path) -> Result<Self, TransportError> {
        use windows::core::PCWSTR;
        use windows::Win32::System::LibraryLoader::LoadLibraryW;

        let wide = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        let module = unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }
            .map_err(|_| TransportError::LibraryNotFound(path.display().to_string()))?;

        unsafe {
            let open = resolve::<OpenFn>(module, "SimConnect_Open")?;
            let close = resolve::<CloseFn>(module, "SimConnect_Close")?;
            let add_to_data_definition =
                resolve::<AddToDataDefinitionFn>(module, "SimConnect_AddToDataDefinition")?;
            let request_data_on_sim_object_type = resolve::<RequestDataOnSimObjectTypeFn>(
                module,
                "SimConnect_RequestDataOnSimObjectType",
            )?;
            let request_data_on_sim_object =
                resolve::<RequestDataOnSimObjectFn>(module, "SimConnect_RequestDataOnSimObject")?;
            let call_dispatch = resolve::<CallDispatchFn>(module, "SimConnect_CallDispatch")?;
            let clear_data_definition =
                resolve::<ClearDataDefinitionFn>(module, "SimConnect_ClearDataDefinition")?;
            let set_data_on_sim_object =
                resolve::<SetDataOnSimObjectFn>(module, "SimConnect_SetDataOnSimObject")?;
            let map_client_event_to_sim_event = resolve::<MapClientEventToSimEventFn>(
                module,
                "SimConnect_MapClientEventToSimEvent",
            )?;
            let transmit_client_event =
                resolve::<TransmitClientEventFn>(module, "SimConnect_TransmitClientEvent")?;
            let map_client_data_name_to_id =
                resolve::<MapClientDataNameToIdFn>(module, "SimConnect_MapClientDataNameToID")?;
            let add_to_client_data_definition = resolve::<AddToClientDataDefinitionFn>(
                module,
                "SimConnect_AddToClientDataDefinition",
            )?;
            let clear_client_data_definition = resolve::<ClearClientDataDefinitionFn>(
                module,
                "SimConnect_ClearClientDataDefinition",
            )?;
            let request_client_data =
                resolve::<RequestClientDataFn>(module, "SimConnect_RequestClientData")?;
            let add_client_event_to_notification_group =
                resolve::<AddClientEventToNotificationGroupFn>(
                    module,
                    "SimConnect_AddClientEventToNotificationGroup",
                )?;
            let call_comm_bus_event =
                resolve_optional::<CallCommBusEventFn>(module, "SimConnect_CallCommBusEvent");
            let add_to_facility_definition = resolve_optional::<AddToFacilityDefinitionFn>(
                module,
                "SimConnect_AddToFacilityDefinition",
            );
            let request_facility_data =
                resolve_optional::<RequestFacilityDataFn>(module, "SimConnect_RequestFacilityData");
            let request_jetway_data =
                resolve_optional::<RequestJetwayDataFn>(module, "SimConnect_RequestJetwayData");
            Ok(Self {
                module,
                open,
                close,
                add_to_data_definition,
                request_data_on_sim_object_type,
                request_data_on_sim_object,
                call_dispatch,
                clear_data_definition,
                set_data_on_sim_object,
                map_client_event_to_sim_event,
                transmit_client_event,
                map_client_data_name_to_id,
                add_to_client_data_definition,
                clear_client_data_definition,
                request_client_data,
                add_client_event_to_notification_group,
                call_comm_bus_event,
                add_to_facility_definition,
                request_facility_data,
                request_jetway_data,
            })
        }
    }
}

/// Resolves one export of the native library.
///
/// The name of an export is a null terminated string. A Rust string literal
/// is not terminated, so the name is copied into a buffer that is.
unsafe fn resolve<T: Copy>(
    module: windows::Win32::Foundation::HMODULE,
    name: &'static str,
) -> Result<T, TransportError> {
    use windows::core::PCSTR;
    use windows::Win32::System::LibraryLoader::GetProcAddress;

    let terminated = CString::new(name).map_err(|_| TransportError::MissingExport(name))?;
    let address = unsafe { GetProcAddress(module, PCSTR::from_raw(terminated.as_ptr().cast())) }
        .ok_or(TransportError::MissingExport(name))?;
    Ok(unsafe { std::mem::transmute_copy(&address) })
}

/// Resolves one export that an older library may not have.
///
/// The CommBus of the simulator only exists in the library of Microsoft
/// Flight Simulator 2024, so the port keeps working with an older library
/// and only refuses the events of the CommBus.
unsafe fn resolve_optional<T: Copy>(
    module: windows::Win32::Foundation::HMODULE,
    name: &'static str,
) -> Option<T> {
    use windows::core::PCSTR;
    use windows::Win32::System::LibraryLoader::GetProcAddress;

    let terminated = CString::new(name).ok()?;
    let address = unsafe { GetProcAddress(module, PCSTR::from_raw(terminated.as_ptr().cast())) }?;
    Some(unsafe { std::mem::transmute_copy(&address) })
}

/// The transport that talks to the native library.
pub struct NativeTransport {
    library: NativeLibrary,
    session: *mut c_void,
}

impl NativeTransport {
    /// Loads the native library without opening a session.
    ///
    /// The connection loop of the original opens the session itself and
    /// retries with a backoff, so the library and the session are separate
    /// steps here as well.
    pub fn load() -> Result<Self, TransportError> {
        let path = find_library().ok_or_else(|| {
            TransportError::LibraryNotFound(
                "the SimConnect library was not found in the installation".to_owned(),
            )
        })?;
        let library = NativeLibrary::load(&path)?;
        Ok(Self {
            library,
            session: ptr::null_mut(),
        })
    }

    /// Loads the native library and opens a session.
    pub fn connect() -> Result<Self, TransportError> {
        let mut transport = Self::load()?;
        transport.open(CONNECTOR_NAME)?;
        Ok(transport)
    }

    /// Whether the session is open.
    pub fn is_open(&self) -> bool {
        !self.session.is_null()
    }
}

impl Drop for NativeTransport {
    fn drop(&mut self) {
        self.close();
        unsafe {
            windows::Win32::Foundation::FreeLibrary(self.library.module).ok();
        }
    }
}

// The native session is only used from the thread that owns the adapter.
unsafe impl Send for NativeTransport {}

impl SimConnectTransport for NativeTransport {
    fn open(&mut self, name: &str) -> Result<(), TransportError> {
        let mut session: *mut c_void = ptr::null_mut();
        let name = CString::new(name).map_err(|_| TransportError::Native {
            operation: "SimConnect_Open",
            hresult: -1,
        })?;
        let result = unsafe {
            (self.library.open)(
                &mut session,
                name.as_ptr(),
                0,
                0,
                ptr::null_mut(),
                CONFIG_INDEX_LOCAL,
            )
        };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_Open",
                hresult: result,
            });
        }
        self.session = session;
        Ok(())
    }

    fn close(&mut self) {
        if self.session.is_null() {
            return;
        }
        unsafe {
            (self.library.close)(self.session);
        }
        self.session = ptr::null_mut();
    }

    fn add_to_data_definition(
        &mut self,
        definition_id: u32,
        field: &Field,
    ) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }

        let name = CString::new(field.name.as_str()).map_err(|_| TransportError::Native {
            operation: "SimConnect_AddToDataDefinition",
            hresult: -1,
        })?;
        let unit = field
            .unit
            .as_deref()
            .map(CString::new)
            .transpose()
            .map_err(|_| TransportError::Native {
                operation: "SimConnect_AddToDataDefinition",
                hresult: -1,
            })?;
        let unit_pointer = unit
            .as_ref()
            .map(|unit| unit.as_ptr())
            .unwrap_or(ptr::null());

        let result = unsafe {
            (self.library.add_to_data_definition)(
                self.session,
                definition_id,
                name.as_ptr(),
                unit_pointer,
                native_data_type(field.data_type),
                field.size,
                SIMCONNECT_UNUSED,
            )
        };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_AddToDataDefinition",
                hresult: result,
            });
        }
        Ok(())
    }

    fn request_data_on_sim_object_type(
        &mut self,
        request_id: u32,
        definition_id: u32,
        radius_meters: u32,
        object_type: ObjectType,
    ) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }
        let result = unsafe {
            (self.library.request_data_on_sim_object_type)(
                self.session,
                request_id,
                definition_id,
                radius_meters,
                object_type.native_value(),
            )
        };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_RequestDataOnSimObjectType",
                hresult: result,
            });
        }
        Ok(())
    }

    fn request_data_on_sim_object(&mut self, request: ObjectRequest) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }
        let result = unsafe {
            (self.library.request_data_on_sim_object)(
                self.session,
                request.request_id,
                request.definition_id,
                request.object_id,
                request.period.native_value(),
                request.flags,
                request.origin,
                request.interval,
                request.limit,
            )
        };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_RequestDataOnSimObject",
                hresult: result,
            });
        }
        Ok(())
    }

    fn call_dispatch(&mut self) -> Result<Vec<SimEvent>, TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }

        let mut events = Vec::new();
        for _ in 0..MAX_DISPATCH_ROUNDS {
            let mut context = DispatchContext { events: Vec::new() };
            let result = unsafe {
                (self.library.call_dispatch)(
                    self.session,
                    Some(dispatch_callback),
                    &mut context as *mut DispatchContext as *mut c_void,
                )
            };
            if result < 0 {
                return Err(TransportError::Native {
                    operation: "SimConnect_CallDispatch",
                    hresult: result,
                });
            }
            if context.events.is_empty() {
                break;
            }
            events.append(&mut context.events);
        }
        Ok(events)
    }

    fn clear_data_definition(&mut self, definition_id: u32) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }
        let result = unsafe { (self.library.clear_data_definition)(self.session, definition_id) };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_ClearDataDefinition",
                hresult: result,
            });
        }
        Ok(())
    }

    fn set_data_on_sim_object(
        &mut self,
        definition_id: u32,
        object_id: u32,
        flags: u32,
        value: f64,
    ) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }
        let result = unsafe {
            (self.library.set_data_on_sim_object)(
                self.session,
                definition_id,
                object_id,
                flags,
                value,
            )
        };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_SetDataOnSimObject",
                hresult: result,
            });
        }
        Ok(())
    }

    fn map_client_event_to_sim_event(
        &mut self,
        event_id: u32,
        name: &str,
    ) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }
        let name = CString::new(name).map_err(|_| TransportError::Native {
            operation: "SimConnect_MapClientEventToSimEvent",
            hresult: -1,
        })?;
        let result = unsafe {
            (self.library.map_client_event_to_sim_event)(self.session, event_id, name.as_ptr())
        };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_MapClientEventToSimEvent",
                hresult: result,
            });
        }
        Ok(())
    }

    fn transmit_client_event(
        &mut self,
        object_id: u32,
        event_id: u32,
        event_data: u32,
        group_id: u32,
        flags: u32,
    ) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }
        let result = unsafe {
            (self.library.transmit_client_event)(
                self.session,
                object_id,
                event_id,
                event_data,
                group_id,
                flags,
            )
        };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_TransmitClientEvent",
                hresult: result,
            });
        }
        Ok(())
    }

    fn call_comm_bus_event(
        &mut self,
        event_name: &str,
        broadcast: CommBusBroadcast,
        data: &[u8],
    ) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }
        let Some(call) = self.library.call_comm_bus_event else {
            return Err(TransportError::MissingExport("SimConnect_CallCommBusEvent"));
        };
        let name = CString::new(event_name).map_err(|_| TransportError::Native {
            operation: "SimConnect_CallCommBusEvent",
            hresult: -1,
        })?;
        // The native call takes the size of the payload in bytes, so the
        // payload does not need a terminator.
        let payload = if data.is_empty() {
            ptr::null()
        } else {
            data.as_ptr()
        };
        let result = unsafe {
            (call)(
                self.session,
                name.as_ptr(),
                broadcast.native_value(),
                data.len() as u32,
                payload,
            )
        };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_CallCommBusEvent",
                hresult: result,
            });
        }
        Ok(())
    }

    fn map_client_data_name_to_id(
        &mut self,
        name: &str,
        client_data_id: u32,
    ) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }
        let name = CString::new(name).map_err(|_| TransportError::Native {
            operation: "SimConnect_MapClientDataNameToID",
            hresult: -1,
        })?;
        let result = unsafe {
            (self.library.map_client_data_name_to_id)(self.session, name.as_ptr(), client_data_id)
        };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_MapClientDataNameToID",
                hresult: result,
            });
        }
        Ok(())
    }

    fn add_to_client_data_definition(
        &mut self,
        definition_id: u32,
        offset: u32,
        size_or_type: u32,
    ) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }
        let result = unsafe {
            (self.library.add_to_client_data_definition)(
                self.session,
                definition_id,
                offset,
                size_or_type,
                0.0,
                SIMCONNECT_UNUSED,
            )
        };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_AddToClientDataDefinition",
                hresult: result,
            });
        }
        Ok(())
    }

    fn clear_client_data_definition(&mut self, definition_id: u32) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }
        let result =
            unsafe { (self.library.clear_client_data_definition)(self.session, definition_id) };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_ClearClientDataDefinition",
                hresult: result,
            });
        }
        Ok(())
    }

    fn request_client_data(&mut self, request: ClientDataRequest) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }
        let result = unsafe {
            (self.library.request_client_data)(
                self.session,
                request.client_data_id,
                request.request_id,
                request.definition_id,
                request.period.native_value(),
                request.flags.native_value(),
                request.origin,
                request.interval,
                request.limit,
            )
        };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_RequestClientData",
                hresult: result,
            });
        }
        Ok(())
    }

    fn add_client_event_to_notification_group(
        &mut self,
        group_id: u32,
        event_id: u32,
        maskable: bool,
    ) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }
        let result = unsafe {
            (self.library.add_client_event_to_notification_group)(
                self.session,
                group_id,
                event_id,
                u32::from(maskable),
            )
        };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_AddClientEventToNotificationGroup",
                hresult: result,
            });
        }
        Ok(())
    }

    fn add_to_facility_definition(
        &mut self,
        definition_id: u32,
        field: &str,
    ) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }
        let Some(call) = self.library.add_to_facility_definition else {
            return Err(TransportError::MissingExport(
                "SimConnect_AddToFacilityDefinition",
            ));
        };
        let field = CString::new(field).map_err(|_| TransportError::Native {
            operation: "SimConnect_AddToFacilityDefinition",
            hresult: -1,
        })?;
        let result = unsafe { (call)(self.session, definition_id, field.as_ptr()) };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_AddToFacilityDefinition",
                hresult: result,
            });
        }
        Ok(())
    }

    fn request_facility_data(
        &mut self,
        definition_id: u32,
        request_id: u32,
        icao: &str,
        region: &str,
    ) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }
        let Some(call) = self.library.request_facility_data else {
            return Err(TransportError::MissingExport(
                "SimConnect_RequestFacilityData",
            ));
        };
        let icao = CString::new(icao).map_err(|_| TransportError::Native {
            operation: "SimConnect_RequestFacilityData",
            hresult: -1,
        })?;
        let region = CString::new(region).map_err(|_| TransportError::Native {
            operation: "SimConnect_RequestFacilityData",
            hresult: -1,
        })?;
        let result = unsafe {
            (call)(
                self.session,
                definition_id,
                request_id,
                icao.as_ptr(),
                region.as_ptr(),
            )
        };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_RequestFacilityData",
                hresult: result,
            });
        }
        Ok(())
    }

    fn request_jetway_data(
        &mut self,
        airport_icao: &str,
        indexes: &[i32],
    ) -> Result<(), TransportError> {
        if self.session.is_null() {
            return Err(TransportError::Closed);
        }
        let Some(call) = self.library.request_jetway_data else {
            return Err(TransportError::MissingExport(
                "SimConnect_RequestJetwayData",
            ));
        };
        let icao = CString::new(airport_icao).map_err(|_| TransportError::Native {
            operation: "SimConnect_RequestJetwayData",
            hresult: -1,
        })?;
        // The native call takes the number of the indexes before the indexes
        // themselves. An empty list asks for every jetway of the airport, so
        // the pointer is empty then.
        let count = indexes.len() as u32;
        let indexes = if indexes.is_empty() {
            ptr::null()
        } else {
            indexes.as_ptr()
        };
        let result = unsafe { (call)(self.session, icao.as_ptr(), count, indexes) };
        if result < 0 {
            return Err(TransportError::Native {
                operation: "SimConnect_RequestJetwayData",
                hresult: result,
            });
        }
        Ok(())
    }
}

/// The state that the dispatch callback fills.
struct DispatchContext {
    events: Vec<SimEvent>,
}

/// The callback of the native library.
unsafe extern "system" fn dispatch_callback(data: *mut c_void, size: u32, context: *mut c_void) {
    if data.is_null() || context.is_null() {
        return;
    }

    let context = unsafe { &mut *(context as *mut DispatchContext) };
    let bytes = unsafe { std::slice::from_raw_parts(data as *const u8, size as usize) };
    if let Some(event) = decode_packet(bytes) {
        context.events.push(event);
    }
}

/// Decodes one packet of the native library.
///
/// The layout of the packets is the one of the public `SimConnect.h`:
///
/// - every packet starts with `dwSize`, `dwVersion` and `dwID`;
/// - the open packet holds a name of 256 bytes and ten counters;
/// - the data packet holds seven counters and then the sample.
fn decode_packet(bytes: &[u8]) -> Option<SimEvent> {
    if bytes.len() < RECV_HEADER_SIZE {
        return None;
    }

    // The packet carries its own size. The library sometimes hands out a
    // buffer that is larger than the packet, so the size bounds the
    // decoding.
    let packet_size = read_u32(bytes, 0) as usize;
    let bytes = &bytes[..packet_size.clamp(RECV_HEADER_SIZE, bytes.len())];

    let id = read_u32(bytes, 8);
    match id {
        RECV_ID_EXCEPTION => {
            if bytes.len() >= RECV_HEADER_SIZE + 12 {
                Some(SimEvent::Exception {
                    exception: read_u32(bytes, RECV_HEADER_SIZE),
                    send_id: read_u32(bytes, RECV_HEADER_SIZE + 4),
                    index: read_u32(bytes, RECV_HEADER_SIZE + 8),
                })
            } else {
                None
            }
        }
        RECV_ID_OPEN => {
            // The native `SIMCONNECT_RECV_OPEN` holds a name of 256 bytes
            // and ten counters behind the common header.
            Some(SimEvent::Open(crate::transport::OpenInfo {
                application_name: read_fixed_string(bytes, RECV_HEADER_SIZE, 256),
                application_version_major: read_u32(bytes, RECV_HEADER_SIZE + 256),
                application_version_minor: read_u32(bytes, RECV_HEADER_SIZE + 260),
                application_build_major: read_u32(bytes, RECV_HEADER_SIZE + 264),
                application_build_minor: read_u32(bytes, RECV_HEADER_SIZE + 268),
                simconnect_version_major: read_u32(bytes, RECV_HEADER_SIZE + 272),
                simconnect_version_minor: read_u32(bytes, RECV_HEADER_SIZE + 276),
                simconnect_build_major: read_u32(bytes, RECV_HEADER_SIZE + 280),
                simconnect_build_minor: read_u32(bytes, RECV_HEADER_SIZE + 284),
            }))
        }
        RECV_ID_QUIT => Some(SimEvent::Quit),
        RECV_ID_SIMOBJECT_DATA | RECV_ID_SIMOBJECT_DATA_BYTYPE => {
            if bytes.len() >= RECV_DATA_HEADER_SIZE {
                Some(SimEvent::SimObjectData {
                    request_id: read_u32(bytes, RECV_HEADER_SIZE),
                    object_id: read_u32(bytes, RECV_HEADER_SIZE + 4),
                    define_id: read_u32(bytes, RECV_HEADER_SIZE + 8),
                    data: bytes[RECV_DATA_HEADER_SIZE..].to_vec(),
                })
            } else {
                None
            }
        }
        RECV_ID_CLIENT_DATA => {
            // The packet of the client data carries the same seven counters
            // behind the common header as the packet of a sample.
            if bytes.len() >= RECV_DATA_HEADER_SIZE {
                Some(SimEvent::ClientData {
                    request_id: read_u32(bytes, RECV_HEADER_SIZE),
                    define_id: read_u32(bytes, RECV_HEADER_SIZE + 8),
                    data: bytes[RECV_DATA_HEADER_SIZE..].to_vec(),
                })
            } else {
                None
            }
        }
        RECV_ID_FACILITY_DATA => {
            // The packet of a facility carries seven counters behind the
            // common header and then the item itself. The layout of the item
            // depends on the kind of the facility.
            if bytes.len() >= RECV_FACILITY_HEADER_SIZE {
                Some(SimEvent::FacilityData {
                    request_id: read_u32(bytes, RECV_HEADER_SIZE),
                    unique_request_id: read_u32(bytes, RECV_HEADER_SIZE + 4),
                    parent_unique_request_id: read_u32(bytes, RECV_HEADER_SIZE + 8),
                    facility_type: read_u32(bytes, RECV_HEADER_SIZE + 12),
                    is_list_item: read_u32(bytes, RECV_HEADER_SIZE + 16),
                    item_index: read_u32(bytes, RECV_HEADER_SIZE + 20),
                    list_size: read_u32(bytes, RECV_HEADER_SIZE + 24),
                    data: bytes[RECV_FACILITY_HEADER_SIZE..].to_vec(),
                })
            } else {
                None
            }
        }
        RECV_ID_FACILITY_DATA_END => {
            // The packet that ends the facilities of a request carries one
            // counter behind the common header.
            if bytes.len() >= RECV_HEADER_SIZE + 4 {
                Some(SimEvent::FacilityDataEnd {
                    request_id: read_u32(bytes, RECV_HEADER_SIZE),
                })
            } else {
                None
            }
        }
        RECV_ID_JETWAY_DATA => {
            // The packet of the jetways carries the four counters of a list
            // behind the common header and then the jetways themselves.
            if bytes.len() >= RECV_LIST_HEADER_SIZE {
                Some(SimEvent::JetwayData {
                    request_id: read_u32(bytes, RECV_HEADER_SIZE),
                    array_size: read_u32(bytes, RECV_HEADER_SIZE + 4),
                    entry_number: read_u32(bytes, RECV_HEADER_SIZE + 8),
                    out_of: read_u32(bytes, RECV_HEADER_SIZE + 12),
                    data: bytes[RECV_LIST_HEADER_SIZE..].to_vec(),
                })
            } else {
                None
            }
        }
        other => Some(SimEvent::Other { id: other }),
    }
}

/// Reads one unsigned integer of a packet.
fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    bytes
        .get(offset..offset + 4)
        .and_then(|slice| slice.try_into().ok())
        .map(u32::from_le_bytes)
        .unwrap_or(0)
}

/// Reads a fixed size, null terminated string of a packet.
fn read_fixed_string(bytes: &[u8], offset: usize, length: usize) -> String {
    let slice = bytes.get(offset..offset + length).unwrap_or_default();
    let end = slice
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).into_owned()
}

/// Finds the native library.
///
/// The port looks at the environment variable first, then at the directory of
/// the executable and at the installation of the original application. The
/// original connector finds the library next to its own assembly, which is
/// the same directory.
pub fn find_library() -> Option<PathBuf> {
    if let Ok(configured) = std::env::var(LIBRARY_PATH_VARIABLE) {
        let path = PathBuf::from(configured);
        if path.is_file() {
            return Some(path);
        }
    }

    if let Ok(executable) = std::env::current_exe() {
        if let Some(directory) = executable.parent() {
            let candidate = directory.join("SimConnect.dll");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        let candidate = PathBuf::from(program_files)
            .join("efbX")
            .join("SimConnect.dll");
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::{
        decode_packet, find_library, read_fixed_string, read_u32, DispatchContext,
        LIBRARY_PATH_VARIABLE, RECV_DATA_HEADER_SIZE, RECV_HEADER_SIZE,
    };
    use crate::transport::SimEvent;

    /// Builds a packet with the common header.
    fn packet(id: u32, body: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(RECV_HEADER_SIZE + body.len());
        bytes.extend_from_slice(&((RECV_HEADER_SIZE + body.len()) as u32).to_le_bytes());
        bytes.extend_from_slice(&1_u32.to_le_bytes());
        bytes.extend_from_slice(&id.to_le_bytes());
        bytes.extend_from_slice(body);
        bytes
    }

    #[test]
    fn reads_the_fields_of_a_packet() {
        let mut bytes = vec![0_u8; 32];
        bytes[0..4].copy_from_slice(&12_u32.to_le_bytes());
        bytes[8..12].copy_from_slice(&9_u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&7_u32.to_le_bytes());
        assert_eq!(read_u32(&bytes, 12), 7);
    }

    /// Loads the library of the installed application.
    ///
    /// The test needs the installation of the original application, so it is
    /// ignored by default.
    #[test]
    #[ignore = "requires the installed SimConnect library"]
    fn loads_the_installed_library() {
        let path = find_library().expect("the SimConnect library of the installation");
        println!("library: {}", path.display());

        let library = super::NativeLibrary::load(&path).expect("the native library");
        assert_ne!(
            library.open as usize, 0,
            "the export of the library was resolved"
        );
    }

    #[test]
    fn decodes_the_open_packet() {
        let mut body = vec![0_u8; 256 + 40];
        body[..9].copy_from_slice(b"Microsoft");
        body[256..260].copy_from_slice(&2024_u32.to_le_bytes());
        body[260..264].copy_from_slice(&3_u32.to_le_bytes());
        body[272..276].copy_from_slice(&1_u32.to_le_bytes());

        let Some(SimEvent::Open(open)) = decode_packet(&packet(2, &body)) else {
            panic!("an open event");
        };
        assert_eq!(open.application_name, "Microsoft");
        assert_eq!(open.application_version_major, 2024);
        assert_eq!(open.application_version_minor, 3);
        assert_eq!(open.simconnect_version_major, 1);
    }

    #[test]
    fn decodes_the_data_packet() {
        let mut body = vec![0_u8; 28 + 4];
        body[0..4].copy_from_slice(&7_u32.to_le_bytes());
        body[4..8].copy_from_slice(&42_u32.to_le_bytes());
        body[8..12].copy_from_slice(&0_u32.to_le_bytes());
        body[28..32].copy_from_slice(&1.5_f32.to_le_bytes());

        let Some(SimEvent::SimObjectData {
            request_id,
            object_id,
            define_id,
            data,
        }) = decode_packet(&packet(8, &body))
        else {
            panic!("a data event");
        };
        assert_eq!(request_id, 7);
        assert_eq!(object_id, 42);
        assert_eq!(define_id, 0);
        assert_eq!(data, vec![0, 0, 192, 63]);
    }

    #[test]
    fn decodes_the_data_packet_of_a_type() {
        // The packet of a definition with a type has the same layout.
        let mut body = vec![0_u8; 28];
        body[0..4].copy_from_slice(&1_u32.to_le_bytes());
        let Some(SimEvent::SimObjectData {
            request_id, data, ..
        }) = decode_packet(&packet(9, &body))
        else {
            panic!("a data event");
        };
        assert_eq!(request_id, 1);
        assert!(data.is_empty());
    }

    #[test]
    fn decodes_the_packet_of_the_client_data() {
        // The packet of the client data carries the same seven counters
        // behind the common header as the packet of a sample.
        let mut body = vec![0_u8; 28 + 3];
        body[0..4].copy_from_slice(&1313289025_u32.to_le_bytes());
        body[8..12].copy_from_slice(&1313289010_u32.to_le_bytes());
        body[28..31].copy_from_slice(&[1, 0, 1]);

        let Some(SimEvent::ClientData {
            request_id,
            define_id,
            data,
        }) = decode_packet(&packet(16, &body))
        else {
            panic!("a client data event");
        };
        assert_eq!(request_id, 1313289025);
        assert_eq!(define_id, 1313289010);
        assert_eq!(data, vec![1, 0, 1]);
    }

    #[test]
    fn decodes_the_packet_of_a_facility() {
        // The packet of a facility carries seven counters behind the common
        // header and then the item itself.
        let mut body = vec![0_u8; 28 + 4];
        body[0..4].copy_from_slice(&1162887696_u32.to_le_bytes());
        body[4..8].copy_from_slice(&3_u32.to_le_bytes());
        body[8..12].copy_from_slice(&2_u32.to_le_bytes());
        body[12..16].copy_from_slice(&15_u32.to_le_bytes());
        body[16..20].copy_from_slice(&1_u32.to_le_bytes());
        body[20..24].copy_from_slice(&7_u32.to_le_bytes());
        body[24..28].copy_from_slice(&40_u32.to_le_bytes());
        body[28..32].copy_from_slice(&42_i32.to_le_bytes());

        let Some(SimEvent::FacilityData {
            request_id,
            unique_request_id,
            parent_unique_request_id,
            facility_type,
            is_list_item,
            item_index,
            list_size,
            data,
        }) = decode_packet(&packet(29, &body))
        else {
            panic!("a facility event");
        };
        assert_eq!(request_id, 1162887696);
        assert_eq!(unique_request_id, 3);
        assert_eq!(parent_unique_request_id, 2);
        assert_eq!(facility_type, 15);
        assert_eq!(is_list_item, 1);
        assert_eq!(item_index, 7);
        assert_eq!(list_size, 40);
        assert_eq!(data, 42_i32.to_le_bytes());
    }

    #[test]
    fn decodes_the_packet_that_ends_a_facility() {
        let mut body = vec![0_u8; 4];
        body[0..4].copy_from_slice(&1162887696_u32.to_le_bytes());

        let Some(SimEvent::FacilityDataEnd { request_id }) = decode_packet(&packet(30, &body))
        else {
            panic!("a facility end event");
        };
        assert_eq!(request_id, 1162887696);
    }

    #[test]
    fn decodes_the_packet_of_the_jetways() {
        // The packet of the jetways carries the four counters of a list
        // behind the common header and then the jetways themselves.
        let mut body = vec![0_u8; 16 + 160];
        body[0..4].copy_from_slice(&5_u32.to_le_bytes());
        body[4..8].copy_from_slice(&2_u32.to_le_bytes());
        body[8..12].copy_from_slice(&1_u32.to_le_bytes());
        body[12..16].copy_from_slice(&3_u32.to_le_bytes());
        body[16..21].copy_from_slice(b"EGLL\0");
        body[24..28].copy_from_slice(&12_i32.to_le_bytes());

        let Some(SimEvent::JetwayData {
            array_size,
            entry_number,
            out_of,
            data,
            ..
        }) = decode_packet(&packet(31, &body))
        else {
            panic!("a jetway event");
        };
        assert_eq!(array_size, 2);
        assert_eq!(entry_number, 1);
        assert_eq!(out_of, 3);
        assert_eq!(data.len(), 160);
        assert_eq!(&data[..5], b"EGLL\0");
        assert_eq!(&data[8..12], &12_i32.to_le_bytes());
    }

    #[test]
    fn decodes_the_exception_packet() {
        let mut body = vec![0_u8; 12];
        body[0..4].copy_from_slice(&4_u32.to_le_bytes());
        body[4..8].copy_from_slice(&9_u32.to_le_bytes());
        body[8..12].copy_from_slice(&2_u32.to_le_bytes());

        let Some(SimEvent::Exception {
            exception,
            send_id,
            index,
        }) = decode_packet(&packet(1, &body))
        else {
            panic!("an exception event");
        };
        assert_eq!(exception, 4);
        assert_eq!(send_id, 9);
        assert_eq!(index, 2);
    }

    #[test]
    fn decodes_the_quit_packet() {
        assert!(matches!(
            decode_packet(&packet(3, &[])),
            Some(SimEvent::Quit)
        ));
    }

    #[test]
    fn ignores_a_short_packet() {
        assert!(decode_packet(&[0_u8; 4]).is_none());
        // A data packet without its header is not decoded either.
        assert!(decode_packet(&packet(8, &[0_u8; 8])).is_none());
    }

    #[test]
    fn bounds_the_packet_by_its_own_size() {
        // The library hands out a buffer that can be larger than the packet.
        let mut bytes = packet(3, &[]);
        bytes.extend_from_slice(&[0_u8; 32]);
        assert!(matches!(decode_packet(&bytes), Some(SimEvent::Quit)));
    }

    #[test]
    fn knows_the_size_of_the_data_header() {
        // The data header holds seven counters behind the common header.
        assert_eq!(RECV_DATA_HEADER_SIZE, RECV_HEADER_SIZE + 28);
    }

    #[test]
    fn reads_a_fixed_string_of_a_packet() {
        let bytes = b"Flight Simulator\0\0\0rest";
        assert_eq!(read_fixed_string(bytes, 0, 18), "Flight Simulator");
        assert_eq!(read_fixed_string(bytes, 0, 4), "Flig");
    }

    #[test]
    fn reads_a_string_beyond_the_packet() {
        assert_eq!(read_fixed_string(&[1, 2, 3], 10, 4), "");
    }

    #[test]
    fn names_the_library_variable() {
        assert_eq!(LIBRARY_PATH_VARIABLE, "OPENEFB_SIMCONNECT_DLL");
    }

    #[test]
    fn builds_an_empty_dispatch_context() {
        let context = DispatchContext { events: Vec::new() };
        assert!(context.events.is_empty());
    }

    #[test]
    fn finds_the_library_of_the_installation() {
        // The installed application ships the library next to its assembly.
        // The test only checks that the lookup does not panic.
        let _ = find_library();
    }
}
