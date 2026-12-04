//! Work that blocks, such as network requests, run off the UI thread.

use std::{
    any::Any,
    cell::{Cell, RefCell},
    collections::HashMap,
    thread,
};

use wx_utils::post_to_ui;

type Callback = Box<dyn FnOnce(Box<dyn Any>)>;

thread_local! {
    static NEXT: Cell<u64> = const { Cell::new(0) };
    /// Callbacks waiting for their work. They stay on the UI thread, so they may hold widgets.
    static WAITING: RefCell<HashMap<u64, Callback>> = RefCell::new(HashMap::new());
}

/// Runs `work` on its own thread, then `done` with the result on the UI thread.
///
/// Call this from the UI thread.
pub fn spawn<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    let id = NEXT.get() + 1;
    NEXT.set(id);
    WAITING.with_borrow_mut(|waiting| {
        waiting.insert(
            id,
            Box::new(move |result: Box<dyn Any>| {
                if let Ok(result) = result.downcast::<T>() {
                    done(*result);
                }
            }),
        );
    });
    let started = thread::Builder::new().name("task".into()).spawn(move || {
        let result: Box<dyn Any + Send> = Box::new(work());
        post_to_ui(move || {
            // Taken out first, since the callback may start more work.
            if let Some(callback) = WAITING.with_borrow_mut(|waiting| waiting.remove(&id)) {
                callback(result);
            }
        });
    });
    if let Err(error) = started {
        tracing::error!(%error, "couldn't start a background task");
        WAITING.with_borrow_mut(|waiting| waiting.remove(&id));
    }
}
