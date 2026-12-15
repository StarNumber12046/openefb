//! The local IPv4 addresses of the machine.
//!
//! The original connector answers `GET /efbx/admin/ipv4` and
//! `GET /efbx/admin/localips` with the list of the IPv4 addresses of the
//! network interfaces of the machine, so that a pilot on the same network
//! can reach the connector of efbX through the address of the machine.
//!
//! The original enumerates the interfaces of .NET, keeps the interfaces that
//! are up and that are neither the loopback nor a tunnel, and keeps the IPv4
//! addresses whose first byte is not zero. It then sorts the addresses so
//! that the private ones come first and it chooses the address that the
//! default route of the machine uses.

/// One IPv4 address of one network interface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LocalIpv4Item {
    /// The name of the interface.
    ///
    /// The original uses the name that .NET reports, which is the adapter
    /// name of Windows.
    pub(crate) interface_name: String,
    /// The description of the interface.
    pub(crate) interface_description: String,
    /// The type of the interface, as .NET names it.
    pub(crate) interface_type: String,
    /// The address of the interface.
    pub(crate) ipv4_address: String,
    /// The mask of the address.
    pub(crate) subnet_mask: String,
    /// Whether the address belongs to a private range.
    pub(crate) is_private: bool,
    /// Whether the address belongs to the link-local range.
    pub(crate) is_link_local: bool,
    /// Whether the interface has a default gateway.
    pub(crate) has_default_gateway: bool,
}

/// The hints that name an adapter that is not a normal adapter of a local
/// network.
///
/// The original keeps the same list, so that the address of a virtual machine
/// or of a VPN is never published to the other devices of the network.
const VIRTUAL_ADAPTER_HINTS: &[&str] = &[
    "virtual",
    "hyper-v",
    "vethernet",
    "vmware",
    "virtualbox",
    "vpn",
    "tap",
    "wireguard",
    "tailscale",
    "zerotier",
    "docker",
    "wsl",
];

/// The IPv4 addresses of the machine.
///
/// The addresses are sorted the way the original sorts them: the private
/// addresses come first, then the name of the interface and then the address.
pub(crate) fn local_ipv4_items() -> Vec<LocalIpv4Item> {
    let mut items = enumerate();
    items.sort_by(|left, right| {
        right
            .is_private
            .cmp(&left.is_private)
            .then_with(|| left.interface_name.cmp(&right.interface_name))
            .then_with(|| left.ipv4_address.cmp(&right.ipv4_address))
    });
    items.dedup_by(|left, right| {
        left.interface_name == right.interface_name && left.ipv4_address == right.ipv4_address
    });
    items
}

/// The address that the connector publishes to the other devices.
///
/// The original prefers the address that the default route of the machine
/// uses, then the private address of a normal adapter of a local network
/// that has a default gateway, then the private address of a normal adapter
/// and finally the private address that has a default gateway.
pub(crate) fn preferred_ipv4(items: &[LocalIpv4Item]) -> Option<&LocalIpv4Item> {
    let private: Vec<&LocalIpv4Item> = items
        .iter()
        .filter(|item| item.is_private && !item.is_link_local)
        .collect();

    if private.is_empty() {
        return items.iter().find(|item| !item.is_link_local);
    }

    if let Some(routed) = routed_ipv4() {
        if let Some(item) = private
            .iter()
            .find(|item| item.ipv4_address.eq_ignore_ascii_case(&routed))
        {
            if is_normal_lan_interface(item) && !looks_like_virtual_or_vpn_adapter(item) {
                return Some(item);
            }
        }
    }

    if let Some(item) = private
        .iter()
        .find(|item| item.has_default_gateway && is_normal_lan_interface(item))
        .filter(|item| !looks_like_virtual_or_vpn_adapter(item))
    {
        return Some(item);
    }

    if let Some(item) = private
        .iter()
        .find(|item| is_normal_lan_interface(item))
        .filter(|item| !looks_like_virtual_or_vpn_adapter(item))
    {
        return Some(item);
    }

    private
        .iter()
        .find(|item| item.has_default_gateway)
        .or_else(|| private.first())
        .copied()
}

/// Whether the name or the description of the interface names a virtual
/// adapter or a VPN.
pub(crate) fn looks_like_virtual_or_vpn_adapter(item: &LocalIpv4Item) -> bool {
    let combined = format!("{} {}", item.interface_name, item.interface_description).to_lowercase();
    VIRTUAL_ADAPTER_HINTS
        .iter()
        .any(|hint| combined.contains(hint))
}

/// Whether the type of the interface is the type of a normal adapter of a
/// local network.
pub(crate) fn is_normal_lan_interface(item: &LocalIpv4Item) -> bool {
    matches!(
        item.interface_type.to_ascii_lowercase().as_str(),
        "ethernet" | "gigabitethernet" | "fastethernetfx" | "fastethernett" | "wireless80211"
    )
}

/// Whether the bytes of an address belong to a private range.
///
/// The original accepts the ranges `10.0.0.0/8`, `172.16.0.0/12` and
/// `192.168.0.0/16`.
pub(crate) fn is_private_ipv4(bytes: [u8; 4]) -> bool {
    if bytes[0] == 10 {
        return true;
    }
    if bytes[0] == 172 && (16..=31).contains(&bytes[1]) {
        return true;
    }
    if bytes[0] == 192 {
        return bytes[1] == 168;
    }
    false
}

/// The address that the default route of the machine uses.
///
/// The original opens a socket of UDP and connects it to the address of a
/// public resolver. The socket sends nothing, but the operating system
/// chooses the local address of the default route.
fn routed_ipv4() -> Option<String> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket
        .connect(std::net::SocketAddr::from(([8, 8, 8, 8], 65530)))
        .ok()?;
    socket
        .local_addr()
        .ok()
        .map(|address| address.ip().to_string())
}

/// The mask of an address that has a prefix of the given length.
fn subnet_mask(prefix_length: u8) -> String {
    let length = u32::from(prefix_length.min(32));
    let mask = if length == 0 {
        0
    } else {
        u32::MAX << (32 - length)
    };
    let bytes = mask.to_be_bytes();
    format!("{}.{}.{}.{}", bytes[0], bytes[1], bytes[2], bytes[3])
}

/// The name that .NET gives to the type of a Windows interface.
///
/// The original compares the name of the type with the names of the enum of
/// .NET, so the port reports the same names.
#[cfg(windows)]
fn network_interface_type(if_type: u32) -> &'static str {
    match if_type {
        6 => "Ethernet",
        9 => "TokenRing",
        15 => "Fddi",
        23 | 26 => "Ppp",
        24 => "Loopback",
        28 => "Slip",
        35 => "Arnet",
        36 => "ArnetPlus",
        37 => "Atm",
        71 => "Wireless80211",
        131 => "Tunnel",
        243 => "Wwanpp",
        244 => "Wwanpp2",
        _ => "Unknown",
    }
}

/// The IPv4 addresses of the machine on Windows.
#[cfg(windows)]
fn enumerate() -> Vec<LocalIpv4Item> {
    use windows::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_INCLUDE_ALL_INTERFACES, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;

    const AF_UNSPEC: u32 = 0;
    const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
    const IF_TYPE_TUNNEL: u32 = 131;
    const ERROR_BUFFER_OVERFLOW: u32 = 111;

    let mut size: u32 = 16 * 1024;
    let mut buffer = vec![0_u64; (size as usize / 8) + 1];
    let mut addresses = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();

    let mut result = unsafe {
        GetAdaptersAddresses(
            AF_UNSPEC,
            GAA_FLAG_INCLUDE_ALL_INTERFACES,
            None,
            Some(addresses),
            &mut size,
        )
    };
    if result == ERROR_BUFFER_OVERFLOW {
        buffer = vec![0_u64; (size as usize / 8) + 1];
        addresses = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        result = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC,
                GAA_FLAG_INCLUDE_ALL_INTERFACES,
                None,
                Some(addresses),
                &mut size,
            )
        };
    }
    if result != 0 {
        return Vec::new();
    }

    let mut items = Vec::new();
    let mut current = addresses;
    while !current.is_null() {
        let adapter = unsafe { &*current };
        if adapter.OperStatus == IfOperStatusUp
            && adapter.IfType != IF_TYPE_SOFTWARE_LOOPBACK
            && adapter.IfType != IF_TYPE_TUNNEL
        {
            let interface_name = adapter_name(adapter.AdapterName);
            let interface_description = wide_string(adapter.Description);
            let interface_type = network_interface_type(adapter.IfType);
            let has_default_gateway = has_default_gateway(adapter.FirstGatewayAddress);

            let mut unicast = adapter.FirstUnicastAddress;
            while !unicast.is_null() {
                let entry = unsafe { &*unicast };
                if let Some(bytes) = ipv4_bytes(&entry.Address) {
                    if bytes[0] != 0 {
                        items.push(LocalIpv4Item {
                            interface_name: interface_name.clone(),
                            interface_description: interface_description.clone(),
                            interface_type: interface_type.to_owned(),
                            ipv4_address: format!(
                                "{}.{}.{}.{}",
                                bytes[0], bytes[1], bytes[2], bytes[3]
                            ),
                            subnet_mask: subnet_mask(entry.OnLinkPrefixLength),
                            is_private: is_private_ipv4(bytes),
                            is_link_local: bytes[0] == 169 && bytes[1] == 254,
                            has_default_gateway,
                        });
                    }
                }
                unicast = entry.Next;
            }
        }
        current = adapter.Next;
    }

    items
}

/// The adapter name of a Windows interface.
///
/// The original reads the name that .NET reports, which is the adapter name
/// of Windows and not the friendly name of the adapter.
#[cfg(windows)]
fn adapter_name(name: windows::core::PSTR) -> String {
    if name.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(name.as_ptr().cast::<i8>()) }
        .to_string_lossy()
        .into_owned()
}

/// The text of a wide string of Windows.
#[cfg(windows)]
fn wide_string(value: windows::core::PWSTR) -> String {
    if value.is_null() {
        return String::new();
    }
    unsafe { value.to_string() }.unwrap_or_default()
}

/// The four bytes of an IPv4 address of Windows.
#[cfg(windows)]
fn ipv4_bytes(address: &windows::Win32::Networking::WinSock::SOCKET_ADDRESS) -> Option<[u8; 4]> {
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    if address.lpSockaddr.is_null() || address.iSockaddrLength < 16 {
        return None;
    }
    let sockaddr = unsafe { &*address.lpSockaddr.cast::<SOCKADDR_IN>() };
    if sockaddr.sin_family != AF_INET {
        return None;
    }
    Some(unsafe { sockaddr.sin_addr.S_un.S_addr }.to_ne_bytes())
}

/// Whether the interface has a gateway that is not the address `0.0.0.0`.
#[cfg(windows)]
fn has_default_gateway(
    mut gateway: *mut windows::Win32::NetworkManagement::IpHelper::IP_ADAPTER_GATEWAY_ADDRESS_LH,
) -> bool {
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    while !gateway.is_null() {
        let entry = unsafe { &*gateway };
        if !entry.Address.lpSockaddr.is_null() && entry.Address.iSockaddrLength >= 16 {
            let sockaddr = unsafe { &*entry.Address.lpSockaddr.cast::<SOCKADDR_IN>() };
            if sockaddr.sin_family == AF_INET {
                let bytes = unsafe { sockaddr.sin_addr.S_un.S_addr }.to_ne_bytes();
                if bytes != [0, 0, 0, 0] && bytes != [255, 255, 255, 255] {
                    return true;
                }
            }
        }
        gateway = entry.Next;
    }
    false
}

/// The IPv4 addresses of the machine on the other systems.
///
/// The port of efbX only runs on Windows, because the frontend of efbX runs
/// in a WebView2 of Windows. The other systems answer with an empty list,
/// like a machine without a network interface.
#[cfg(not(windows))]
fn enumerate() -> Vec<LocalIpv4Item> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::{
        is_normal_lan_interface, is_private_ipv4, looks_like_virtual_or_vpn_adapter, subnet_mask,
        LocalIpv4Item,
    };

    fn item(name: &str, description: &str, interface_type: &str) -> LocalIpv4Item {
        LocalIpv4Item {
            interface_name: name.to_owned(),
            interface_description: description.to_owned(),
            interface_type: interface_type.to_owned(),
            ipv4_address: "192.168.1.10".to_owned(),
            subnet_mask: "255.255.255.0".to_owned(),
            is_private: true,
            is_link_local: false,
            has_default_gateway: true,
        }
    }

    #[test]
    fn accepts_the_private_ranges_of_the_original() {
        assert!(is_private_ipv4([10, 0, 0, 1]));
        assert!(is_private_ipv4([10, 255, 255, 255]));
        assert!(is_private_ipv4([172, 16, 0, 1]));
        assert!(is_private_ipv4([172, 31, 255, 255]));
        assert!(is_private_ipv4([192, 168, 0, 1]));
        assert!(!is_private_ipv4([172, 15, 0, 1]));
        assert!(!is_private_ipv4([172, 32, 0, 1]));
        assert!(!is_private_ipv4([192, 169, 0, 1]));
        assert!(!is_private_ipv4([8, 8, 8, 8]));
    }

    #[test]
    fn builds_the_mask_of_a_prefix() {
        assert_eq!(subnet_mask(24), "255.255.255.0");
        assert_eq!(subnet_mask(16), "255.255.0.0");
        assert_eq!(subnet_mask(8), "255.0.0.0");
        assert_eq!(subnet_mask(0), "0.0.0.0");
        assert_eq!(subnet_mask(32), "255.255.255.255");
    }

    #[test]
    fn names_the_virtual_adapters_of_the_original() {
        assert!(looks_like_virtual_or_vpn_adapter(&item(
            "vEthernet (Default Switch)",
            "Hyper-V Virtual Ethernet Adapter",
            "Ethernet"
        )));
        assert!(looks_like_virtual_or_vpn_adapter(&item(
            "Tailscale Tunnel",
            "Tailscale Tunnel",
            "Tunnel"
        )));
        assert!(!looks_like_virtual_or_vpn_adapter(&item(
            "Ethernet",
            "Intel(R) Ethernet Connection",
            "Ethernet"
        )));
    }

    #[test]
    fn accepts_the_normal_adapters_of_a_local_network() {
        assert!(is_normal_lan_interface(&item(
            "Ethernet",
            "Intel(R) Ethernet Connection",
            "Ethernet"
        )));
        assert!(is_normal_lan_interface(&item(
            "Wi-Fi",
            "Intel(R) Wi-Fi 6E AX211",
            "Wireless80211"
        )));
        assert!(!is_normal_lan_interface(&item(
            "Wwanpp",
            "Mobile broadband",
            "Wwanpp"
        )));
    }
}
