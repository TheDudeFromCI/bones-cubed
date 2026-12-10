//! Short notices that fade independently and stack while visible.

use bevy::prelude::*;
use neko_maid::prelude::*;

const LIFETIME: f32 = 1.5;
const FADE: f32 = 0.35;

#[derive(Message)]
pub(crate) struct Toast(pub String);

#[derive(Default)]
pub(crate) struct Toasts(Vec<(String, f32)>);

pub(crate) fn show(
    mut messages: MessageReader<Toast>,
    time: Res<Time>,
    mut active: Local<Toasts>,
    mut toolbar: Single<&mut NekoUITree>,
) {
    let was_visible = !active.0.is_empty();
    for (_, left) in &mut active.0 {
        *left -= time.delta_secs();
    }
    active.0.retain(|(_, left)| *left > 0.0);
    active
        .0
        .extend(messages.read().map(|toast| (toast.0.clone(), LIFETIME)));
    if was_visible || !active.0.is_empty() {
        toolbar.set_var(
            "toasts",
            Value::list(active.0.iter().map(|(text, left)| {
                Value::dict([
                    ("text", Value::from(text.as_str())),
                    ("opacity", Value::from(f64::from((left / FADE).min(1.0)))),
                ])
            })),
        );
    }
}
