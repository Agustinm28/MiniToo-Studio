//! BlueZ (§13.2, §13.3): battery via HFP, "connect as audio", discovery (also on Windows).

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BatteryInfo {
    /// `org.bluez.Battery1.Percentage`, if present
    pub percent: Option<u8>,
    /// `MediaControl1.Connected` or a `MediaTransport1` object under the device
    pub audio_connected: bool,
    /// the device with this MAC is known to BlueZ
    pub found: bool,
}

pub async fn poll(mac: String) -> BatteryInfo {
    #[cfg(target_os = "linux")]
    {
        match linux::system().await {
            Ok(conn) => {
                let mut info = linux::managed_objects(&conn).await.map(|o| battery_from(&o, &mac)).unwrap_or_default();
                info.audio_connected |= super::audio::output_id(super::audio::USB_NAME).is_some();
                info
            }
            Err(_) => BatteryInfo::default(),
        }
    }
    #[cfg(windows)]
    {
        tokio::task::spawn_blocking(move || windows::poll(&mac)).await.unwrap_or_default()
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = mac;
        BatteryInfo::default()
    }
}

/// `Device1.Connect()` or `Disconnect()` with a 30 s timeout; on Windows only the audio.
pub async fn connect_audio(mac: String, on: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        // taken off by the app: the connection is there, only its sound is not
        if on && allow_audio(&mac, true)? {
            return Ok(());
        }
        linux::connect_audio(&mac, on).await
    }
    #[cfg(windows)]
    {
        tokio::task::spawn_blocking(move || windows::connect_audio(&mac, on)).await.map_err(|e| e.to_string())?
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (mac, on);
        Err(tr!("bluez.unsupported").into())
    }
}

/// What the speaker's Bluetooth output is found by, see `audio::output_id`.
#[cfg(desktop)]
pub fn audio_name(mac: &str) -> Option<String> {
    #[cfg(windows)]
    {
        windows::device_name(mac)
    }
    #[cfg(target_os = "linux")]
    {
        Some(format!("bluez_output.{}.", mac.to_uppercase().replace(':', "_")))
    }
}

/// Allows the Bluetooth audio of the speaker, or not; the data link stays. `false`: it was so already.
#[cfg(desktop)]
pub fn allow_audio(mac: &str, on: bool) -> Result<bool, String> {
    #[cfg(windows)]
    {
        windows::allow_audio(mac, on)
    }
    #[cfg(target_os = "linux")]
    {
        super::audio::allow_bluetooth(mac, on)
    }
}

/// The speaker's volume 0..15 as AVRCP absolute volume (0..127) on its A2DP transport, so
/// the host side agrees with it. The SPP volume command alone changes the speaker until the
/// next AVRCP sync, which sets it back to the transport's old value. `Ok(false)`: no audio
/// transport, nothing to set.
pub async fn set_volume(mac: String, volume: u8) -> Result<bool, String> {
    #[cfg(target_os = "linux")]
    {
        linux::set_volume(&mac, avrcp_volume(volume)).await
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (mac, volume);
        Ok(false)
    }
}

/// 0..15 → 0..127, rounded up: the speaker maps back rounding down (60 → 7, 59 → 6).
pub fn avrcp_volume(volume: u8) -> u16 {
    (volume.min(15) as u16 * 127).div_ceil(15)
}

/// The address the speaker has now, if `mac` is not paired any more and one MiniToo is: it can
/// come back with another one. No search, only what the system knows.
#[cfg(target_os = "linux")]
pub async fn moved_to(mac: &str) -> Option<String> {
    let conn = linux::system().await.ok()?;
    paired_instead(&linux::managed_objects(&conn).await.ok()?, mac)
}

/// Classic discovery for `secs` seconds: `(name, MAC)`, devices with "Divoom" in the name first.
pub async fn discover(secs: u64) -> Result<Vec<(String, String)>, String> {
    #[cfg(target_os = "linux")]
    {
        linux::discover(secs).await
    }
    #[cfg(windows)]
    {
        // the inquiry blocks
        tokio::task::spawn_blocking(move || windows::discover(secs)).await.map_err(|e| e.to_string())?
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = secs;
        Err(tr!("bluez.unsupported").into())
    }
}

#[cfg(windows)]
pub mod windows {
    use super::BatteryInfo;
    use crate::platform::win_audio;
    use windows_sys::Win32::Devices::Bluetooth::{
        BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS, BLUETOOTH_SERVICE_DISABLE, BLUETOOTH_SERVICE_ENABLE, BluetoothEnumerateInstalledServices,
        BluetoothFindDeviceClose, BluetoothFindFirstDevice, BluetoothFindNextDevice, BluetoothGetDeviceInfo, BluetoothSetServiceState,
    };
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_GETIDLIST_FILTER_ENUMERATOR, CM_GETIDLIST_FILTER_PRESENT, CM_Get_DevNode_PropertyW, CM_Get_Device_ID_ListW,
        CM_Get_Device_ID_List_SizeW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
    };
    use windows_sys::Win32::Foundation::{DEVPROPKEY, ERROR_NO_MORE_ITEMS, GetLastError};
    use windows_sys::core::GUID;

    /// Battery level of a hands-free device, as the Bluetooth settings show it (a byte, %).
    const BATTERY: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5), pid: 2 };

    /// `AudioSinkServiceClass_UUID`: the speaker as a stereo output.
    const AUDIO_SINK: GUID = GUID::from_u128(0x0000110b_0000_1000_8000_00805f9b34fb);

    fn info(mac: &str) -> Option<BLUETOOTH_DEVICE_INFO> {
        let bytes = crate::transport::parse_mac(mac)?;
        let mut info = BLUETOOTH_DEVICE_INFO { dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32, ..Default::default() };
        info.Address.Anonymous.ullLong = bytes.iter().fold(0, |a, b| (a << 8) | *b as u64);
        // SAFETY: `dwSize` and the address are set, a null radio means any
        if unsafe { BluetoothGetDeviceInfo(std::ptr::null_mut(), &mut info) } != 0 {
            return None;
        }
        Some(info)
    }

    /// The device Windows knows under this MAC: `(name, paired)`.
    fn known(mac: &str) -> Option<(String, bool)> {
        let info = info(mac)?;
        let len = info.szName.iter().position(|&c| c == 0).unwrap_or(info.szName.len());
        Some((String::from_utf16_lossy(&info.szName[..len]), info.fAuthenticated != 0 || info.fRemembered != 0))
    }

    /// Bluetooth name of the speaker, which its audio endpoints carry.
    pub fn device_name(mac: &str) -> Option<String> {
        known(mac).map(|(name, _)| name).filter(|n| !n.is_empty())
    }

    fn battery(mac: &str) -> Option<u8> {
        let hex = mac.replace(':', "").to_ascii_uppercase();
        let filter: Vec<u16> = "BTHENUM\0".encode_utf16().collect();
        let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
        // SAFETY: buffers have the sizes passed with them; ids are nul-terminated in the list
        unsafe {
            let mut len = 0;
            if CM_Get_Device_ID_List_SizeW(&mut len, filter.as_ptr(), flags) != CR_SUCCESS {
                return None;
            }
            let mut ids = vec![0u16; len as usize];
            if CM_Get_Device_ID_ListW(filter.as_ptr(), ids.as_mut_ptr(), len, flags) != CR_SUCCESS {
                return None;
            }
            for id in ids.split_inclusive(|&c| c == 0).filter(|id| id.len() > 1) {
                if !String::from_utf16_lossy(id).to_ascii_uppercase().contains(&hex) {
                    continue;
                }
                let mut node = 0;
                if CM_Locate_DevNodeW(&mut node, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS {
                    continue;
                }
                let (mut kind, mut value, mut size) = (0, 0u8, 1);
                if CM_Get_DevNode_PropertyW(node, &BATTERY, &mut kind, &mut value, &mut size, 0) == CR_SUCCESS && value <= 100 {
                    return Some(value);
                }
            }
        }
        None
    }

    pub fn poll(mac: &str) -> BatteryInfo {
        let Some((name, paired)) = known(mac) else { return BatteryInfo::default() };
        BatteryInfo { percent: battery(mac), audio_connected: win_audio::connected(&name) || win_audio::connected(win_audio::USB_NAME), found: paired }
    }

    /// Allows the Bluetooth audio of the speaker, or not. Only disconnecting it is of no use while
    /// the data link is wanted: the speaker drops both, and brings the audio back with the data.
    /// `false`: it was so already.
    pub fn allow_audio(mac: &str, on: bool) -> Result<bool, String> {
        let info = info(mac).ok_or_else(|| crate::tr!("bluez.no_audio_device").to_string())?;
        let mut services = [GUID::from_u128(0); 32];
        let mut count = services.len() as u32;
        // SAFETY: `info` was filled by Windows, `count` is the size of the list
        let listed = unsafe { BluetoothEnumerateInstalledServices(std::ptr::null_mut(), &info, &mut count, services.as_mut_ptr()) } == 0;
        let same = |g: &GUID| (g.data1, g.data2, g.data3, g.data4) == (AUDIO_SINK.data1, AUDIO_SINK.data2, AUDIO_SINK.data3, AUDIO_SINK.data4);
        if listed && services[..count as usize].iter().any(same) == on {
            return Ok(false);
        }
        // SAFETY: as above; no radio means any
        match unsafe { BluetoothSetServiceState(std::ptr::null_mut(), &info, &AUDIO_SINK, if on { BLUETOOTH_SERVICE_ENABLE } else { BLUETOOTH_SERVICE_DISABLE }) } {
            0 => Ok(true),
            code => Err(std::io::Error::from_raw_os_error(code as i32).to_string()),
        }
    }

    pub fn connect_audio(mac: &str, on: bool) -> Result<(), String> {
        if on && allow_audio(mac, true)? {
            return Ok(()); // Windows connects it by itself
        }
        let name = device_name(mac).unwrap_or_default();
        match win_audio::connect(&name, on) {
            Ok(true) => Ok(()),
            Ok(false) => Err(crate::tr!("bluez.no_audio_device").to_string()),
            Err(e) => Err(e.message()),
        }
    }

    /// Paired devices and those answering an inquiry: `(name, MAC)`, "Divoom" first, then paired.
    pub fn discover(secs: u64) -> Result<Vec<(String, String)>, String> {
        let mut found: Vec<(bool, bool, String, String)> = Vec::new();
        // SAFETY: both structs are plain data with `dwSize` set; the handle is closed once
        unsafe {
            let params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
                dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
                fReturnAuthenticated: 1,
                fReturnRemembered: 1,
                fReturnUnknown: 1,
                fReturnConnected: 1,
                fIssueInquiry: 1,
                // units of 1.28 s, at most 48
                cTimeoutMultiplier: (secs * 100 / 128).clamp(1, 48) as u8,
                // every radio
                hRadio: std::ptr::null_mut(),
            };
            let mut info = BLUETOOTH_DEVICE_INFO { dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32, ..Default::default() };
            let find = BluetoothFindFirstDevice(&params, &mut info);
            if find.is_null() {
                return match GetLastError() {
                    ERROR_NO_MORE_ITEMS => Ok(Vec::new()),
                    code => Err(tr!("bluez.discovery_failed", error = std::io::Error::from_raw_os_error(code as i32))),
                };
            }
            loop {
                let len = info.szName.iter().position(|&c| c == 0).unwrap_or(info.szName.len());
                let name = String::from_utf16_lossy(&info.szName[..len]);
                let other = !name.to_lowercase().contains("divoom");
                let unpaired = info.fAuthenticated == 0 && info.fRemembered == 0;
                found.push((other, unpaired, name, mac_string(info.Address.Anonymous.ullLong)));
                if BluetoothFindNextDevice(find, &mut info) == 0 {
                    break;
                }
            }
            BluetoothFindDeviceClose(find);
        }
        found.sort();
        Ok(found.into_iter().map(|(_, _, name, mac)| (name, mac)).collect())
    }

    fn mac_string(address: u64) -> String {
        address.to_be_bytes()[2..].iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
    }

    #[cfg(test)]
    mod tests {
        /// Needs the speaker: `MINITOO_MAC`; leaves its audio as `MINITOO_AUDIO` says, "on" or "off".
        #[test]
        #[ignore]
        fn allows_the_audio_or_not() {
            let mac = std::env::var("MINITOO_MAC").unwrap();
            let last = std::env::var("MINITOO_AUDIO").unwrap() == "on";
            super::allow_audio(&mac, last).unwrap();
            for on in [!last, last] {
                assert_eq!(super::allow_audio(&mac, on), Ok(true));
                assert_eq!(super::allow_audio(&mac, on), Ok(false), "it was so already");
                std::thread::sleep(std::time::Duration::from_secs(8));
            }
        }

        #[test]
        fn mac_round_trip() {
            let mac = super::mac_string(0xB121_8105_E265);
            assert_eq!(mac, "B1:21:81:05:E2:65");
            assert_eq!(crate::transport::parse_mac(&mac), Some([0xB1, 0x21, 0x81, 0x05, 0xE2, 0x65]));
        }
    }
}

#[cfg(target_os = "linux")]
use linux::Objects;

#[cfg(target_os = "linux")]
fn str_prop<'a>(props: &'a std::collections::HashMap<String, zbus::zvariant::OwnedValue>, key: &str) -> Option<&'a str> {
    props.get(key).and_then(|v| v.downcast_ref::<&str>().ok())
}

#[cfg(target_os = "linux")]
fn device_path<'a>(objects: &'a Objects, mac: &str) -> Option<&'a str> {
    objects.iter().find_map(|(path, ifaces)| {
        let addr = str_prop(ifaces.get("org.bluez.Device1")?, "Address")?;
        addr.eq_ignore_ascii_case(mac.trim()).then_some(path.as_str())
    })
}

/// The `MediaTransport1` object under the device, if audio is connected.
#[cfg(target_os = "linux")]
fn transport_path<'a>(objects: &'a Objects, mac: &str) -> Option<&'a str> {
    let prefix = format!("{}/", device_path(objects, mac)?);
    objects
        .iter()
        .find(|(path, ifaces)| path.as_str().starts_with(&prefix) && ifaces.contains_key("org.bluez.MediaTransport1"))
        .map(|(path, _)| path.as_str())
}

#[cfg(target_os = "linux")]
fn battery_from(objects: &Objects, mac: &str) -> BatteryInfo {
    let Some(dev) = device_path(objects, mac) else { return BatteryInfo::default() };
    let percent = objects
        .iter()
        .find(|(p, _)| p.as_str() == dev)
        .and_then(|(_, ifaces)| ifaces.get("org.bluez.Battery1")?.get("Percentage")?.downcast_ref::<u8>().ok());
    let prefix = format!("{dev}/");
    let audio_connected = objects.iter().any(|(path, ifaces)| {
        let p = path.as_str();
        (p == dev || p.starts_with(&prefix))
            && (ifaces.contains_key("org.bluez.MediaTransport1")
                || ifaces
                    .get("org.bluez.MediaControl1")
                    .and_then(|mc| mc.get("Connected")?.downcast_ref::<bool>().ok())
                    .unwrap_or(false))
    });
    BatteryInfo { percent, audio_connected, found: true }
}

/// The only paired MiniToo, unless `mac` is paired itself. With two of them it is not ours to choose.
#[cfg(target_os = "linux")]
fn paired_instead(objects: &Objects, mac: &str) -> Option<String> {
    let mut paired: Vec<(String, bool)> = objects
        .values()
        .filter_map(|ifaces| ifaces.get("org.bluez.Device1"))
        .filter(|dev| dev.get("Paired").and_then(|v| v.downcast_ref::<bool>().ok()).unwrap_or(false))
        .filter_map(|dev| Some((str_prop(dev, "Address")?.to_uppercase(), str_prop(dev, "Name").is_some_and(|n| n.to_lowercase().contains("minitoo")))))
        .collect();
    if paired.iter().any(|(addr, _)| addr.eq_ignore_ascii_case(mac)) {
        return None;
    }
    paired.retain(|(_, minitoo)| *minitoo);
    paired.dedup();
    match &paired[..] {
        [(addr, _)] => Some(addr.clone()),
        _ => None,
    }
}

/// Devices of `adapter` seen by the current discovery (they have `RSSI`) or connected now,
/// "Divoom" first, then by signal strength.
#[cfg(target_os = "linux")]
fn discovered(objects: &Objects, adapter: &str) -> Vec<(String, String)> {
    let prefix = format!("{adapter}/");
    let mut found: Vec<(bool, i16, String, String)> = objects
        .iter()
        .filter(|(path, _)| path.as_str().starts_with(&prefix))
        .filter_map(|(_, ifaces)| {
            let dev = ifaces.get("org.bluez.Device1")?;
            let addr = str_prop(dev, "Address")?.to_uppercase();
            let rssi = dev.get("RSSI").and_then(|v| v.downcast_ref::<i16>().ok());
            let connected = dev.get("Connected").and_then(|v| v.downcast_ref::<bool>().ok()).unwrap_or(false);
            if rssi.is_none() && !connected {
                return None;
            }
            let name = str_prop(dev, "Name").or_else(|| str_prop(dev, "Alias")).unwrap_or(&addr).to_string();
            let divoom = name.to_lowercase().contains("divoom");
            Some((divoom, rssi.unwrap_or(0), name, addr))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then_with(|| a.2.cmp(&b.2)));
    found.dedup_by(|a, b| a.3 == b.3);
    found.into_iter().map(|(_, _, name, addr)| (name, addr)).collect()
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::time::Duration;
    use zbus::Connection;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

    pub type Objects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

    const BLUEZ: &str = "org.bluez";
    const CALL_TIMEOUT: Duration = Duration::from_secs(10);

    pub async fn system() -> Result<Connection, String> {
        tokio::time::timeout(CALL_TIMEOUT, Connection::system())
            .await
            .map_err(|_| tr!("bluez.bus_timeout").to_string())?
            .map_err(|e| tr!("bluez.bus_unavailable", error = e))
    }

    fn describe(e: zbus::Error) -> String {
        match e {
            zbus::Error::MethodError(name, msg, _) => {
                let name = name.as_str();
                if name == "org.freedesktop.DBus.Error.ServiceUnknown" || name == "org.freedesktop.DBus.Error.NameHasNoOwner" {
                    return tr!("bluez.not_running").into();
                }
                let short = name.rsplit('.').next().unwrap_or(name);
                match msg {
                    Some(m) if !m.is_empty() => format!("{short}: {m}"),
                    _ => short.to_string(),
                }
            }
            e => e.to_string(),
        }
    }

    async fn call<B>(conn: &Connection, path: &str, iface: &str, member: &str, body: &B, timeout: Duration) -> Result<zbus::Message, String>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        tokio::time::timeout(timeout, conn.call_method(Some(BLUEZ), path, Some(iface), member, body))
            .await
            .map_err(|_| tr!("bluez.call_timeout", call = member, secs = timeout.as_secs()))?
            .map_err(describe)
    }

    pub async fn managed_objects(conn: &Connection) -> Result<Objects, String> {
        let reply = call(conn, "/", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", &(), CALL_TIMEOUT).await?;
        reply.body().deserialize::<Objects>().map_err(|e| tr!("bluez.bad_reply", error = e))
    }

    pub async fn connect_audio(mac: &str, on: bool) -> Result<(), String> {
        let conn = system().await?;
        let objects = managed_objects(&conn).await?;
        let path = super::device_path(&objects, mac)
            .ok_or_else(|| tr!("bluez.device_not_found", mac = mac))?
            .to_string();
        call(&conn, &path, "org.bluez.Device1", if on { "Connect" } else { "Disconnect" }, &(), Duration::from_secs(30))
            .await
            .map(drop)
            .map_err(|e| tr!("bluez.connect_failed", error = e))
    }

    pub async fn set_volume(mac: &str, volume: u16) -> Result<bool, String> {
        let conn = system().await?;
        let objects = managed_objects(&conn).await?;
        let Some(path) = super::transport_path(&objects, mac) else { return Ok(false) };
        let args = ("org.bluez.MediaTransport1", "Volume", Value::from(volume));
        call(&conn, path, "org.freedesktop.DBus.Properties", "Set", &args, CALL_TIMEOUT).await.map(|_| true)
    }

    fn adapter(objects: &Objects) -> Result<String, String> {
        let mut adapters: Vec<(&str, bool)> = objects
            .iter()
            .filter_map(|(path, ifaces)| {
                let a = ifaces.get("org.bluez.Adapter1")?;
                let powered = a.get("Powered").and_then(|v| v.downcast_ref::<bool>().ok()).unwrap_or(false);
                Some((path.as_str(), powered))
            })
            .collect();
        adapters.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        match adapters.first() {
            None => Err(tr!("bluez.no_adapter").into()),
            Some((_, false)) => Err(tr!("bluez.powered_off").into()),
            Some((path, true)) => Ok(path.to_string()),
        }
    }

    pub async fn discover(secs: u64) -> Result<Vec<(String, String)>, String> {
        let conn = system().await?;
        let adapter = adapter(&managed_objects(&conn).await?)?;
        const IFACE: &str = "org.bluez.Adapter1";
        let filter = HashMap::from([("Transport", Value::from("bredr"))]);
        if let Err(e) = call(&conn, &adapter, IFACE, "SetDiscoveryFilter", &(filter,), CALL_TIMEOUT).await {
            log::debug!("SetDiscoveryFilter: {e}");
        }
        call(&conn, &adapter, IFACE, "StartDiscovery", &(), CALL_TIMEOUT)
            .await
            .map_err(|e| tr!("bluez.discovery_failed", error = e))?;
        tokio::time::sleep(Duration::from_secs(secs)).await;
        let found = managed_objects(&conn).await.map(|o| super::discovered(&o, &adapter));
        let stopped = call(&conn, &adapter, IFACE, "StopDiscovery", &(), CALL_TIMEOUT).await;
        if let Err(e) = stopped {
            log::debug!("StopDiscovery: {e}");
        }
        found
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

    fn v<'a>(x: impl Into<Value<'a>>) -> OwnedValue {
        OwnedValue::try_from(x.into()).unwrap()
    }

    fn obj(objects: &mut Objects, path: &str, iface: &str, props: Vec<(&str, OwnedValue)>) {
        objects
            .entry(OwnedObjectPath::try_from(path).unwrap())
            .or_default()
            .insert(iface.into(), props.into_iter().map(|(k, v)| (k.to_string(), v)).collect::<HashMap<_, _>>());
    }

    const DEV: &str = "/org/bluez/hci0/dev_B1_21_81_05_E2_65";

    fn base() -> Objects {
        let mut o = Objects::new();
        obj(&mut o, "/org/bluez/hci0", "org.bluez.Adapter1", vec![("Powered", v(true))]);
        obj(&mut o, DEV, "org.bluez.Device1", vec![("Address", v("B1:21:81:05:E2:65")), ("Name", v("Divoom MiniToo-Audio")), ("Connected", v(true))]);
        obj(&mut o, "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF", "org.bluez.Device1", vec![("Address", v("AA:BB:CC:DD:EE:FF")), ("Alias", v("Phone")), ("RSSI", v(-40i16))]);
        obj(&mut o, "/org/bluez/hci0/dev_11_22_33_44_55_66", "org.bluez.Device1", vec![("Address", v("11:22:33:44:55:66")), ("Name", v("Far away"))]);
        o
    }

    #[test]
    fn battery_and_audio() {
        let mut o = base();
        assert_eq!(battery_from(&o, "b1:21:81:05:e2:65"), BatteryInfo { percent: None, audio_connected: false, found: true });
        assert_eq!(battery_from(&o, "00:00:00:00:00:00"), BatteryInfo::default());

        obj(&mut o, DEV, "org.bluez.Battery1", vec![("Percentage", v(70u8))]);
        obj(&mut o, &format!("{DEV}/player0"), "org.bluez.MediaControl1", vec![("Connected", v(false))]);
        assert_eq!(battery_from(&o, "B1:21:81:05:E2:65"), BatteryInfo { percent: Some(70), audio_connected: false, found: true });

        obj(&mut o, &format!("{DEV}/sep1/fd0"), "org.bluez.MediaTransport1", vec![("State", v("idle"))]);
        assert!(battery_from(&o, "B1:21:81:05:E2:65").audio_connected);

        // a transport of another device does not count
        let mut o = base();
        obj(&mut o, "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF/sep1/fd0", "org.bluez.MediaTransport1", vec![]);
        obj(&mut o, &format!("{DEV}_X/player0"), "org.bluez.MediaControl1", vec![("Connected", v(true))]);
        assert!(!battery_from(&o, "B1:21:81:05:E2:65").audio_connected);
        obj(&mut o, &format!("{DEV}/player0"), "org.bluez.MediaControl1", vec![("Connected", v(true))]);
        assert!(battery_from(&o, "B1:21:81:05:E2:65").audio_connected);
    }

    #[test]
    fn the_speaker_with_a_new_address() {
        const NEW: &str = "/org/bluez/hci0/dev_B1_21_81_05_E2_66";
        let speaker = |addr: &str, paired: bool| vec![("Address", v(addr)), ("Name", v("Divoom MiniToo-Audio")), ("Paired", v(paired))];
        let old = "B1:21:81:05:E2:65";
        let mut o = Objects::new();
        obj(&mut o, "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF", "org.bluez.Device1", vec![("Address", v("AA:BB:CC:DD:EE:FF")), ("Name", v("Phone")), ("Paired", v(true))]);
        assert_eq!(paired_instead(&o, old), None);
        obj(&mut o, NEW, "org.bluez.Device1", speaker("B1:21:81:05:E2:66", false));
        assert_eq!(paired_instead(&o, old), None); // somebody else's
        obj(&mut o, NEW, "org.bluez.Device1", speaker("B1:21:81:05:E2:66", true));
        assert_eq!(paired_instead(&o, old).as_deref(), Some("B1:21:81:05:E2:66"));
        obj(&mut o, DEV, "org.bluez.Device1", speaker(old, true));
        assert_eq!(paired_instead(&o, old), None); // it is only off
        assert_eq!(paired_instead(&o, "00:00:00:00:00:01"), None); // two of them
    }

    #[test]
    fn volume_scale() {
        assert_eq!(avrcp_volume(0), 0);
        assert_eq!(avrcp_volume(7), 60);
        assert_eq!(avrcp_volume(15), 127);
        assert_eq!(avrcp_volume(99), 127);
        // the speaker maps back rounding down: every step survives the round trip
        for v in 0..=15u8 {
            assert_eq!(avrcp_volume(v) * 15 / 127, v as u16);
        }
        let mut o = base();
        assert_eq!(transport_path(&o, "B1:21:81:05:E2:65"), None);
        obj(&mut o, &format!("{DEV}/sep2/fd0"), "org.bluez.MediaTransport1", vec![("Volume", v(8u16))]);
        assert_eq!(transport_path(&o, "b1:21:81:05:e2:65"), Some("/org/bluez/hci0/dev_B1_21_81_05_E2_65/sep2/fd0"));
    }

    #[test]
    fn discovery_order() {
        let found = discovered(&base(), "/org/bluez/hci0");
        assert_eq!(
            found,
            vec![
                ("Divoom MiniToo-Audio".to_string(), "B1:21:81:05:E2:65".to_string()),
                ("Phone".to_string(), "AA:BB:CC:DD:EE:FF".to_string()),
            ]
        );
        assert!(discovered(&base(), "/org/bluez/hci1").is_empty());
    }
}
