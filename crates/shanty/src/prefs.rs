//! Settings, keyboard shortcuts, the sound output and the sleep timer.

use std::{
    collections::BTreeMap,
    rc::Rc,
    time::{Duration, Instant},
};

use key_chord::KeyChord;
use shanty_core::{
    audio::{self, remote::RemoteEngine},
    config::{Normalise, ReplayGainMode},
};
use shanty_upnp::Renderer;
use wx_utils::shortcuts::{ShortcutModel, TabScope, prompt_for_shortcuts};

use crate::{
    actions::Action,
    app::App,
    dialogs::{self, check, choice, form, text},
    media,
    playback::Sleep,
    tasks,
    text::clean,
};

const BIT_RATES: [u32; 6] = [0, 320, 256, 192, 128, 96];
const CROSSFADES: [u32; 9] = [0, 2, 3, 4, 5, 6, 8, 10, 12];
const QUEUE_SHOWN: [u32; 7] = [25, 50, 100, 200, 500, 1000, 0];
const LOG_LEVELS: [&str; 5] = ["off", "error", "warn", "info", "debug"];

pub fn settings(app: &Rc<App>) {
    let current = app.state.borrow().settings.clone();
    let position = |level: &str| LOG_LEVELS.iter().position(|l| *l == level).unwrap_or(2);
    let mut fields = vec![
        choice(
            "&Highest bit rate",
            &["Original files", "320 kbps", "256 kbps", "192 kbps", "128 kbps", "96 kbps"],
            BIT_RATES.iter().position(|r| *r == current.max_bit_rate).unwrap_or(0),
        ),
        choice(
            "&Even out loudness with ReplayGain",
            &["Off", "By song", "By album"],
            match current.replay_gain {
                ReplayGainMode::Off => 0,
                ReplayGainMode::Track => 1,
                ReplayGainMode::Album => 2,
            },
        ),
        choice(
            "Make all songs the same &volume",
            &["Off", "Quiet", "Medium", "Loud"],
            match current.normalise {
                Normalise::Off => 0,
                Normalise::Quiet => 1,
                Normalise::Medium => 2,
                Normalise::Loud => 3,
            },
        ),
        choice(
            "&Crossfade between songs",
            &[
                "Off",
                "2 seconds",
                "3 seconds",
                "4 seconds",
                "5 seconds",
                "6 seconds",
                "8 seconds",
                "10 seconds",
                "12 seconds",
            ],
            CROSSFADES.iter().position(|s| *s == current.crossfade_seconds).unwrap_or(0),
        ),
        check("&Scrobble: record what you listen to", current.scrobble),
        check("Keep the &queue on the server, to carry on elsewhere", current.sync_queue),
        check("&Announce each new song", current.announce_tracks),
        check("Speak synced &lyrics as they are sung", current.speak_lyrics),
        check("Ask before &deleting", current.confirm_delete),
        text("Se&ek step in seconds", current.seek_step_seconds.to_string()),
        text("&Volume step in percent", current.volume_step.to_string()),
        text("Download &folder (empty for Shanty in your Downloads folder)", current.download_folder.clone()),
        choice("Lo&g detail", &["Off", "Errors", "Warnings", "Information", "Debugging"], position(&current.log_level)),
        choice(
            "Songs sho&wn in the queue",
            &["25", "50", "100", "200", "500", "1000", "All"],
            QUEUE_SHOWN.iter().position(|n| *n == current.queue_shown).unwrap_or(2),
        ),
    ];
    if cfg!(windows) {
        fields.push(check(
            "Use keyboard shortcuts from any &program (set them in Keyboard shortcuts)",
            current.global_hotkeys,
        ));
    }
    // The fields above are fixed; this one's place depends on the system.
    let updates_field = crate::update::available().then(|| {
        fields.push(check("Check for &updates when Shanty starts", current.check_updates));
        fields.len() - 1
    });
    let Some(answers) = form(&app.frame, "Settings", fields) else {
        return;
    };
    {
        let mut state = app.state.borrow_mut();
        let settings = &mut state.settings;
        settings.max_bit_rate = BIT_RATES.get(answers.chosen(0)).copied().unwrap_or(0);
        settings.replay_gain = match answers.chosen(1) {
            1 => ReplayGainMode::Track,
            2 => ReplayGainMode::Album,
            _ => ReplayGainMode::Off,
        };
        settings.normalise = match answers.chosen(2) {
            1 => Normalise::Quiet,
            2 => Normalise::Medium,
            3 => Normalise::Loud,
            _ => Normalise::Off,
        };
        settings.crossfade_seconds = CROSSFADES.get(answers.chosen(3)).copied().unwrap_or(0);
        settings.scrobble = answers.checked(4);
        settings.sync_queue = answers.checked(5);
        settings.announce_tracks = answers.checked(6);
        settings.speak_lyrics = answers.checked(7);
        settings.confirm_delete = answers.checked(8);
        settings.seek_step_seconds = answers.trimmed(9).parse().unwrap_or(settings.seek_step_seconds).clamp(1, 600);
        settings.volume_step = answers.trimmed(10).parse().unwrap_or(settings.volume_step).clamp(1, 50);
        settings.download_folder = answers.trimmed(11);
        LOG_LEVELS.get(answers.chosen(12)).copied().unwrap_or("warn").clone_into(&mut settings.log_level);
        settings.queue_shown = QUEUE_SHOWN.get(answers.chosen(13)).copied().unwrap_or(100);
        if cfg!(windows) {
            settings.global_hotkeys = answers.checked(14);
        }
        if let Some(field) = updates_field {
            settings.check_updates = answers.checked(field);
        }
        logkeeper::set_level(log_level(&settings.log_level));
        let crossfade = state.settings.crossfade_seconds;
        state.player.set_crossfade(crossfade);
        state.player.queue_changed();
    }
    app.save_settings();
    app.queue_shown_changed();
    media::apply_hotkeys(app);
    app.say("Settings saved");
}

pub fn log_level(name: &str) -> logkeeper::Level {
    name.parse().unwrap_or(logkeeper::Level::Warn)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Binding {
    Window(Action),
    Global(media::Hotkey),
}

#[derive(Clone)]
struct Shortcuts {
    overrides: BTreeMap<String, String>,
}

impl ShortcutModel for Shortcuts {
    type Action = Binding;

    fn tabs(&self) -> Vec<String> {
        let mut tabs = vec!["In Shanty".to_owned()];
        if cfg!(windows) {
            tabs.push("From any program".to_owned());
        }
        tabs
    }

    fn tab_scope(&self, tab: usize) -> TabScope {
        if tab == 0 { TabScope::Mode(0) } else { TabScope::Global }
    }

    fn actions(&self, tab: usize) -> Vec<Binding> {
        if tab == 0 {
            Action::ALL.iter().copied().map(Binding::Window).collect()
        } else {
            media::Hotkey::ALL.iter().copied().map(Binding::Global).collect()
        }
    }

    fn action_name(&self, action: Binding) -> String {
        match action {
            Binding::Window(a) => a.plain_label(),
            Binding::Global(h) => h.label().to_owned(),
        }
    }

    fn chord(&self, _tab: usize, action: Binding) -> Option<KeyChord> {
        match action {
            Binding::Window(a) => a.chord(&self.overrides),
            Binding::Global(h) => h.chord(&self.overrides),
        }
    }

    fn set_chord(&mut self, _tab: usize, action: Binding, chord: Option<KeyChord>) {
        let name = match action {
            Binding::Window(a) => a.name().to_owned(),
            Binding::Global(h) => h.name().to_owned(),
        };
        self.overrides.insert(name, chord.map(|c| c.to_shortcut_string()).unwrap_or_default());
    }

    fn reset_action(&mut self, _tab: usize, action: Binding) {
        match action {
            Binding::Window(a) => self.overrides.remove(a.name()),
            Binding::Global(h) => self.overrides.remove(h.name()),
        };
    }

    fn reset_all(&mut self, tab: usize) {
        for action in self.actions(tab) {
            self.reset_action(tab, action);
        }
    }
}

pub fn shortcuts(app: &Rc<App>) {
    let model = Shortcuts { overrides: app.state.borrow().settings.shortcuts.clone() };
    let Some(changed) = prompt_for_shortcuts(&app.frame, &model) else {
        return;
    };
    app.state.borrow_mut().settings.shortcuts = changed.overrides;
    app.save_settings();
    app.rebuild_menus();
    media::apply_hotkeys(app);
    app.say("Shortcuts saved");
}

pub fn output_device(app: &Rc<App>) {
    let devices = audio::output_devices();
    let current = app.state.borrow().settings.output_device.clone();
    let mut names = vec!["System default".to_owned()];
    names.extend(devices.iter().map(|d| clean(d)));
    let selected = devices.iter().position(|d| *d == current).map_or(0, |i| i + 1);
    let Some(chosen) = dialogs::choose(&app.frame, "Sound output", "Play through", &names, selected) else {
        return;
    };
    let device = chosen.checked_sub(1).and_then(|i| devices.get(i).cloned()).unwrap_or_default();
    {
        let mut state = app.state.borrow_mut();
        state.player.set_device(&device);
        state.settings.output_device = device;
    }
    app.save_settings();
}

/// Looks for players on the network and lets the user pick where songs play.
pub fn play_on(app: &Rc<App>) {
    app.say("Looking for players on your network…");
    let app = Rc::clone(app);
    tasks::spawn(|| shanty_upnp::discover(Duration::from_secs(4)), move |players| choose_player(&app, players));
}

fn choose_player(app: &Rc<App>, players: Vec<Renderer>) {
    let current = app.state.borrow().player.target().map(str::to_owned);
    if players.is_empty() && current.is_none() {
        app.alert(
            "No players were found. They need to support UPnP or DLNA, be on the same network as this computer,              and be allowed through its firewall.",
        );
        return;
    }
    let mut names = vec!["This computer".to_owned()];
    names.extend(players.iter().map(|p| clean(&p.name)));
    let selected = current.as_deref().and_then(|c| players.iter().position(|p| p.name == c)).map_or(0, |i| i + 1);
    let Some(chosen) = dialogs::choose(&app.frame, "Play on", "Play through", &names, selected) else {
        return;
    };
    let Some(renderer) = chosen.checked_sub(1).and_then(|i| players.get(i)).cloned() else {
        let settings = app.state.borrow().settings.clone();
        app.state.borrow_mut().player.use_local(&settings);
        app.say("Playing on this computer");
        app.update_now();
        app.queue_shown_changed();
        return;
    };
    let name = clean(&renderer.name);
    app.say(&format!("Connecting to {name}…"));
    let app = Rc::clone(app);
    tasks::spawn(
        move || RemoteEngine::connect(renderer),
        move |result| match result {
            Ok(engine) => {
                let settings = app.state.borrow().settings.clone();
                app.state.borrow_mut().player.use_remote(engine, &settings);
                app.say(&format!("Playing on {name}"));
                app.update_now();
                app.queue_shown_changed();
            }
            Err(why) => app.alert(&format!("Couldn't play on {name}. {why}")),
        },
    );
}

pub fn sleep_timer(app: &Rc<App>) {
    const MINUTES: [u64; 5] = [15, 30, 45, 60, 90];
    let mut options = vec!["Off".to_owned()];
    options.extend(MINUTES.iter().map(|m| format!("{m} minutes")));
    options.push("At the end of this song".to_owned());
    let selected = match app.state.borrow().player.sleep {
        Sleep::Off => 0,
        Sleep::At(when) => {
            let left = when.saturating_duration_since(Instant::now()).as_secs() / 60;
            MINUTES.iter().position(|m| left < *m).map_or(0, |i| i + 1)
        }
        Sleep::EndOfSong => MINUTES.len() + 1,
    };
    let Some(chosen) = dialogs::choose(&app.frame, "Sleep timer", "Pause after", &options, selected) else {
        return;
    };
    let sleep = match chosen {
        0 => Sleep::Off,
        i if i <= MINUTES.len() => Sleep::At(Instant::now() + Duration::from_secs(MINUTES[i - 1] * 60)),
        _ => Sleep::EndOfSong,
    };
    {
        let mut state = app.state.borrow_mut();
        state.player.sleep = sleep;
        // What was readied to follow must not start by itself.
        state.player.queue_changed();
    }
    app.say(&format!("Sleep timer: {}", options[chosen]));
}
