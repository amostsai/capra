use gpui_kit::{AsyncApp, Context, WeakEntity, Window};

/// Return false only when the view can no longer receive background results.
pub fn poll_view<T: 'static>(
    view: &WeakEntity<T>,
    cx: &mut AsyncApp,
    update: impl FnOnce(&mut T, &mut Window, &mut Context<T>),
) -> bool {
    if view.upgrade().is_none() {
        return false;
    }
    // update_in also fails while a native nested message loop temporarily
    // borrows App/the window. That is not a terminal view-lifetime event.
    let _ = view.update_in(cx, update);
    true
}
