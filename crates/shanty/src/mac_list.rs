//! The main list on macOS: the system's own table. VoiceOver can move through all of its rows,
//! where the list wxWidgets draws itself only gives it the ones on screen.
//!
//! It offers what `app` uses of quiet-list's `QuietList`, which is the list elsewhere.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use objc2::{class, msg_send, runtime::AnyObject};
use quiet_list::Select;
use wxdragon::{ffi::wxd_Window_t, prelude::*};

/// Rows Page Up and Page Down move through.
const PAGE: usize = 15;
/// A pause this long starts a new search by typing.
const TYPING: Duration = Duration::from_millis(1000);

type Rows = Rc<RefCell<Vec<(String, String)>>>;
type Callback = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
type ReturnHook = Rc<RefCell<Option<Rc<dyn Fn(bool, bool, bool)>>>>;
type KeyHook = Rc<RefCell<Option<Rc<dyn Fn(&WindowEventData) -> bool>>>>;
type Object = *const AnyObject;

fn run(callback: &Callback) {
    let callback = callback.borrow().clone();
    if let Some(callback) = callback {
        callback();
    }
}

#[derive(Clone)]
pub struct MacList {
    control: DataViewCtrl,
    model: Rc<RefCell<CustomDataViewVirtualListModel>>,
    rows: Rows,
    activate: Callback,
    context_menu: Callback,
    space: Callback,
    returned: ReturnHook,
    key_hook: KeyHook,
    typed: Rc<RefCell<(String, Option<Instant>)>>,
    ready: Rc<Cell<bool>>,
}

impl WxWidget for MacList {
    fn handle_ptr(&self) -> *mut wxd_Window_t {
        self.control.handle_ptr()
    }
}

impl MacList {
    pub fn new(parent: &impl WxWidget, name: &str) -> Self {
        let control = DataViewCtrl::builder(parent).with_style(DataViewStyle::Single | DataViewStyle::NoHeader).build();
        control.append_text_column("", 0, 1500, DataViewAlign::Left, DataViewColumnFlags::DefaultNone);
        let rows: Rows = Rows::default();
        let model = CustomDataViewVirtualListModel::new(
            0,
            Rc::clone(&rows),
            |rows: &Rows, row, _| Variant::from_string(rows.borrow().get(row).map_or("", |(_, label)| label.as_str())),
            None::<fn(&Rows, usize, usize, &Variant) -> bool>,
            None::<fn(&Rows, usize, usize) -> Option<DataViewItemAttr>>,
            None::<fn(&Rows, usize, usize) -> bool>,
        );
        control.associate_model(&model);
        let list = Self {
            control,
            model: Rc::new(RefCell::new(model)),
            rows,
            activate: Callback::default(),
            context_menu: Callback::default(),
            space: Callback::default(),
            returned: ReturnHook::default(),
            key_hook: KeyHook::default(),
            typed: Rc::default(),
            ready: Rc::new(Cell::new(true)),
        };
        list.set_name(name);
        list.bind();
        list
    }

    fn bind(&self) {
        let list = self.clone();
        self.control.bind_internal(EventType::KEY_DOWN, move |event| {
            let event = WindowEventData::new(event);
            let WindowEventData::Keyboard(key) = &event else {
                return;
            };
            let hook = list.key_hook.borrow().clone();
            if hook.is_some_and(|hook| hook(&event)) {
                event.skip(false);
                return;
            }
            let code = key.get_key_code().unwrap_or(0);
            let (command, option, shift) = (key.control_down(), key.alt_down(), key.shift_down());
            if code == WXK_WINDOWS_MENU || (code == WXK_F10 && shift && !command && !option) {
                event.skip(false);
                run(&list.context_menu);
                return;
            }
            let plain = !command && !option && !shift;
            if plain && code == WXK_SPACE {
                event.skip(false);
                run(&list.space);
                return;
            }
            // The table only scrolls on these, where Shanty's list moves the selection.
            let moved = plain && list.step(code);
            event.skip(!moved);
        });
        let list = self.clone();
        self.control.bind_internal(EventType::CHAR, move |event| {
            let event = WindowEventData::new(event);
            let WindowEventData::Keyboard(key) = &event else {
                return;
            };
            let typed = key
                .get_unicode_key()
                .and_then(|code| u32::try_from(code).ok())
                .and_then(char::from_u32)
                .filter(|c| !c.is_control() && !('\u{f700}'..='\u{f8ff}').contains(c));
            match typed {
                Some(c) if !key.control_down() && !key.alt_down() => {
                    event.skip(false);
                    list.jump_to(c);
                }
                _ => event.skip(true),
            }
        });
        // The table reports Return as activating a row, with no key press.
        let list = self.clone();
        self.control.on_item_activated(move |_| match return_pressed() {
            Some((command, option, shift)) => {
                let returned = list.returned.borrow().clone();
                if let Some(returned) = returned {
                    returned(command, option, shift);
                }
            }
            None => run(&list.activate),
        });
        let list = self.clone();
        self.control.on_item_context_menu(move |_| run(&list.context_menu));
    }

    pub fn on_key_down(&self, hook: impl Fn(&WindowEventData) -> bool + 'static) {
        *self.key_hook.borrow_mut() = Some(Rc::new(hook));
    }

    /// Runs `pressed` for Return, with whether Command, Option and Shift are down.
    pub fn on_return(&self, pressed: impl Fn(bool, bool, bool) + 'static) {
        *self.returned.borrow_mut() = Some(Rc::new(pressed));
    }

    pub fn on_space(&self, pressed: impl Fn() + 'static) {
        *self.space.borrow_mut() = Some(Rc::new(pressed));
    }

    pub fn on_activate(&self, activate: impl Fn() + 'static) {
        *self.activate.borrow_mut() = Some(Rc::new(activate));
    }

    pub fn on_context_menu(&self, show: impl Fn() + 'static) {
        *self.context_menu.borrow_mut() = Some(Rc::new(show));
    }

    pub fn popup_menu(&self, menu: &mut Menu) {
        self.control.popup_menu(menu, None);
    }

    pub fn set_name(&self, name: &str) {
        self.control.set_accessibility_label(name);
        // The table VoiceOver reads is inside the scrolling view that wxWidgets hands out.
        let Ok(name) = std::ffi::CString::new(name) else { return };
        let view: Object = self.control.get_handle().cast_const().cast();
        if view.is_null() || !self.ready.get() {
            return;
        }
        // SAFETY: `view` is the live control's NSScrollView, used on the main thread.
        unsafe {
            let table: Object = msg_send![view, documentView];
            if !table.is_null() {
                let label: Object = msg_send![class!(NSString), stringWithUTF8String: name.as_ptr()];
                let () = msg_send![table, setAccessibilityLabel: label];
            }
        }
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.control.get_selected_row().filter(|row| *row < self.rows.borrow().len())
    }

    pub fn selected(&self) -> Option<String> {
        let index = self.selected_index()?;
        self.rows.borrow().get(index).map(|(key, _)| key.clone())
    }

    pub fn selected_label(&self) -> Option<String> {
        let index = self.selected_index()?;
        self.rows.borrow().get(index).map(|(_, label)| label.clone())
    }

    fn position(&self, key: &str) -> Option<usize> {
        self.rows.borrow().iter().position(|(k, _)| k == key)
    }

    fn select_index(&self, index: usize) {
        self.control.select_row(index);
        if let Some(item) = self.control.get_selection() {
            self.control.set_current_item(&item);
            self.control.ensure_visible(&item);
        }
    }

    pub fn select(&self, key: Option<&String>) {
        match key.and_then(|key| self.position(key)) {
            Some(index) => self.select_index(index),
            None => self.control.unselect_all(),
        }
    }

    pub fn update_labelled(&self, rows: Vec<(String, String)>, select: Select<String>) {
        let previous = self.selected_index();
        let previous_key = self.selected();
        let same_rows = {
            let old = self.rows.borrow();
            old.len() == rows.len() && old.iter().zip(&rows).all(|(a, b)| a.0 == b.0)
        };
        // Rows that stay put are only redrawn if they changed, so VoiceOver isn't interrupted.
        if same_rows && select != Select::Start {
            let changed: Vec<usize> = {
                let old = self.rows.borrow();
                (0..rows.len()).filter(|&row| old[row].1 != rows[row].1).collect()
            };
            *self.rows.borrow_mut() = rows;
            for row in changed {
                self.model.borrow().row_changed(row);
            }
        } else {
            let length = rows.len();
            *self.rows.borrow_mut() = rows;
            self.model.borrow_mut().reset(length);
        }
        let last = self.rows.borrow().len().checked_sub(1);
        let Some(last) = last else { return };
        let target = match select {
            Select::Start => 0,
            Select::Key(key) => self.position(&key).unwrap_or(0),
            Select::Keep => previous_key
                .and_then(|key| self.position(&key))
                .unwrap_or_else(|| previous.map_or(0, |index| index.min(last))),
        };
        if self.selected_index() != Some(target) {
            self.select_index(target);
        }
    }

    /// Moves the selection for Home, End, Page Up or Page Down. Returns whether `code` is one.
    fn step(&self, code: i32) -> bool {
        let Some(last) = self.rows.borrow().len().checked_sub(1) else {
            return false;
        };
        let current = self.selected_index().unwrap_or(0);
        let target = match code {
            WXK_HOME => 0,
            WXK_END => last,
            WXK_PAGEUP => current.saturating_sub(PAGE),
            WXK_PAGEDOWN => (current + PAGE).min(last),
            _ => return false,
        };
        self.select_index(target);
        true
    }

    /// Selects the next row starting with what has been typed.
    fn jump_to(&self, c: char) {
        let (wanted, fresh) = {
            let mut typed = self.typed.borrow_mut();
            let fresh = typed.1.is_none_or(|at| at.elapsed() > TYPING);
            if fresh {
                typed.0.clear();
            }
            typed.0.extend(c.to_lowercase());
            typed.1 = Some(Instant::now());
            (typed.0.clone(), fresh)
        };
        let found = {
            let rows = self.rows.borrow();
            let current = self.selected_index().unwrap_or(0);
            // A new search moves on from this row; more letters may keep to it.
            let from = current + usize::from(fresh);
            (0..rows.len())
                .map(|offset| (from + offset) % rows.len())
                .find(|&row| rows[row].1.to_lowercase().starts_with(&wanted))
        };
        if let Some(row) = found {
            self.select_index(row);
        }
    }
}

/// Which of Command, Option and Shift are down, if Return is being pressed.
fn return_pressed() -> Option<(bool, bool, bool)> {
    const KEY_DOWN: usize = 10;
    const SHIFT: usize = 1 << 17;
    const OPTION: usize = 1 << 19;
    const COMMAND: usize = 1 << 20;
    // SAFETY: asks the running application for its current event, on the main thread.
    unsafe {
        let app: Object = msg_send![class!(NSApplication), sharedApplication];
        let event: Object = msg_send![app, currentEvent];
        if event.is_null() {
            return None;
        }
        let kind: usize = msg_send![event, type];
        if kind != KEY_DOWN {
            return None;
        }
        let code: u16 = msg_send![event, keyCode];
        let flags: usize = msg_send![event, modifierFlags];
        // Return, and Enter on a number pad.
        (code == 36 || code == 76).then_some((flags & COMMAND != 0, flags & OPTION != 0, flags & SHIFT != 0))
    }
}
