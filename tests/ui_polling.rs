#![cfg(feature = "ui-test-support")]
extern crate gpui_kit as gpui;
use gpui::{div, Context, IntoElement, Render, TestAppContext, Window};
#[path = "../src/ui/polling.rs"]
mod polling;

struct View {
    completions: usize,
}
impl Render for View {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[gpui::test]
fn temporary_window_unavailability_does_not_end_completion_polling(cx: &mut TestAppContext) {
    let window = cx.add_window(|_, _| View { completions: 0 });
    let view = window.root(cx).unwrap();
    let weak = view.downgrade();
    let mut async_cx = cx.to_async();
    window
        .update(cx, |_, _, _| {
            // A nested Windows message loop can run a timer while App/window is borrowed.
            assert!(
                polling::poll_view(&weak, &mut async_cx, |view, _, _| {
                    view.completions += 1;
                }),
                "a transient unavailable window must not terminate polling"
            );
        })
        .unwrap();
    assert_eq!(view.read_with(cx, |view, _| view.completions), 0);
    assert!(polling::poll_view(&weak, &mut async_cx, |view, _, _| {
        view.completions += 1;
    }));
    assert_eq!(view.read_with(cx, |view, _| view.completions), 1);
}
