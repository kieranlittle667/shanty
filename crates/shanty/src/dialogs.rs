//! The few dialog shapes everything is built from: a form, a choice and a text window. All use
//! native controls, labelled so screen readers name them.

use wx_utils::{add_ok_cancel_footer, build_ok_cancel_buttons, dialog_padding, form::Form};
use wxdragon::prelude::*;

pub use wx_utils::{confirm, show_error, show_text};

/// One question in a form.
pub enum Field {
    Text {
        label: &'static str,
        value: String,
    },
    /// Text spoken as a password and not echoed.
    Secret {
        label: &'static str,
    },
    Check {
        label: &'static str,
        value: bool,
    },
    Choice {
        label: &'static str,
        options: Vec<String>,
        selected: usize,
    },
}

pub fn text(label: &'static str, value: impl Into<String>) -> Field {
    Field::Text { label, value: value.into() }
}

pub fn secret(label: &'static str) -> Field {
    Field::Secret { label }
}

pub fn check(label: &'static str, value: bool) -> Field {
    Field::Check { label, value }
}

pub fn choice(label: &'static str, options: &[&str], selected: usize) -> Field {
    Field::Choice { label, options: options.iter().map(|o| (*o).to_owned()).collect(), selected }
}

/// An answer, in the order the fields were given.
#[derive(Debug, Clone)]
pub enum Value {
    Text(String),
    Check(bool),
    Choice(usize),
}

#[derive(Debug)]
pub struct Answers(Vec<Value>);

impl Answers {
    pub fn text(&self, index: usize) -> String {
        match self.0.get(index) {
            Some(Value::Text(t)) => t.clone(),
            _ => String::new(),
        }
    }

    /// Text with the spaces around it removed.
    pub fn trimmed(&self, index: usize) -> String {
        self.text(index).trim().to_owned()
    }

    pub fn checked(&self, index: usize) -> bool {
        matches!(self.0.get(index), Some(Value::Check(true)))
    }

    pub fn chosen(&self, index: usize) -> usize {
        match self.0.get(index) {
            Some(Value::Choice(i)) => *i,
            _ => 0,
        }
    }
}

#[derive(Clone, Copy)]
enum Control {
    Text(TextCtrl),
    Check(CheckBox),
    Choice(Choice),
}

/// Asks for several things at once. `None` if cancelled.
pub fn form(parent: &dyn WxWidget, title: &str, fields: Vec<Field>) -> Option<Answers> {
    let dialog = Dialog::builder(parent, title).build();
    let layout = Form::new(dialog);
    let width = dialog.from_dip(Size::new(360, -1));
    let controls: Vec<Control> =
        fields
            .into_iter()
            .map(|field| match field {
                Field::Text { label, value } => Control::Text(layout.labeled(label, |p| {
                    let control = TextCtrl::builder(p).with_value(&value).with_size(width).build();
                    control.set_name(&label.replace('&', ""));
                    control
                })),
                Field::Secret { label } => Control::Text(layout.labeled(label, |p| {
                    TextCtrl::builder(p).with_style(TextCtrlStyle::Password).with_size(width).build()
                })),
                Field::Check { label, value } => {
                    let control = layout.check_box(label);
                    control.set_value(value);
                    Control::Check(control)
                }
                Field::Choice { label, options, selected } => Control::Choice(layout.labeled(label, |p| {
                    let control = Choice::builder(p).build();
                    for option in &options {
                        control.append(option);
                    }
                    if !options.is_empty() {
                        control.set_selection(selected.min(options.len() - 1) as u32);
                    }
                    control
                })),
            })
            .collect();
    let (ok, cancel) = build_ok_cancel_buttons(&dialog, "OK");
    add_ok_cancel_footer(layout.sizer(), ok, cancel);
    dialog.set_sizer_and_fit(layout.sizer(), true);
    dialog.centre();
    match controls.first() {
        Some(Control::Text(c)) => c.set_focus(),
        Some(Control::Check(c)) => c.set_focus(),
        Some(Control::Choice(c)) => c.set_focus(),
        None => {}
    }
    let answers = (dialog.show_modal() == ID_OK).then(|| {
        Answers(
            controls
                .iter()
                .map(|control| match control {
                    Control::Text(c) => Value::Text(c.get_value()),
                    Control::Check(c) => Value::Check(c.is_checked()),
                    Control::Choice(c) => Value::Choice(c.get_selection().unwrap_or(0) as usize),
                })
                .collect(),
        )
    });
    dialog.destroy();
    answers
}

/// One line of text. `None` if cancelled or left empty.
pub fn ask_text(parent: &dyn WxWidget, title: &str, label: &'static str, value: &str) -> Option<String> {
    form(parent, title, vec![text(label, value)]).map(|a| a.trimmed(0)).filter(|t| !t.is_empty())
}

/// Home and End only scroll a list box on a Mac, so this moves the selection too. Returns the row
/// it moved to. Let the key through afterwards, so that the list scrolls there.
pub fn move_to_end(list: &ListBox, code: i32) -> Option<u32> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let last = list.get_count().checked_sub(1)?;
    let row = match code {
        WXK_HOME => 0,
        WXK_END => last,
        _ => return None,
    };
    list.set_selection(row, true);
    Some(row)
}

/// [`move_to_end`] for a list box with nothing else to do about its keys.
pub fn home_and_end(list: ListBox) {
    list.bind_internal(EventType::KEY_DOWN, move |event| {
        let data = WindowEventData::new(event);
        if let WindowEventData::Keyboard(key) = &data {
            move_to_end(&list, key.get_key_code().unwrap_or(0));
        }
        data.skip(true);
    });
}

/// Picks one of a list. `None` if cancelled.
pub fn choose(parent: &dyn WxWidget, title: &str, label: &str, options: &[String], selected: usize) -> Option<usize> {
    if options.is_empty() {
        return None;
    }
    let dialog = Dialog::builder(parent, title).build();
    let padding = dialog_padding(&dialog);
    let heading = StaticText::builder(&dialog).with_label(label).build();
    let list = ListBox::builder(&dialog).with_size(dialog.from_dip(Size::new(420, 260))).build();
    for option in options {
        list.append(option);
    }
    list.set_selection(selected.min(options.len() - 1) as u32, true);
    home_and_end(list);
    let (ok, cancel) = build_ok_cancel_buttons(&dialog, "OK");
    ok.set_default();
    let content = BoxSizer::builder(Orientation::Vertical).build();
    content.add(&heading, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, padding);
    content.add(&list, 1, SizerFlag::Expand | SizerFlag::All, padding);
    add_ok_cancel_footer(content, ok, cancel);
    list.on_item_double_clicked(move |_| dialog.end_modal(ID_OK));
    dialog.set_sizer_and_fit(content, true);
    dialog.centre();
    list.set_focus();
    let chosen = (dialog.show_modal() == ID_OK).then(|| list.get_selection().map(|i| i as usize)).flatten();
    dialog.destroy();
    chosen
}
