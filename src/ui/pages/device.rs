//! «Колонка» (§16.11): battery, screen and sound cards, the lock screen, built-in screens,
//! the notification card, what the device reports and (with `--debug`) raw commands.

use super::scroll_page;
use crate::api::{Alarm, GAME_KEYS, VOLUME_MAX, Builtin, Command, Conn};
use crate::ui::Cx;
use crate::ui::device_panel::Debounce;
use crate::ui::pixel::PixStyle;
use crate::ui::theme::pal;
use crate::ui::widgets::{self as w, Field, Key, Spin};
use egui::{Rect, Sense, Ui, pos2, vec2};

pub struct State {
    card_h: [f32; 2],
    volume: Debounce,
    windows: Debounce,
    away: Debounce,
    night: Debounce,
    noise: [Debounce; 8],
    /// game keys held down on the keyboard, by position in `GAME_KEYS`
    held: [bool; 6],
    blue: i64,
    red: i64,
    app: usize,
    text: String,
    hex: String,
}

impl Default for State {
    fn default() -> Self {
        State {
            card_h: [0.0; 2],
            volume: Debounce::default(),
            windows: Debounce::default(),
            away: Debounce::default(),
            night: Debounce::default(),
            noise: Default::default(),
            held: [false; 6],
            blue: 0,
            red: 0,
            app: 0,
            text: tr!("device_page.notice.default_text").into(),
            hex: String::new(),
        }
    }
}

const APPS: [&str; 12] = ["Divoom", "Telegram", "WhatsApp", "Discord", "Instagram", "Facebook", "Messenger", "Twitter", "Skype", "VK", "WeChat", "TikTok"];

fn battery_card(ui: &mut Ui, cx: &mut Cx, min_h: f32) -> f32 {
    let d = &cx.snap.device;
    w::panel_measured(ui, [14.0, 14.0, 14.0, 17.0], None, min_h, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        w::plate(ui, tr!("device_page.battery.plate"));
        w::battery(ui, d.battery.map(|b| b.min(100)), 4);
        let t = if d.battery.is_some() {
            tr!("device_page.battery.hint_known")
        } else {
            tr!("device_page.battery.hint_unknown")
        };
        w::hint_small(ui, t, 12.0);
        if !d.audio_connected {
            let k = Key::new(tr!("device_page.battery.connect_audio")).icon("bluetooth").tip(tr!("device_page.battery.connect_audio_tip"));
            if k.show(ui).clicked() {
                cx.send(Command::ConnectAudio);
            }
        }
    })
    .1
}

fn screen_card(ui: &mut Ui, cx: &mut Cx, min_h: f32) -> f32 {
    w::panel_measured(ui, [14.0, 14.0, 14.0, 17.0], None, min_h, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        w::plate(ui, tr!("device_page.screen.plate"));
        let width = ui.available_width();
        w::row(ui, 33.0, 8.0, |ui| {
            let half = (width - 8.0) / 2.0;
            if Key::new(tr!("device_page.screen.off")).icon("power").width(half).show(ui).clicked() {
                cx.send(Command::ScreenOnOff(false));
            }
            if Key::new(tr!("device_page.screen.on")).icon("eye").width(half).show(ui).clicked() {
                cx.send(Command::ScreenOnOff(true));
            }
        });
        let k = Key::new(tr!("device_page.screen.sync_clock")).icon("clock").width(width).tip(tr!("device_page.screen.sync_clock_tip"));
        if k.show(ui).clicked() {
            cx.send(Command::SyncTime);
        }
        w::hint_small(ui, tr!("device_page.screen.brightness_hint"), 12.0);
    })
    .1
}

fn sound_card(ui: &mut Ui, cx: &mut Cx, st: &mut State, min_h: f32) -> f32 {
    let p = pal();
    let d = &cx.snap.device;
    w::panel_measured(ui, [14.0, 14.0, 14.0, 17.0], None, min_h, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        w::plate(ui, tr!("device_page.sound.plate"));
        let known = d.volume.is_some();
        let shown = st.volume.value(d.volume.unwrap_or(0) as f32);
        let label = if known { format!("{} / {VOLUME_MAX}", shown.round() as i32) } else { "—".into() };
        let lw = PixStyle::new(12).measure("16 / 16").x;
        if d.windows_volume.is_some() {
            w::hint_small(ui, tr!("panel.volume"), 12.0);
        }
        w::row(ui, 30.0, 10.0, |ui| {
            w::pixel_icon(ui, "volume", 2, p.text, None);
            let sw = ui.available_width() - lw - 10.0;
            let (_, v) = w::slider(ui, shown, 0.0, VOLUME_MAX as f32, 1.0, sw, known, "");
            if known && (v - shown).abs() > 0.01 {
                st.volume.moved(v);
            }
            w::pixel_text(ui, &label, PixStyle::new(12), p.text);
        });
        if let Some(v) = st.volume.poll(ui, 200) {
            cx.send(Command::SetVolume(v.round() as u8));
        }
        if let Some(level) = d.windows_volume {
            w::hint_small(ui, tr!("panel.windows_volume"), 12.0);
            w::row(ui, 30.0, 10.0, |ui| {
                w::pixel_icon(ui, "screen", 2, p.text, None);
                let shown = st.windows.value(level as f32);
                let sw = ui.available_width() - lw - 10.0;
                let (_, v) = w::slider(ui, shown, 0.0, 100.0, 1.0, sw, true, "");
                if (v - shown).abs() > 0.01 {
                    st.windows.moved(v);
                }
                w::pixel_text(ui, &format!("{}%", v.round() as i32), PixStyle::new(12), p.text);
            });
            if let Some(v) = st.windows.poll(ui, 100) {
                cx.send(Command::SetWindowsVolume(v.round() as u8));
            }
        }
        let audio = d.audio_connected;
        let playing = d.playing.unwrap_or(false);
        w::row(ui, 33.0, 8.0, |ui| {
            if Key::icon_only("prev").enabled(audio).tip(tr!("device_page.sound.prev")).show(ui).clicked() {
                cx.send(Command::PrevTrack);
            }
            let k = Key::icon_only(if playing { "pause" } else { "play" }).enabled(audio).tip(if playing { tr!("device_page.sound.pause") } else { tr!("device_page.sound.play") });
            if k.show(ui).clicked() {
                cx.send(Command::PlayPause);
            }
            if Key::icon_only("next").enabled(audio).tip(tr!("device_page.sound.next")).show(ui).clicked() {
                cx.send(Command::NextTrack);
            }
            let rest = ui.available_width();
            w::para_w(ui, tr!("device_page.sound.player_note"), w::font(12.0), p.text_dim, rest, egui::Align::Min);
        });
        let t = if audio {
            tr!("device_page.sound.hint_audio")
        } else {
            tr!("device_page.sound.hint_no_audio")
        };
        w::hint_small(ui, t, 12.0);
        // where all sound of the computer goes; the choice exists on Windows only
        if cfg!(windows) {
            let l = d.sound_links;
            w::hint_small(ui, tr!("device_page.sound.output"), 12.0);
            w::row(ui, 33.0, 8.0, |ui| {
                for (title, choice) in [(tr!("device_page.sound.keep"), None), ("Bluetooth", Some(false)), ("USB", Some(true))] {
                    if Key::new(title).checked(l.choice == choice).show(ui).clicked() {
                        cx.send(Command::SetSoundOutput(choice));
                    }
                }
            });
            let now = if l.on_usb {
                "USB"
            } else if l.on_bluetooth {
                "Bluetooth"
            } else {
                tr!("device_page.sound.elsewhere")
            };
            w::hint_small(ui, &tr!("device_page.sound.now", output = now), 12.0);
            if l.fallback {
                w::hint_small(ui, if l.usb { tr!("sound.fallback.usb") } else { tr!("sound.fallback.bluetooth") }, 12.0);
            }
        }
    })
    .1
}

fn cards(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let width = ui.available_width();
    let wide = width + 40.0 >= 980.0;
    let gap = 16.0;
    let top = ui.cursor().top();
    let left = ui.cursor().left();
    let at = |ui: &mut Ui, rect: Rect| ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
    let mh = st.card_h[0];
    let (natural, total) = if wide {
        let unit = (width - 2.0 * gap) / 3.4;
        let (w1, w2, w3) = (unit, unit, unit * 1.4);
        let h1 = battery_card(&mut at(ui, Rect::from_min_size(pos2(left, top), vec2(w1, 2000.0))), cx, mh);
        let h2 = screen_card(&mut at(ui, Rect::from_min_size(pos2(left + w1 + gap, top), vec2(w2, 2000.0))), cx, mh);
        let h3 = sound_card(&mut at(ui, Rect::from_min_size(pos2(left + w1 + w2 + 2.0 * gap, top), vec2(w3, 2000.0))), cx, st, mh);
        let n = h1.max(h2).max(h3);
        (n, n)
    } else {
        let half = (width - gap) / 2.0;
        let h1 = battery_card(&mut at(ui, Rect::from_min_size(pos2(left, top), vec2(half, 2000.0))), cx, mh);
        let h2 = screen_card(&mut at(ui, Rect::from_min_size(pos2(left + half + gap, top), vec2(half, 2000.0))), cx, mh);
        let n = h1.max(h2);
        let h3 = sound_card(&mut at(ui, Rect::from_min_size(pos2(left, top + n.max(mh) + gap), vec2(width, 2000.0))), cx, st, 0.0);
        (n, n.max(mh) + gap + h3)
    };
    if (natural - st.card_h[0]).abs() > 0.5 {
        st.card_h[0] = natural;
        ui.ctx().request_repaint();
    }
    ui.allocate_rect(Rect::from_min_size(pos2(left, top), vec2(width, total.max(mh))), Sense::hover());
}

fn lock_group(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let p = pal();
    let d = &cx.snap.device;
    w::group(ui, tr!("device_page.lock.title"), |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        if w::switch(ui, d.away_enabled, tr!("device_page.lock.show_clock"), true).clicked() {
            cx.send(Command::SetAwayEnabled(!d.away_enabled));
        }
        let en = d.away_enabled;
        w::row(ui, 30.0, 10.0, |ui| {
            w::text(ui, tr!("device_page.lock.brightness"), w::font(13.0), if en { p.text } else { p.text_disabled });
            let shown = st.away.value(d.away_brightness as f32);
            let sw = (ui.available_width() - 60.0).min(320.0);
            let (_, v) = w::slider(ui, shown, 0.0, 100.0, 5.0, sw, en, "");
            if (v - shown).abs() > 0.01 {
                st.away.moved(v);
            }
            w::pixel_text(ui, &format!("{}%", v.round() as i32), PixStyle::new(12), p.text);
        });
        if let Some(v) = st.away.poll(ui, 250) {
            cx.send(Command::SetAwayBrightness(v.round() as u8));
        }
        let t = if cx.snap.away { tr!("device_page.lock.hint_locked") } else { tr!("device_page.lock.hint") };
        w::hint_small(ui, t, 12.0);
    });
}

fn alarm_group(ui: &mut Ui, cx: &mut Cx) {
    let p = pal();
    let alarms = cx.snap.alarms.clone();
    let connected = cx.snap.device.conn == Conn::Connected;
    let names: Vec<&str> = tr!("date.weekdays.short").split(',').map(str::trim).collect();
    w::group(ui, tr!("device_page.alarm.title"), |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        for old in &alarms {
            let mut a = *old;
            let id = |s: &str| format!("alarm-{s}{}", a.slot);
            let (ih, im, iv, is) = (id("h"), id("m"), id("v"), id("s"));
            w::row(ui, 33.0, 6.0, |ui| {
                if w::checkbox(ui, a.on, "", true).clicked() {
                    a.on = !a.on;
                }
                let two = |v: i64| format!("{v:02}");
                let (mut h, mut m) = (a.time / 60, a.time % 60);
                if let Some(v) = Spin::new(&ih, h as i64, 0, 23).width(96.0).fmt(&two).show(ui) {
                    h = v as u16;
                }
                w::text(ui, ":", w::font(13.0), p.text);
                if let Some(v) = Spin::new(&im, m as i64, 0, 59).width(96.0).fmt(&two).show(ui) {
                    m = v as u16;
                }
                a.time = h * 60 + m;
                for (day, name) in a.days.iter_mut().zip(&names) {
                    if Key::new(name).checked(*day).pad(8.0).show(ui).clicked() {
                        *day = !*day;
                    }
                }
            });
            w::row(ui, 33.0, 10.0, |ui| {
                w::text(ui, tr!("device_page.alarm.volume"), w::font(13.0), p.text);
                if let Some(v) = Spin::new(&iv, a.volume as i64, 10, 100).step(10).width(112.0).fmt(&|v| format!("{v}%")).show(ui) {
                    a.volume = v as u8;
                }
                w::text(ui, tr!("device_page.alarm.sound"), w::font(13.0), p.text);
                if let Some(v) = Spin::new(&is, a.sound as i64 + 1, 1, 6).width(96.0).show(ui) {
                    a.sound = v as u8 - 1;
                }
                if Key::new(tr!("device_page.alarm.listen")).icon("play").enabled(connected).show(ui).clicked() {
                    cx.send(Command::ListenAlarm { sound: a.sound, volume: a.volume });
                }
                if Key::icon_only("close").flat().tip(tr!("device_page.alarm.remove")).show(ui).clicked() {
                    cx.send(Command::RemoveAlarm(a.slot));
                }
            });
            if a != *old {
                cx.send(Command::SetAlarm(a));
            }
        }
        let free = (0..Alarm::SLOTS).find(|s| !alarms.iter().any(|a| a.slot == *s));
        if let Some(slot) = free
            && Key::new(tr!("device_page.alarm.add")).icon("plus").show(ui).clicked()
        {
            cx.send(Command::SetAlarm(Alarm { slot, time: 8 * 60, volume: 50, ..Default::default() }));
        }
        w::hint_small(ui, tr!("device_page.alarm.hint"), 12.0);
    });
}

fn noise_group(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let p = pal();
    let mut n = cx.snap.noise;
    let connected = cx.snap.device.conn == Conn::Connected;
    w::group(ui, tr!("device_page.noise.title"), |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        if w::switch(ui, n.on, tr!("device_page.noise.enable"), connected).clicked() {
            n.on = !n.on;
        }
        let names = [
            tr!("device_page.noise.fan"),
            tr!("device_page.noise.nature"),
            tr!("device_page.noise.fire"),
            tr!("device_page.noise.beach"),
            tr!("device_page.noise.rain"),
            tr!("device_page.noise.river"),
            tr!("device_page.noise.birds"),
            tr!("device_page.noise.zen"),
        ];
        let lw = names.iter().map(|n| w::text_width(ui, n, w::font(13.0))).fold(0.0, f32::max) + 12.0;
        for row in 0..4 {
            w::row(ui, 30.0, 10.0, |ui| {
                let sw = ((ui.available_width() - 30.0) / 2.0 - lw - 60.0).max(60.0);
                for i in [row, row + 4] {
                    let (r, _) = ui.allocate_exact_size(vec2(lw, 30.0), Sense::hover());
                    ui.painter().text(pos2(r.left(), r.center().y), egui::Align2::LEFT_CENTER, names[i], w::font(13.0), p.text);
                    let shown = st.noise[i].value(n.volume[i] as f32);
                    let (_, v) = w::slider(ui, shown, 0.0, 100.0, 5.0, sw, connected, "");
                    if (v - shown).abs() > 0.01 {
                        st.noise[i].moved(v);
                    }
                    let (r, _) = ui.allocate_exact_size(vec2(40.0, 30.0), Sense::hover());
                    ui.painter().text(pos2(r.left(), r.center().y), egui::Align2::LEFT_CENTER, format!("{}%", v.round() as i32), w::font(12.0), p.text_dim);
                }
            });
        }
        for (d, v) in st.noise.iter_mut().zip(&mut n.volume) {
            if let Some(new) = d.poll(ui, 250) {
                *v = new.round() as u8;
            }
        }
        w::row(ui, 33.0, 10.0, |ui| {
            w::text(ui, tr!("device_page.noise.stop"), w::font(13.0), p.text);
            let fmt = |v: i64| if v == 0 { tr!("device_page.noise.never").to_string() } else { format!("{v} min") };
            if let Some(v) = Spin::new("noise-min", n.minutes as i64, 0, 720).step(15).width(140.0).fmt(&fmt).enabled(connected).show(ui) {
                n.minutes = v as u16;
            }
        });
        w::hint_small(ui, tr!("device_page.noise.hint"), 12.0);
    });
    if n != cx.snap.noise {
        cx.send(Command::SetNoise(n));
    }
}

fn night_group(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let p = pal();
    let mut n = cx.snap.night;
    w::group(ui, tr!("device_page.night.title"), |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        if w::switch(ui, n.enabled, tr!("device_page.night.enable"), true).clicked() {
            n.enabled = !n.enabled;
        }
        let color = if n.enabled { p.text } else { p.text_disabled };
        let fmt = |v: i64| format!("{}:{:02}", v / 60, v % 60);
        w::row(ui, 33.0, 10.0, |ui| {
            for (label, id, value) in [(tr!("device_page.night.from"), "night-from", &mut n.from), (tr!("device_page.night.to"), "night-to", &mut n.to)] {
                w::text(ui, label, w::font(13.0), color);
                if let Some(v) = w::Spin::new(id, *value as i64, 0, 1425).step(15).width(124.0).fmt(&fmt).enabled(n.enabled).show(ui) {
                    *value = v as u16;
                }
            }
        });
        w::row(ui, 30.0, 10.0, |ui| {
            w::text(ui, tr!("device_page.lock.brightness"), w::font(13.0), color);
            let shown = st.night.value(n.brightness as f32);
            let sw = (ui.available_width() - 150.0).min(320.0);
            let (_, v) = w::slider(ui, shown, 0.0, 100.0, 5.0, sw, n.enabled, "");
            if (v - shown).abs() > 0.01 {
                st.night.moved(v);
            }
            let v = v.round() as i32;
            let label = if v == 0 { tr!("device_page.night.off").to_string() } else { format!("{v}%") };
            w::pixel_text(ui, &label, PixStyle::new(12), color);
        });
        if let Some(v) = st.night.poll(ui, 250) {
            n.brightness = v.round() as u8;
        }
        w::hint_small(ui, tr!("device_page.night.hint"), 12.0);
    });
    if n != cx.snap.night {
        cx.send(Command::SetNight(n));
    }
}

/// While it has the focus, the arrows, the space bar and Enter play the speaker's game.
fn game_pad(ui: &mut Ui, cx: &mut Cx, st: &mut State, focus: bool) {
    use egui::Key as K;
    let p = pal();
    let text = tr!("device_page.game.pad");
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
    if focus || resp.clicked() {
        resp.request_focus();
    }
    let on = resp.has_focus();
    if on {
        let all = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, all));
    }
    w::paint_well(ui.painter(), rect, 6.0, on, p.well, if on { p.accent } else { p.well_line });
    let g = w::galley_elided(ui, if on { text } else { tr!("device_page.game.click") }, w::font(13.0), if on { p.text } else { p.text_dim }, rect.width() - 24.0);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, p.text);
    for (i, key) in [K::ArrowLeft, K::ArrowRight, K::ArrowUp, K::ArrowDown, K::Space, K::Enter].into_iter().enumerate() {
        let down = on && ui.input(|i| i.key_down(key));
        if down != st.held[i] {
            st.held[i] = down;
            cx.send(Command::GameKey(GAME_KEYS[i], down));
        }
    }
}

fn builtin_group(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let p = pal();
    w::group(ui, tr!("device_page.builtin.title"), |ui| {
        ui.spacing_mut().item_spacing.y = 12.0;
        let mut game = false;
        {
            let items = [
                (tr!("device_page.builtin.cosmonaut"), "sparkle", Builtin::Cosmonaut),
                (tr!("device_page.builtin.gallery"), "image", Builtin::Gallery),
                (tr!("device_page.builtin.noise_meter"), "wave", Builtin::NoiseMeter),
                (tr!("device_page.builtin.tetris"), "game", Builtin::Tetris),
                (tr!("device_page.builtin.game2"), "game", Builtin::Game2),
                (tr!("device_page.builtin.game3"), "game", Builtin::Game3),
                (tr!("device_page.builtin.exit_game"), "close", Builtin::ExitGame),
            ];
            let keys = items.iter().map(|(t, icon, _)| Key::new(t).icon(icon)).collect();
            if let Some(i) = w::flow_keys(ui, None, keys, 8.0) {
                cx.send(Command::Builtin(items[i].2));
                game = matches!(items[i].2, Builtin::Tetris | Builtin::Game2 | Builtin::Game3);
            }
        }
        game_pad(ui, cx, st, game);
        w::row(ui, 33.0, 8.0, |ui| {
            w::text(ui, tr!("device_page.builtin.scoreboard"), w::font(13.0), p.text);
            w::text(ui, tr!("device_page.builtin.blue"), w::font(13.0), p.info);
            if let Some(v) = Spin::new("score-blue", st.blue, 0, 999).show(ui) {
                st.blue = v;
            }
            w::text(ui, tr!("device_page.builtin.red"), w::font(13.0), p.danger);
            if let Some(v) = Spin::new("score-red", st.red, 0, 999).show(ui) {
                st.red = v;
            }
            if Key::new(tr!("device_page.builtin.show")).show(ui).clicked() {
                cx.send(Command::Scoreboard { red: st.red as u16, blue: st.blue as u16 });
            }
        });
        w::hint_small(ui, tr!("device_page.builtin.hint"), 11.0);
    });
}

fn notice_group(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    w::group(ui, tr!("device_page.notice.title"), |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        w::row(ui, 33.0, 8.0, |ui| {
            if let Some(i) = w::combo(ui, "notice-app", &APPS, st.app, 160.0) {
                st.app = i;
            }
            let send = Key::new(tr!("device_page.send")).icon("send");
            let icon = Key::new(tr!("device_page.notice.icon")).icon("bell").tip(tr!("device_page.notice.icon_tip"));
            let kw = send.size(ui).x + icon.size(ui).x + 16.0;
            w::text_field(ui, &mut st.text, Field { hint: tr!("device_page.notice.text_hint"), width: ui.available_width() - kw, ..Default::default() });
            if send.show(ui).clicked() {
                cx.send(Command::DeviceNotifyCard { app: APPS[st.app].to_string(), text: st.text.clone() });
            }
            if icon.show(ui).clicked() {
                cx.send(Command::DeviceNotifyIcon { app: APPS[st.app].to_string() });
            }
        });
        w::hint_small(
            ui,
            &tr!("device_page.notice.hint", secs = cx.snap.notify.duration),
            11.0,
        );
    });
}

fn info_group(ui: &mut Ui, cx: &mut Cx) {
    let p = pal();
    let d = &cx.snap.device;
    w::group(ui, tr!("device_page.info.title"), |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let width = ui.available_width();
        let col_w = (width - 16.0) / 2.0;
        let value_w = col_w - 150.0 - 16.0;
        for pair in d.reported.chunks(2) {
            w::row(ui, 18.0, 0.0, |ui| {
                for (k, v) in pair {
                    let (r, _) = ui.allocate_exact_size(vec2(150.0 + 16.0, 18.0), Sense::hover());
                    let g = w::galley_elided(ui, k, w::font(13.0), p.text_dim, 150.0);
                    ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, p.text_dim);
                    let (r, _) = ui.allocate_exact_size(vec2(value_w + if pair.len() == 2 { 16.0 } else { 0.0 }, 18.0), Sense::hover());
                    crate::ui::pixel::paint_text_in(ui.painter(), Rect::from_min_size(r.min, vec2(value_w, 18.0)), v, &PixStyle::new(12), p.text, egui::Align::Min);
                }
            });
        }
        if cx.debug {
            w::row(ui, 18.0, 0.0, |ui| {
                let (r, _) = ui.allocate_exact_size(vec2(166.0, 18.0), Sense::hover());
                let g = w::galley(ui, tr!("device_page.info.heartbeat"), w::font(13.0), p.text_dim);
                ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, p.text_dim);
                let hb = d.heartbeat.clone().unwrap_or_else(|| "—".into());
                w::text_elided(ui, &hb, w::mono(11.0), p.text, None);
            });
        }
    });
}

fn diag_group(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    w::group(ui, tr!("device_page.diag.title"), |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let mut send = false;
        w::row(ui, 33.0, 8.0, |ui| {
            w::pixel_icon(ui, "terminal", 2, pal().text, None);
            let key = Key::new(tr!("device_page.send"));
            let kw = key.size(ui).x;
            let r = w::text_field(ui, &mut st.hex, Field { hint: tr!("device_page.diag.hex_hint"), width: ui.available_width() - kw - 8.0, mono: true, ..Default::default() });
            if w::submitted(ui, &r) {
                send = true;
            }
            if key.show(ui).clicked() {
                send = true;
            }
        });
        if send && !st.hex.trim().is_empty() {
            cx.send(Command::RawHex(st.hex.trim().to_string()));
        }
        w::hint_small(
            ui,
            &tr!("device_page.diag.hint", port = cx.snap.claude.port),
            11.0,
        );
    });
}

pub fn show(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    scroll_page(ui, "device-page", None, |ui| {
        let connected = cx.snap.device.conn == Conn::Connected;
        let sub = if connected { tr!("device_page.subtitle") } else { tr!("device_page.subtitle_disconnected") };
        w::page_header(ui, tr!("device_page.title"), sub, |_| {});
        cards(ui, cx, st);
        lock_group(ui, cx, st);
        alarm_group(ui, cx);
        noise_group(ui, cx, st);
        night_group(ui, cx, st);
        builtin_group(ui, cx, st);
        notice_group(ui, cx, st);
        info_group(ui, cx);
        if cx.debug {
            diag_group(ui, cx, st);
        }
    });
}
