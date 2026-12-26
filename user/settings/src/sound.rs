//! The Sound page: the machine's volume and what sound comes out of.

use alloc::format;
use alloc::string::String;

use sora_app::{Context, Setting, Settings};
use sora_rt::Error;
use sora_rt::abi::signals;
use sora_rt::audio::{self, Device};
use sora_rt::thread::{self, JoinHandle};
use sora_ui::*;

use crate::Msg;
use crate::pages::{page, setting_row};

#[derive(Default)]
pub struct SoundIds {
    volume_card: WidgetId,
    icons: [WidgetId; 2],
    slider: WidgetId,
    number: WidgetId,
    mute: WidgetId,
    output: WidgetId,
    name: WidgetId,
    place: WidgetId,
    test: WidgetId,
    error: WidgetId,
}

#[derive(Clone, Debug)]
pub enum SoundMsg {
    Volume(f32),
    Mute(bool),
    Test,
    Tested,
}

pub struct SoundPage {
    ids: SoundIds,
    volume: u8,
    /// The thread that plays the test.
    test: Option<JoinHandle<Result<(), Error>>>,
}

pub fn build(b: &mut Builder<'_, Msg>, ids: &mut SoundIds, s: &Settings) -> WidgetId {
    page(
        b,
        "Sound",
        "How loud this computer is, whatever program plays.",
        |b| {
            ids.volume_card = b.card().spacing(10).children(|b| {
                b.heading("Volume");
                b.row()
                    .spacing(14)
                    .min_height(44)
                    .align_items(Align::Center)
                    .children(|b| {
                        b.icon(Icon::Volume, 22).bind(&mut ids.icons[0]);
                        b.icon(Icon::VolumeMute, 22)
                            .visible(false)
                            .bind(&mut ids.icons[1]);
                        b.slider(0.0, 100.0, s.volume as f32)
                            .step(1.0)
                            .fill()
                            .on_change(|v| Msg::Sound(SoundMsg::Volume(v)))
                            .bind(&mut ids.slider);
                        b.label(&format!("{}", s.volume))
                            .width(34)
                            .text_align(TextAlign::Right)
                            .bind(&mut ids.number);
                    });
                b.separator();
                setting_row(b, "Mute", "Silent until this is switched off.", |b| {
                    b.switch(s.muted)
                        .on_toggle(|on| Msg::Sound(SoundMsg::Mute(on)))
                        .bind(&mut ids.mute);
                });
                b.caption("The keyboard's volume keys and the panel's quick menu change it too.")
                    .wrap();
            });
            ids.output = b.card().spacing(10).children(|b| {
                b.heading("Output");
                b.row()
                    .spacing(14)
                    .align_items(Align::Center)
                    .children(|b| {
                        b.icon(Icon::Volume, 32).tone(Tone::Accent);
                        b.column().spacing(2).fill().children(|b| {
                            b.label("").bind(&mut ids.name);
                            b.caption("").wrap().bind(&mut ids.place);
                        });
                        b.button("Test")
                            .on_click(Msg::Sound(SoundMsg::Test))
                            .bind(&mut ids.test);
                    });
                b.label("")
                    .tone(Tone::Danger)
                    .small()
                    .wrap()
                    .visible(false)
                    .bind(&mut ids.error);
            });
        },
    )
}

impl SoundPage {
    pub fn new(ids: SoundIds) -> SoundPage {
        SoundPage {
            ids,
            volume: 0,
            test: None,
        }
    }

    /// Shows the device as it is now: headphones come and go.
    pub fn refresh(&mut self, ui: &mut Ui<Msg>) {
        let device = audio::device();
        let ids = &self.ids;
        ui.set_visible(ids.volume_card, device.is_ok());
        ui.set_visible(ids.test, device.is_ok());
        match device {
            Ok(d) => {
                ui.set_text(ids.name, d.name());
                ui.set_text(ids.place, &place(&d));
            }
            Err(_) => {
                ui.set_text(ids.name, "No sound device");
                ui.set_text(ids.place, "This computer has none that SORAOS knows.");
            }
        }
    }

    /// Shows what the desktop reports.
    pub fn apply(&mut self, ui: &mut Ui<Msg>, s: &Settings) {
        let ids = &self.ids;
        self.volume = s.volume;
        ui.set_value(ids.slider, s.volume as f32);
        ui.set_text(ids.number, &format!("{}", s.volume));
        ui.set_checked(ids.mute, s.muted);
        let silent = s.muted || s.volume == 0;
        ui.set_visible(ids.icons[0], !silent);
        ui.set_visible(ids.icons[1], silent);
    }

    pub fn update(&mut self, ui: &mut Ui<Msg>, cx: &Context<Msg>, m: SoundMsg) {
        match m {
            SoundMsg::Volume(v) => {
                let v = v.clamp(0.0, 100.0) as u8;
                if v != self.volume {
                    cx.set_setting(Setting::Volume(v));
                }
            }
            SoundMsg::Mute(on) => cx.set_setting(Setting::Muted(on)),
            SoundMsg::Test if self.test.is_none() => {
                self.refresh(ui);
                ui.set_enabled(self.ids.test, false);
                ui.set_visible(self.ids.error, false);
                let started = thread::Builder::new()
                    .spawn(sora_media::chime)
                    .and_then(|j| {
                        cx.watch_once(&j, signals::TERMINATED, |_| Msg::Sound(SoundMsg::Tested))?;
                        Ok(j)
                    });
                match started {
                    Ok(j) => self.test = Some(j),
                    Err(e) => self.tested(ui, Err(e)),
                }
            }
            SoundMsg::Test => {}
            SoundMsg::Tested => {
                if let Some(j) = self.test.take() {
                    let r = j.join().unwrap_or(Err(Error::IO));
                    self.tested(ui, r);
                }
            }
        }
    }

    fn tested(&mut self, ui: &mut Ui<Msg>, r: Result<(), Error>) {
        ui.set_enabled(self.ids.test, true);
        ui.set_visible(self.ids.error, r.is_err());
        match r {
            Ok(()) => sora_rt::println!("settings: sound test played"),
            Err(e) => {
                sora_rt::println!("settings: sound test: {:?}", e);
                ui.set_text(self.ids.error, "The sound device does not work.");
            }
        }
    }
}

/// Where a device's sound comes out.
fn place(d: &Device) -> String {
    let mut to = String::new();
    for (bit, name) in [
        (audio::SPEAKER, "loudspeakers"),
        (audio::HEADPHONES, "headphones"),
        (audio::LINE, "line out"),
    ] {
        if d.outputs & bit != 0 {
            to.push_str(if to.is_empty() { "Out of its " } else { ", " });
            to.push_str(name);
        }
    }
    if d.jack != 0 {
        to.push_str(". Something is plugged in, so the loudspeakers are silent.");
    } else if !to.is_empty() {
        to.push('.');
    }
    to
}
