//! The sound outputs of the computer, from PipeWire: which ones are the speaker, which one is in
//! use, its volume and who is playing. A thread of its own keeps the picture up to date, so asking
//! costs nothing. Changes go through the tools that come with PipeWire and WirePlumber.

use crate::platform::pipewire_util::{Guard, PwThread};
use parking_lot::Mutex;
use pipewire as pw;
use pw::spa;
use pw::types::ObjectType;
use spa::param::ParamType;
use spa::pod::{Object, Pod, Value, ValueArray, deserialize::PodDeserializer};
use std::any::Any;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// The speaker's USB sound card, as ALSA names it; unlike the Bluetooth one it does not depend on
/// the MAC.
pub const USB_NAME: &str = "USB4c4a:4e55";

#[derive(Clone, Debug, Default)]
struct Sink {
    name: String,
    /// `alsa.components`
    card: String,
    /// 0..1 as the desktop shows it
    volume: f32,
    muted: bool,
}

#[derive(Clone, Debug, Default)]
struct Stream {
    client: Option<u32>,
    pid: Option<u32>,
    binary: String,
    running: bool,
}

/// A Bluetooth sound card and its profiles: (index, name, priority).
#[derive(Clone, Debug, Default)]
struct Card {
    name: String,
    profiles: Vec<(i32, String, i32)>,
    active: Option<i32>,
}

#[derive(Default)]
struct State {
    sinks: BTreeMap<u32, Sink>,
    streams: BTreeMap<u32, Stream>,
    /// client → its process
    clients: BTreeMap<u32, u32>,
    cards: BTreeMap<u32, Card>,
    default: Option<String>,
}

static STATE: Mutex<State> =
    Mutex::new(State { sinks: BTreeMap::new(), streams: BTreeMap::new(), clients: BTreeMap::new(), cards: BTreeMap::new(), default: None });
static THREAD: Mutex<Option<PwThread>> = Mutex::new(None);

/// Starts the thread, again if PipeWire was restarted.
fn state() -> parking_lot::MutexGuard<'static, State> {
    let mut thread = THREAD.lock();
    if thread.as_ref().is_none_or(PwThread::finished) {
        *STATE.lock() = State::default();
        *thread = PwThread::spawn("minitoo-outputs", watch, |e| log::debug!("sound outputs: {e}")).ok();
    }
    STATE.lock()
}

/// Lets the thread go before the process ends.
pub fn stop() {
    *THREAD.lock() = None;
}

type Kept = Rc<RefCell<BTreeMap<u32, Box<dyn Any>>>>;

fn watch(ml: &pw::main_loop::MainLoopRc) -> Result<Guard, String> {
    let no_pw = |e: pw::Error| e.to_string();
    let context = pw::context::ContextRc::new(ml, None).map_err(no_pw)?;
    let core = context.connect_rc(None).map_err(no_pw)?;
    let registry = core.get_registry_rc().map_err(no_pw)?;
    let weak = ml.downgrade();
    let core_listener = core
        .add_listener_local()
        .error(move |id, _, _, message| {
            if id == pw::core::PW_ID_CORE {
                log::debug!("PipeWire: {message}");
                if let Some(l) = weak.upgrade() {
                    l.quit(); // the next question starts over
                }
            }
        })
        .register();
    // proxies and their listeners, by global id
    let kept: Kept = Rc::default();
    let gone = kept.clone();
    let reg = registry.downgrade();
    let listener = registry
        .add_listener_local()
        .global(move |g| {
            let (Some(registry), Some(props)) = (reg.upgrade(), g.props) else { return };
            let id = g.id;
            let keep: Option<Box<dyn Any>> = match g.type_ {
                ObjectType::Node => match props.get("media.class") {
                    Some("Audio/Sink") => registry.bind::<pw::node::Node, _>(g).ok().map(|n| sink(id, props.get("node.name").unwrap_or(""), n)),
                    Some("Stream/Output/Audio") => registry.bind::<pw::node::Node, _>(g).ok().map(|n| stream(id, n)),
                    _ => None,
                },
                ObjectType::Device if props.get("device.name").is_some_and(|n| n.starts_with("bluez_card.")) => {
                    registry.bind::<pw::device::Device, _>(g).ok().map(|d| card(id, props.get("device.name").unwrap_or(""), d))
                }
                ObjectType::Client => {
                    // the second is that of the server for PulseAudio programs; the first may be one
                    // inside a Flatpak, and then the name of the program is what helps
                    let pid = |key| props.get(key).and_then(|p: &str| p.parse().ok());
                    if let Some(p) = pid("application.process.id").or_else(|| pid("pipewire.sec.pid")) {
                        STATE.lock().clients.insert(id, p);
                    }
                    None
                }
                ObjectType::Metadata if props.get("metadata.name") == Some("default") => registry.bind::<pw::metadata::Metadata, _>(g).ok().map(defaults),
                _ => None,
            };
            if let Some(k) = keep {
                kept.borrow_mut().insert(id, k);
            }
        })
        .global_remove(move |id| {
            // not while it is borrowed: dropping a proxy may call back
            let old = gone.borrow_mut().remove(&id);
            drop(old);
            let mut s = STATE.lock();
            s.sinks.remove(&id);
            s.streams.remove(&id);
            s.clients.remove(&id);
            s.cards.remove(&id);
        })
        .register();
    Ok(Box::new((listener, core_listener, registry, core, context)))
}

fn sink(id: u32, name: &str, node: pw::node::Node) -> Box<dyn Any> {
    STATE.lock().sinks.insert(id, Sink { name: name.to_string(), ..Default::default() });
    let listener = node
        .add_listener_local()
        .info(move |i| {
            if let (Some(s), Some(p)) = (STATE.lock().sinks.get_mut(&id), i.props().and_then(|p| p.get("alsa.components"))) {
                s.card = p.to_string();
            }
        })
        .param(move |_, kind, _, _, pod| {
            if let (ParamType::Props, Some(o)) = (kind, object(pod))
                && let Some(s) = STATE.lock().sinks.get_mut(&id)
            {
                if let Some(v) = channel_volume(&o) {
                    s.volume = v;
                }
                if let Some(Value::Bool(m)) = property(&o, spa::sys::SPA_PROP_mute) {
                    s.muted = *m;
                }
            }
        })
        .register();
    node.subscribe_params(&[ParamType::Props]);
    Box::new((listener, node))
}

fn stream(id: u32, node: pw::node::Node) -> Box<dyn Any> {
    let listener = node
        .add_listener_local()
        .info(move |i| {
            let mut state = STATE.lock();
            let s = state.streams.entry(id).or_default();
            s.running = matches!(i.state(), pw::node::NodeState::Running);
            if let Some(p) = i.props() {
                s.client = p.get("client.id").and_then(|v| v.parse().ok()).or(s.client);
                s.pid = p.get("application.process.id").and_then(|v| v.parse().ok()).or(s.pid);
                s.binary = p.get("application.process.binary").unwrap_or(&s.binary).to_string();
            }
        })
        .register();
    Box::new((listener, node))
}

fn card(id: u32, name: &str, device: pw::device::Device) -> Box<dyn Any> {
    STATE.lock().cards.insert(id, Card { name: name.to_string(), ..Default::default() });
    let listener = device
        .add_listener_local()
        .param(move |_, kind, index, _, pod| {
            let Some(o) = object(pod) else { return };
            let int = |key| if let Some(Value::Int(v)) = property(&o, key) { *v } else { 0 };
            let mut state = STATE.lock();
            let Some(c) = state.cards.get_mut(&id) else { return };
            match kind {
                ParamType::Profile => c.active = Some(int(spa::sys::SPA_PARAM_PROFILE_index)),
                ParamType::EnumProfile => {
                    if index == 0 {
                        c.profiles.clear(); // a new list
                    }
                    if let Some(Value::String(name)) = property(&o, spa::sys::SPA_PARAM_PROFILE_name) {
                        c.profiles.push((int(spa::sys::SPA_PARAM_PROFILE_index), name.clone(), int(spa::sys::SPA_PARAM_PROFILE_priority)));
                    }
                }
                _ => {}
            }
        })
        .register();
    device.subscribe_params(&[ParamType::EnumProfile, ParamType::Profile]);
    Box::new((listener, device))
}

fn defaults(m: pw::metadata::Metadata) -> Box<dyn Any> {
    let listener = m
        .add_listener_local()
        .property(|_, key, _, value| {
            if key.is_none_or(|k| k == "default.audio.sink") {
                let name = |v: &str| Some(serde_json::from_str::<serde_json::Value>(v).ok()?.get("name")?.as_str()?.to_string());
                STATE.lock().default = value.and_then(name);
            }
            0
        })
        .register();
    Box::new((listener, m))
}

fn object(pod: Option<&Pod>) -> Option<Object> {
    match PodDeserializer::deserialize_any_from(pod?.as_bytes()).ok()?.1 {
        Value::Object(o) => Some(o),
        _ => None,
    }
}

fn property(o: &Object, key: u32) -> Option<&Value> {
    o.properties.iter().find(|p| p.key == key).map(|p| &p.value)
}

/// The loudest channel; the desktop shows the cube root of what PipeWire multiplies by.
fn channel_volume(o: &Object) -> Option<f32> {
    let Some(Value::ValueArray(ValueArray::Float(v))) = property(o, spa::sys::SPA_PROP_channelVolumes) else { return None };
    v.iter().copied().reduce(f32::max).map(|v| v.max(0.0).cbrt().min(1.0))
}

fn run(tool: &str, args: &[&str]) -> Result<(), String> {
    let out = crate::platform::tool(tool).args(args).stdin(std::process::Stdio::null()).output().map_err(|e| format!("{tool}: {e}"))?;
    if out.status.success() { Ok(()) } else { Err(format!("{tool}: {}", String::from_utf8_lossy(&out.stderr).trim())) }
}

/// Id of the connected output called `name`: the USB card, or the start of a Bluetooth one's name.
pub fn output_id(name: &str) -> Option<String> {
    state().output(name)
}

/// Id of the output the computer plays on by default.
pub fn default_id() -> Option<String> {
    state().default.clone()
}

pub fn is_connected(id: &str) -> bool {
    state().sinks.values().any(|s| s.name == id)
}

/// How the speaker is connected as audio, and which of the links the computer plays on.
pub fn links(bluetooth: Option<&str>) -> crate::api::SoundLinks {
    state().links(bluetooth)
}

impl State {
    fn output(&self, name: &str) -> Option<String> {
        self.sinks.values().find(|s| s.card == name || s.name.starts_with(name)).map(|s| s.name.clone())
    }

    fn links(&self, bluetooth: Option<&str>) -> crate::api::SoundLinks {
        let (usb, air) = (self.output(USB_NAME), bluetooth.and_then(|n| self.output(n)));
        let active = |id: &Option<String>| id.is_some() && *id == self.default;
        crate::api::SoundLinks { usb: usb.is_some(), bluetooth: air.is_some(), on_usb: active(&usb), on_bluetooth: active(&air), ..Default::default() }
    }

    fn default_sink(&self) -> Option<(u32, &Sink)> {
        self.sinks.iter().find(|(_, s)| Some(&s.name) == self.default.as_ref()).map(|(id, s)| (*id, s))
    }

    /// The Bluetooth card of the speaker, and the profile to set to have its audio or not; `None`
    /// if it is so already.
    fn profile(&self, card: &str, on: bool) -> Option<(u32, i32)> {
        let (id, c) = self.cards.iter().find(|(_, c)| c.name.eq_ignore_ascii_case(card))?;
        let name = |i| c.profiles.iter().find(|p| p.0 == i).map(|p| p.1.as_str());
        let is_off = name(c.active?) == Some("off");
        let want = if on { c.profiles.iter().filter(|p| p.1.starts_with("a2dp")).max_by_key(|p| p.2) } else { c.profiles.iter().find(|p| p.1 == "off") };
        (is_off == on).then_some((*id, want?.0))
    }
}

/// Makes an output the default one. Programs that play follow it.
pub fn set_default(id: &str) -> Result<(), String> {
    let n = state().sinks.iter().find(|(_, s)| s.name == id).map(|(n, _)| n.to_string());
    run("wpctl", &["set-default", &n.ok_or("the output is gone")?])
}

/// Process and program of every running sound stream.
pub fn sounding() -> Vec<(Option<u32>, String)> {
    let s = state();
    let own = std::process::id();
    let pid = |t: &Stream| t.pid.or_else(|| s.clients.get(&t.client?).copied());
    s.streams.values().filter(|t| t.running).map(|t| (pid(t), t.binary.clone())).filter(|(p, _)| *p != Some(own)).collect()
}

/// Volume 0..1 of the output the computer plays on; 0 while muted.
pub fn volume() -> Option<f32> {
    state().default_sink().map(|(_, s)| if s.muted { 0.0 } else { s.volume })
}

pub fn set_volume(level: f32) -> Result<(), String> {
    let (id, muted) = state().default_sink().map(|(id, s)| (id.to_string(), s.muted)).ok_or("no output")?;
    run("wpctl", &["set-volume", &id, &format!("{:.4}", level.clamp(0.0, 1.0))])?;
    if muted && level > 0.0 {
        run("wpctl", &["set-mute", &id, "0"])?;
    }
    Ok(())
}

/// Switches the Bluetooth audio of the speaker on or off in PipeWire, which remembers it. The
/// connection stays: the data link needs it. `false`: it was so already, or it is not connected.
pub fn allow_bluetooth(mac: &str, on: bool) -> Result<bool, String> {
    let Some((card, profile)) = state().profile(&format!("bluez_card.{}", mac.replace(':', "_")), on) else { return Ok(false) };
    run("pw-cli", &["set-param", &card.to_string(), "Profile", &format!("{{ index: {profile}, save: true }}")]).map(|()| true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::pipewire_util::pod_bytes;
    use spa::pod::Property;

    fn speaker() -> State {
        let sink = |name: &str, card: &str| Sink { name: name.into(), card: card.into(), volume: 0.5, muted: false };
        let mut s = State::default();
        s.sinks.insert(1, sink("alsa_output.pci.hdmi", "HDA:1"));
        s.sinks.insert(2, sink("alsa_output.usb-Some_Card.analog-stereo", USB_NAME));
        s.sinks.insert(3, sink("bluez_output.B1_21_81_05_E2_65.1", ""));
        s
    }

    #[test]
    fn finds_the_links_of_the_speaker() {
        let bt = Some("bluez_output.B1_21_81_05_E2_65.");
        let mut s = speaker();
        s.default = Some("alsa_output.usb-Some_Card.analog-stereo".into());
        let l = s.links(bt);
        assert!(l.usb && l.bluetooth && l.on_usb && !l.on_bluetooth);
        s.sinks.remove(&2);
        let l = s.links(bt);
        assert!(!l.usb && l.bluetooth && !l.on_usb && !l.on_bluetooth);
        assert!(!s.links(Some("bluez_output.B1_21_81_05_E2_66.")).bluetooth);
    }

    #[test]
    fn picks_the_profile() {
        let mut s = State::default();
        let profiles = [(0, "off", 0), (1, "a2dp-sink-sbc", 18), (2, "a2dp-sink", 20), (3, "headset-head-unit", 30)].map(|(i, n, p)| (i, n.to_string(), p)).to_vec();
        s.cards.insert(9, Card { name: "bluez_card.B1".into(), profiles, active: Some(2) });
        assert_eq!(s.profile("bluez_card.b1", false), Some((9, 0)));
        assert_eq!(s.profile("bluez_card.B1", true), None, "it is on");
        s.cards.get_mut(&9).unwrap().active = Some(0);
        assert_eq!(s.profile("bluez_card.B1", true), Some((9, 2)), "stereo, never the headset");
        assert_eq!(s.profile("bluez_card.B1", false), None);
        assert_eq!(s.profile("bluez_card.B2", true), None);
    }

    #[test]
    fn reads_the_volume_of_the_desktop() {
        let value = Value::ValueArray(ValueArray::Float(vec![0.125, 0.064]));
        let o = Object { type_: spa::sys::SPA_TYPE_OBJECT_Props, id: spa::sys::SPA_PARAM_Props, properties: vec![Property::new(spa::sys::SPA_PROP_channelVolumes, value)] };
        let bytes = pod_bytes(Value::Object(o));
        let read = object(Pod::from_bytes(&bytes)).unwrap();
        assert!((channel_volume(&read).unwrap() - 0.5).abs() < 1e-6);
    }
}
