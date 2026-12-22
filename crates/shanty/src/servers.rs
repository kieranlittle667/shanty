//! Adding, changing and choosing servers. Passwords and keys go to the system's credential
//! store, never into the settings file.

use std::rc::Rc;

use shanty_api::{ServerUrl, native::Native};
use shanty_core::{
    config::{AuthKind, Server, new_id},
    secrets,
};

use crate::{
    admin::auth_choice,
    app::App,
    commands::background,
    dialogs::{self, check, form, secret, text},
    text::clean,
};

pub fn manage(app: &Rc<App>) {
    let (servers, active) = {
        let state = app.state.borrow();
        (state.settings.servers.clone(), state.settings.active().map(|s| s.id.clone()))
    };
    if servers.is_empty() {
        add_menu(app);
        return;
    }
    let mut names: Vec<String> = servers
        .iter()
        .map(|s| {
            let mark = if Some(&s.id) == active.as_ref() { ", in use" } else { "" };
            clean(&format!("{}, {}{mark}", s.name, s.url))
        })
        .collect();
    names.push("Add a server…".into());
    let selected = servers.iter().position(|s| Some(&s.id) == active.as_ref()).unwrap_or(0);
    let Some(chosen) = dialogs::choose(&app.frame, "Servers", "Server", &names, selected) else {
        return;
    };
    let Some(server) = servers.get(chosen).cloned() else {
        add_menu(app);
        return;
    };
    let options = ["Connect", "Edit…", "Remove"].map(str::to_owned);
    match dialogs::choose(&app.frame, &clean(&server.name), "What to do", &options, 0) {
        Some(0) => {
            app.state.borrow_mut().settings.active_server = server.id;
            app.save_settings();
            app.connect();
        }
        Some(1) => edit(app, Some(server)),
        Some(2) => remove(app, &server),
        _ => {}
    }
}

fn add_menu(app: &Rc<App>) {
    let options = ["Sign in to a server…", "Set up a brand new Navidrome server…"].map(str::to_owned);
    match dialogs::choose(&app.frame, "Add a server", "What to do", &options, 0) {
        Some(0) => edit(app, None),
        Some(1) => first_admin(app),
        _ => {}
    }
}

fn remove(app: &Rc<App>, server: &Server) {
    let question = format!("Remove {} from Shanty? Nothing on the server changes.", server.name);
    if !dialogs::confirm(&app.frame, clean(&question), "Shanty") {
        return;
    }
    if let Err(error) = secrets::forget(&server.id) {
        app.alert(&format!("Couldn't remove the saved password: {error}"));
    }
    let was_active = {
        let mut state = app.state.borrow_mut();
        let was_active = state.settings.active().is_some_and(|s| s.id == server.id);
        state.settings.servers.retain(|s| s.id != server.id);
        was_active
    };
    app.save_settings();
    if was_active {
        app.connect();
    }
    app.say("Server removed");
}

/// Edits `existing`, or adds a server. What was typed is kept if something needs correcting.
fn edit(app: &Rc<App>, existing: Option<Server>) {
    let is_new = existing.is_none();
    let original = existing.clone();
    let mut server = existing.unwrap_or_else(|| Server { id: new_id(), ..Server::default() });
    loop {
        let secret_label =
            if is_new { "&Password or API key" } else { "&Password or API key (empty to keep the saved one)" };
        let Some(answers) = form(
            &app.frame,
            if is_new { "Add a server" } else { "Edit server" },
            vec![
                text("&Name for this server", server.name.clone()),
                text("&Address, such as music.example.com", server.url.clone()),
                auth_choice(server.auth),
                text("&User name (not needed with an API key)", server.username.clone()),
                secret(secret_label),
                check(
                    "Allow an unen&crypted connection (others on the network could read your music and sign-in)",
                    server.allow_insecure,
                ),
            ],
        ) else {
            return;
        };
        server.name = answers.trimmed(0);
        server.url = answers.trimmed(1);
        server.auth = match answers.chosen(2) {
            1 => AuthKind::ApiKey,
            2 => AuthKind::LegacyPassword,
            _ => AuthKind::Token,
        };
        server.username = answers.trimmed(3);
        let entered = answers.text(4);
        server.allow_insecure = answers.checked(5);

        let url = match ServerUrl::parse(&server.url, server.allow_insecure) {
            Ok(url) => url,
            Err(error) => {
                app.alert(&error.to_string());
                continue;
            }
        };
        if server.auth != AuthKind::ApiKey && server.username.is_empty() {
            app.alert("Enter a user name.");
            continue;
        }
        // A saved password must not follow an edit to a different server.
        let elsewhere = original.as_ref().is_some_and(|o| {
            ServerUrl::parse(&o.url, o.allow_insecure).map_or(true, |old| old.as_str() != url.as_str())
        });
        let moved = elsewhere || original.as_ref().is_some_and(|o| o.auth != server.auth);
        if entered.is_empty() && (is_new || moved) {
            app.alert("Enter the password or API key. It is needed again when the address or sign-in method changes.");
            continue;
        }
        if elsewhere {
            // The library chosen was one of the other server's.
            server.library.clear();
        }
        server.url = url.as_str().to_owned();
        if server.name.is_empty() {
            server.name = url.host().to_owned();
        }
        if !entered.is_empty()
            && let Err(error) = secrets::store(&server.id, &entered)
        {
            app.alert(&format!("Couldn't save the password in the system's credential store: {error}"));
            return;
        }
        break;
    }
    store(app, server);
}

fn store(app: &Rc<App>, server: Server) {
    {
        let mut state = app.state.borrow_mut();
        state.settings.active_server.clone_from(&server.id);
        match state.settings.servers.iter_mut().find(|s| s.id == server.id) {
            Some(slot) => *slot = server,
            None => state.settings.servers.push(server),
        }
    }
    app.save_settings();
    app.connect();
}

/// Creates the first administrator of a Navidrome that has no users yet.
fn first_admin(app: &Rc<App>) {
    let Some(answers) = form(
        &app.frame,
        "Set up a new Navidrome server",
        vec![
            text("&Address", ""),
            text("&User name for the administrator", "admin"),
            secret("&Password"),
            secret("Password a&gain"),
            check("Allow an unen&crypted connection", false),
        ],
    ) else {
        return;
    };
    let url = match ServerUrl::parse(&answers.trimmed(0), answers.checked(4)) {
        Ok(url) => url,
        Err(error) => return app.alert(&error.to_string()),
    };
    let (username, password) = (answers.trimmed(1), answers.text(2));
    if username.is_empty() || password.is_empty() || password != answers.text(3) {
        return app.alert("Enter a user name, and the same password twice.");
    }
    let server = Server {
        id: new_id(),
        name: url.host().to_owned(),
        url: url.as_str().to_owned(),
        username: username.clone(),
        auth: AuthKind::Token,
        allow_insecure: answers.checked(4),
        library: String::new(),
    };
    let id = server.id.clone();
    background(
        app,
        "Creating the administrator",
        move || {
            Native::create_admin(url, &username, &password)?;
            Ok(secrets::store(&id, &password))
        },
        move |app, stored| match stored {
            Ok(()) => store(app, server),
            Err(error) => app.alert(&format!("The account was created, but the password couldn't be saved: {error}")),
        },
    );
}
