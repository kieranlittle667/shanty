//! The system's media keys and now-playing panel, and optional shortcuts that work from any
//! program.

use std::{collections::BTreeMap, ffi::c_void, rc::Rc, time::Duration};

use key_chord::KeyChord;
use shanty_core::audio::State as Audio;
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig, SeekDirection,
};
use wx_utils::{global_hotkeys::GlobalHotkeys, post_to_ui};

use crate::{
    actions::Action,
    app::{App, with_app},
    playback::Playing,
    text::clean,
};

pub struct Media {
    controls: MediaControls,
    /// The title, artist and album last given to the system.
    shown: [String; 3],
    state: Option<Audio>,
}

fn handle(event: MediaControlEvent) {
    with_app(|app| match event {
        MediaControlEvent::Toggle => app.run(Action::PlayPause),
        MediaControlEvent::Play | MediaControlEvent::Pause => {
            {
                let state = &mut *app.state.borrow_mut();
                if matches!(event, MediaControlEvent::Play) {
                    state.player.resume(&state.settings);
                } else {
                    state.player.pause();
                }
            }
            app.update_now();
        }
        MediaControlEvent::Next => app.run(Action::Next),
        MediaControlEvent::Previous => app.run(Action::Previous),
        MediaControlEvent::Stop => app.run(Action::Stop),
        MediaControlEvent::Seek(direction) => app.run(match direction {
            SeekDirection::Forward => Action::SeekForward,
            SeekDirection::Backward => Action::SeekBack,
        }),
        MediaControlEvent::SeekBy(direction, by) => {
            let seconds = i64::try_from(by.as_secs()).unwrap_or(0);
            let signed = if direction == SeekDirection::Forward { seconds } else { -seconds };
            app.state.borrow_mut().player.seek_by(signed);
        }
        MediaControlEvent::SetPosition(MediaPosition(at)) => {
            let ms = u64::try_from(at.as_millis()).unwrap_or(0);
            app.state.borrow_mut().player.seek_to(ms);
        }
        MediaControlEvent::Raise => {
            app.frame.iconize(false);
            wxdragon::prelude::WxWidget::raise(&app.frame);
        }
        MediaControlEvent::Quit => app.run(Action::Exit),
        _ => {}
    });
}

impl Media {
    /// `window` is the main window's native handle, which Windows needs.
    pub fn new(window: *mut c_void) -> Option<Self> {
        let config =
            PlatformConfig { display_name: "Shanty", dbus_name: "shanty", hwnd: cfg!(windows).then_some(window) };
        let mut controls = MediaControls::new(config)
            .inspect_err(|error| tracing::warn!(?error, "media keys aren't available"))
            .ok()?;
        controls
            .attach(|event| post_to_ui(move || handle(event)))
            .inspect_err(|error| tracing::warn!(?error, "media keys aren't available"))
            .ok()?;
        Some(Self { controls, shown: Default::default(), state: None })
    }

    pub fn update(&mut self, playing: Option<&Playing>, state: Audio, position_ms: u64) {
        let (title, artist, album, length) = match playing {
            Some(Playing::Song(s)) => (
                clean(s.display_title()),
                clean(s.performer()),
                clean(&s.album),
                s.duration.and_then(|d| u64::try_from(d).ok()),
            ),
            Some(Playing::Radio(r)) => (clean(&r.name), String::new(), String::new(), None),
            None => Default::default(),
        };
        let now = [title, artist, album];
        if self.shown != now {
            let some = |s: &'_ String| (!s.is_empty()).then(|| s.clone());
            let (title, artist, album) = (some(&now[0]), some(&now[1]), some(&now[2]));
            let result = self.controls.set_metadata(MediaMetadata {
                title: title.as_deref(),
                artist: artist.as_deref(),
                album: album.as_deref(),
                // Cover addresses would hand the sign-in to the system's media service.
                cover_url: None,
                duration: length.map(Duration::from_secs),
            });
            if let Err(error) = result {
                tracing::debug!(?error, "couldn't update the media panel");
            }
            self.shown = now;
        }
        let progress = Some(MediaPosition(Duration::from_millis(position_ms)));
        let playback = match state {
            Audio::Playing | Audio::Buffering => MediaPlayback::Playing { progress },
            Audio::Paused => MediaPlayback::Paused { progress },
            Audio::Stopped => MediaPlayback::Stopped,
        };
        if self.state != Some(state) {
            if let Err(error) = self.controls.set_playback(playback) {
                tracing::debug!(?error, "couldn't update the media panel");
            }
            self.state = Some(state);
        }
    }
}

macro_rules! hotkeys {
    ($($variant:ident = $action:ident, $label:literal, $default:literal;)*) => {
        /// A command that can have a shortcut working from any program.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Hotkey { $($variant),* }

        impl Hotkey {
            pub const ALL: &'static [Hotkey] = &[$(Hotkey::$variant),*];

            pub fn action(self) -> Action {
                match self { $(Hotkey::$variant => Action::$action),* }
            }

            pub fn label(self) -> &'static str {
                match self { $(Hotkey::$variant => $label),* }
            }

            fn default_shortcut(self) -> &'static str {
                match self { $(Hotkey::$variant => $default),* }
            }

            /// The name used in the settings file.
            pub fn name(self) -> &'static str {
                match self { $(Hotkey::$variant => concat!("global.", stringify!($variant))),* }
            }
        }
    };
}

hotkeys! {
    PlayPause = PlayPause, "Play or pause", "Ctrl+Alt+Shift+P";
    Next = Next, "Next song", "Ctrl+Alt+Shift+Right";
    Previous = Previous, "Previous song", "Ctrl+Alt+Shift+Left";
    VolumeUp = VolumeUp, "Volume up", "Ctrl+Alt+Shift+Up";
    VolumeDown = VolumeDown, "Volume down", "Ctrl+Alt+Shift+Down";
    SpeakTrack = SpeakTrack, "Say what is playing", "Ctrl+Alt+Shift+I";
}

impl Hotkey {
    pub fn chord(self, overrides: &BTreeMap<String, String>) -> Option<KeyChord> {
        match overrides.get(self.name()) {
            Some(own) => KeyChord::parse(own),
            None => KeyChord::parse(self.default_shortcut()),
        }
    }
}

/// Registers or releases the system-wide shortcuts to match the settings.
pub fn apply_hotkeys(app: &Rc<App>) {
    // Released first, so the same keys can be claimed again.
    app.state.borrow_mut().hotkeys = None;
    let bindings: Vec<(KeyChord, Hotkey)> = {
        let state = app.state.borrow();
        if !cfg!(windows) || !state.settings.global_hotkeys {
            return;
        }
        Hotkey::ALL.iter().filter_map(|h| h.chord(&state.settings.shortcuts).map(|c| (c, *h))).collect()
    };
    let (registered, failed) = GlobalHotkeys::register(bindings, |hotkey: Hotkey| {
        post_to_ui(move || with_app(|app| app.run(hotkey.action())));
    });
    app.state.borrow_mut().hotkeys = registered;
    if !failed.is_empty() {
        let names: Vec<String> = failed.iter().map(KeyChord::to_display_string).collect();
        app.say(&format!("Another program has these shortcuts: {}", names.join(", ")));
    }
}
