//! Windows side of the speaker's audio link: its Core Audio render endpoints (found by the
//! Bluetooth name), their volume, and the "Connect" button of the Sound settings.

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED, DEVICE_STATE_UNPLUGGED, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IDeviceTopology, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::Media::KernelStreaming::{IKsControl, KSIDENTIFIER, KSIDENTIFIER_0, KSIDENTIFIER_0_0, KSPROPERTY_TYPE_GET};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ};
use windows::core::{GUID, HRESULT, IUnknown, Interface, PCWSTR, PWSTR, Result};

/// `KSPROPSETID_BtAudio`; property 0 is the one-shot reconnect, 1 the disconnect.
const BT_AUDIO: GUID = GUID::from_u128(0x7fa06c40_b8f6_4c7e_8556_e8c33a12e54d);

/// Name of the speaker's USB sound card (`VID_4C4A&PID_4E55`); unlike the Bluetooth one it does
/// not depend on the MAC.
pub const USB_NAME: &str = "Divoom Audio";

fn enumerator() -> Result<IMMDeviceEnumerator> {
    // SAFETY: plain COM calls; a second initialisation of the thread is harmless
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
    }
}

/// Render endpoints in `states` whose friendly name contains `name`.
fn endpoints(e: &IMMDeviceEnumerator, name: &str, states: DEVICE_STATE) -> Result<Vec<IMMDevice>> {
    let mut out = Vec::new();
    if name.is_empty() {
        return Ok(out);
    }
    // SAFETY: indices stay below the count of the same collection
    unsafe {
        let all = e.EnumAudioEndpoints(eRender, states)?;
        for i in 0..all.GetCount()? {
            let d = all.Item(i)?;
            let friendly = d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
            if friendly.contains(name) {
                out.push(d);
            }
        }
    }
    Ok(out)
}

fn id_of(d: &IMMDevice) -> Result<String> {
    // SAFETY: the string is copied, then freed once
    unsafe {
        let id: PWSTR = d.GetId()?;
        let text = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0 as *const _));
        Ok(text)
    }
}

/// Endpoint id of the connected output called `name`.
pub fn output_id(name: &str) -> Option<String> {
    let e = enumerator().ok()?;
    endpoints(&e, name, DEVICE_STATE_ACTIVE).ok()?.first().and_then(|d| id_of(d).ok())
}

/// Endpoint id of the output Windows plays on by default.
pub fn default_id() -> Option<String> {
    // SAFETY: plain COM call
    unsafe { enumerator().ok()?.GetDefaultAudioEndpoint(eRender, eMultimedia) }.ok().and_then(|d| id_of(&d).ok())
}

pub fn is_connected(id: &str) -> bool {
    let wide: Vec<u16> = id.encode_utf16().chain([0]).collect();
    // SAFETY: the string is terminated and outlives the call
    enumerator().and_then(|e| unsafe { e.GetDevice(PCWSTR(wide.as_ptr()))?.GetState() }).is_ok_and(|s| s == DEVICE_STATE_ACTIVE)
}

/// How the speaker is connected as audio, and which of the links Windows plays on.
pub fn links(bluetooth: Option<&str>) -> crate::api::SoundLinks {
    let (usb, air) = (output_id(USB_NAME), bluetooth.and_then(output_id));
    let default = default_id();
    let active = |id: &Option<String>| id.is_some() && *id == default;
    crate::api::SoundLinks { usb: usb.is_some(), bluetooth: air.is_some(), on_usb: active(&usb), on_bluetooth: active(&air), ..Default::default() }
}

/// Makes an output the default one for everything (sounds, media and calls).
///
/// Windows has no public API for this; `IPolicyConfig` is what its own Sound settings and the
/// known switcher tools use, unchanged since Windows 7.
pub fn set_default(id: &str) -> Result<()> {
    const CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    /// 3 methods of `IUnknown`, then 10 before `SetDefaultEndpoint`
    const SLOT: usize = 13;
    type SetDefaultEndpoint = unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR, i32) -> HRESULT;
    enumerator()?; // initialises COM on this thread
    let wide: Vec<u16> = id.encode_utf16().chain([0]).collect();
    // SAFETY: the slot and signature are those of `IPolicyConfig`, checked by its IID; the
    // queried pointer is owned by `policy`, which releases it
    unsafe {
        let client: IUnknown = CoCreateInstance(&CLIENT, None, CLSCTX_ALL)?;
        let mut raw = std::ptr::null_mut();
        client.query(&POLICY_CONFIG, &mut raw).ok()?;
        let policy = IUnknown::from_raw(raw);
        let table = *(policy.as_raw() as *const *const usize);
        let set: SetDefaultEndpoint = std::mem::transmute(*table.add(SLOT));
        for role in [eConsole, eMultimedia, eCommunications] {
            set(policy.as_raw(), PCWSTR(wide.as_ptr()), role.0).ok()?;
        }
    }
    Ok(())
}

/// Processes with a running sound stream on any output.
pub fn sounding() -> Vec<u32> {
    let mut pids = Vec::new();
    let mut read = || -> Result<()> {
        // SAFETY: plain COM calls; indices stay below the counts of the same collections
        unsafe {
            let outputs = enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for i in 0..outputs.GetCount()? {
                let Ok(manager) = outputs.Item(i)?.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
                let sessions = manager.GetSessionEnumerator()?;
                for k in 0..sessions.GetCount()? {
                    let s: IAudioSessionControl2 = sessions.GetSession(k)?.cast()?;
                    if s.GetState()? == AudioSessionStateActive {
                        pids.push(s.GetProcessId()?);
                    }
                }
            }
        }
        Ok(())
    };
    if let Err(e) = read() {
        log::debug!("sound streams: {e}");
    }
    pids
}

/// The speaker is connected as audio.
pub fn connected(name: &str) -> bool {
    enumerator().and_then(|e| endpoints(&e, name, DEVICE_STATE_ACTIVE)).is_ok_and(|l| !l.is_empty())
}

fn default_volume() -> Result<IAudioEndpointVolume> {
    // SAFETY: plain COM calls
    unsafe { enumerator()?.GetDefaultAudioEndpoint(eRender, eMultimedia)?.Activate(CLSCTX_ALL, None) }
}

/// Volume 0..1 of the output Windows plays on; 0 while muted.
pub fn volume() -> Option<f32> {
    let v = default_volume().ok()?;
    // SAFETY: plain COM calls
    unsafe { if v.GetMute().is_ok_and(|m| m.as_bool()) { Some(0.0) } else { v.GetMasterVolumeLevelScalar().ok() } }
}

pub fn set_volume(level: f32) -> Result<()> {
    let v = default_volume()?;
    // SAFETY: a null event context is allowed
    unsafe {
        v.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null())?;
        if level > 0.0 {
            v.SetMute(false, std::ptr::null())?;
        }
    }
    Ok(())
}

/// Asks the Bluetooth audio driver to connect or disconnect; `false`: Windows has no audio device for it.
pub fn connect(name: &str, on: bool) -> Result<bool> {
    let e = enumerator()?;
    let mut asked = false;
    for d in endpoints(&e, name, DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0 | DEVICE_STATE_UNPLUGGED.0))? {
        // SAFETY: the property takes no data; the id string is freed once
        unsafe {
            let topology: IDeviceTopology = d.Activate(CLSCTX_ALL, None)?;
            for i in 0..topology.GetConnectorCount()? {
                let Ok(id) = topology.GetConnector(i)?.GetDeviceIdConnectedTo() else { continue };
                let filter = e.GetDevice(id);
                CoTaskMemFree(Some(id.0 as *const _));
                let Ok(ks) = filter.and_then(|f| f.Activate::<IKsControl>(CLSCTX_ALL, None)) else { continue };
                let property = KSIDENTIFIER {
                    Anonymous: KSIDENTIFIER_0 { Anonymous: KSIDENTIFIER_0_0 { Set: BT_AUDIO, Id: !on as u32, Flags: KSPROPERTY_TYPE_GET } },
                };
                let mut returned = 0;
                asked |= ks.KsProperty(&property, size_of::<KSIDENTIFIER>() as u32, std::ptr::null_mut(), 0, &mut returned).is_ok();
            }
        }
    }
    Ok(asked)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs the speaker, with its Bluetooth audio connected and not in use.
    #[test]
    #[ignore]
    fn takes_the_audio_off_and_back() {
        let name = std::env::var("MINITOO_AUDIO").unwrap_or("Divoom MiniToo-Audio".into());
        assert!(connected(&name), "not connected");
        assert_ne!(output_id(&name), default_id(), "in use");
        let wait = |on| (0..60).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(500));
            connected(&name) == on
        });
        assert!(connect(&name, false).unwrap());
        let off = wait(false);
        std::thread::sleep(std::time::Duration::from_secs(8));
        let stays = !connected(&name);
        let asked = connect(&name, true);
        assert!(wait(true), "back: {asked:?}");
        assert!(off && stays, "off {off}, stays off {stays}");
    }
}
