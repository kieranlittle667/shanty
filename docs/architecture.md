# Shanty architecture

Shanty is a Rust workspace split into five crates.

## Workspace

- [shanty](../crates/shanty): the desktop application and its wxDragon interface.
- [shanty-api](../crates/shanty-api): the Subsonic/OpenSubsonic and Navidrome clients, URL validation, HTTP transport and API models.
- [shanty-core](../crates/shanty-core): audio playback, decoding and buffering, queue management, settings, credentials and file handling.
- [shanty-upnp](../crates/shanty-upnp): finding and controlling UPnP and DLNA players, serving songs to them, and browsing media servers.
- [xtask](../crates/xtask): release packaging and third-party licence notices.

## Finding your way around the application

Within `crates/shanty/src`:

- `main.rs`: start-up, logging and command line options.
- `app.rs`: application state and main window.
- `mac_list.rs`: the main list on macOS.
- `actions.rs`: central list of menu commands, labels and default keyboard shortcuts.
- `source.rs`, `folders.rs`: where music comes from, and browsing, indexing and searching a media server.
- `views.rs`, `items.rs`: browsing and representing server items.
- `commands.rs`, `admin.rs`: commands and server administration.
- `playback.rs`, `media.rs`: playback coordination, system media controls and global shortcuts.
- `servers.rs`, `prefs.rs`: server profiles and user preferences.
- `dialogs.rs`, `text.rs`: dialogs and handling text for display.
- `tasks.rs`: background work.
- `airfoil.rs`: what Airfoil on a Mac shows and controls.
- `update.rs`, `mac_update.rs`: application updates.
- `help.rs`: user guide, credits, settings folder and About dialog.

## Documentation in the app

The build script converts `docs/guide.md` and `docs/credits.md` into HTML and embeds them in the executable. Help writes those pages to the settings folder and opens them in the default browser. Keep both documents usable offline; don't rely on links to other local Markdown files.

When changing a menu or shortcut, check the user guide against `actions.rs` and any platform-specific handling in `app.rs`. Keep API capabilities and limitations in [api.md](api.md).

## Security boundaries

Server authentication and HTTP handling belong in the API crate. Credential storage, configuration and download handling belong in the core crate. Treat server responses as untrusted. See [SECURITY.md](../SECURITY.md) before making changes in these areas.
