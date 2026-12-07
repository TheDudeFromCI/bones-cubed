//! `Ctrl+S`, and the save indicator at the bottom of the screen.

use bevy::platform::collections::HashSet;
use bevy::prelude::*;
use bones_cubed::sqlite::{RequestId, SqliteWorld, Unsaved, WorldFileEvent};
use neko_maid::prelude::*;

use crate::document::Editor;
use crate::options::Options;

/// How long "Saved" stays before it fades.
const SAVED_FOR: f32 = 2.5;
/// How long the fade takes.
const FADE_FOR: f32 = 0.75;
/// How long a save error stays.
const FAILED_FOR: f32 = 8.0;

#[derive(Debug, Clone, PartialEq, Default)]
enum State {
    #[default]
    Hidden,
    Saving,
    /// Seconds since everything was saved.
    Saved(f32),
    /// The error, and seconds since it was reported.
    Failed(String, f32),
}

/// What the indicator shows, and the saves asked for with `Ctrl+S`.
#[derive(Resource, Default)]
pub(crate) struct SaveIndicator {
    state: State,
    requests: HashSet<RequestId>,
}

impl SaveIndicator {
    /// Moves to the next state. `dirty`: chunks, actors, settings or
    /// deletions wait for a save. `saving`: a save is queued or running.
    /// `requested`: a save asked for with `Ctrl+S` has not finished.
    fn update(&mut self, auto_save: bool, dirty: bool, saving: bool, requested: bool, delta: f32) {
        // Without auto-save, only saves asked for show the indicator.
        let working = requested || (auto_save && (dirty || saving));
        self.state = match std::mem::take(&mut self.state) {
            // An error stays readable, even while auto-save retries.
            State::Failed(error, time) if time + delta < FAILED_FOR => {
                State::Failed(error, time + delta)
            }
            _ if working => State::Saving,
            State::Saving => State::Saved(0.0),
            State::Saved(time) if time + delta < SAVED_FOR + FADE_FOR => State::Saved(time + delta),
            _ => State::Hidden,
        };
    }

    /// Records a failed save.
    fn failed(&mut self, error: String) {
        self.state = State::Failed(error, 0.0);
    }

    fn show(&self, tree: &mut NekoUITree) {
        let (state, text, opacity) = match &self.state {
            State::Hidden => ("", String::new(), 0.0),
            State::Saving => ("saving", "Saving".into(), 1.0),
            State::Saved(time) => (
                "saved",
                "Saved".into(),
                (1.0 - (time - SAVED_FOR) / FADE_FOR).clamp(0.0, 1.0),
            ),
            State::Failed(error, _) => ("failed", format!("Save failed: {error}"), 1.0),
        };
        tree.set_var("save-state", state);
        tree.set_var("save-text", text);
        tree.set_var("save-opacity", opacity);
    }
}

/// Saves the open world on `Ctrl+S`, reads its save results, and updates
/// the indicator.
#[allow(clippy::too_many_arguments, reason = "Bevy system parameters")]
pub(crate) fn track_saves(
    mut indicator: ResMut<SaveIndicator>,
    editor: Res<Editor>,
    options: Res<Options>,
    keys: Res<ButtonInput<KeyCode>>,
    mut buttons: MessageReader<NekoEvent>,
    time: Res<Time>,
    mut files: Query<&mut SqliteWorld>,
    unsaved: Query<(), With<Unsaved>>,
    mut toolbar: Single<&mut NekoUITree>,
) {
    // While a world opens or closes, the document reads its events.
    let file = editor
        .idle_world()
        .and_then(|root| files.get_mut(root).ok());
    let Some(mut file) = file else {
        if indicator.state != State::Hidden || !indicator.requests.is_empty() {
            *indicator = SaveIndicator::default();
            indicator.show(&mut toolbar);
        }
        return;
    };

    let ctrl = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let button = buttons
        .read()
        .any(|event| event.value.as_str() == Some("save"));
    if button || (ctrl && keys.just_pressed(KeyCode::KeyS)) {
        let world = file.save_world();
        let actors = file.save_actors();
        indicator.requests.extend([world, actors]);
    }

    while let Some(event) = file.poll() {
        match event {
            WorldFileEvent::Saved(id, result) => {
                indicator.requests.remove(&id);
                if let Err(error) = result {
                    error!("Could not save the world: {error}");
                    indicator.failed(error.to_string());
                }
            }
            WorldFileEvent::FixedActorFailed(_, error) => {
                warn!("A fixed actor could not be restored: {error}");
            }
            _ => {}
        }
    }

    let dirty = !unsaved.is_empty() || file.has_unsaved_changes();
    let before = indicator.state.clone();
    let requested = !indicator.requests.is_empty();
    indicator.update(
        options.auto_save,
        dirty,
        file.is_saving(),
        requested,
        time.delta_secs(),
    );
    if indicator.state != before || matches!(indicator.state, State::Saved(_)) {
        indicator.show(&mut toolbar);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames of `(dirty, saving, requested)`.
    fn states(
        indicator: &mut SaveIndicator,
        auto_save: bool,
        frames: &[(bool, bool, bool)],
    ) -> Vec<&'static str> {
        frames
            .iter()
            .map(|&(dirty, saving, requested)| {
                indicator.update(auto_save, dirty, saving, requested, 0.1);
                match indicator.state {
                    State::Hidden => "hidden",
                    State::Saving => "saving",
                    State::Saved(_) => "saved",
                    State::Failed(..) => "failed",
                }
            })
            .collect()
    }

    #[test]
    fn auto_save_shows_every_change_until_it_is_saved() {
        let mut indicator = SaveIndicator::default();
        assert_eq!(
            states(
                &mut indicator,
                true,
                &[
                    (false, false, false),
                    (true, false, false),
                    (true, true, false),
                    (false, true, false),
                    (false, false, false),
                    (true, false, false),
                    (false, false, false),
                ]
            ),
            [
                "hidden", "saving", "saving", "saving", "saved", "saving", "saved"
            ]
        );
        // Saved fades, then hides.
        let frames = ((SAVED_FOR + FADE_FOR) / 0.1) as usize + 1;
        let last = states(&mut indicator, true, &vec![(false, false, false); frames]);
        assert_eq!(last.first(), Some(&"saved"));
        assert_eq!(last.last(), Some(&"hidden"));
    }

    #[test]
    fn without_auto_save_only_requested_saves_show() {
        let mut indicator = SaveIndicator::default();
        assert_eq!(
            states(
                &mut indicator,
                false,
                &[
                    (true, false, false),
                    (true, true, false),
                    (true, false, true),
                    (false, true, true),
                    (false, false, false),
                ]
            ),
            ["hidden", "hidden", "saving", "saving", "saved"]
        );
    }

    #[test]
    fn errors_stay_while_auto_save_retries() {
        let mut indicator = SaveIndicator::default();
        indicator.failed("disk full".into());
        let frames = (FAILED_FOR / 0.1) as usize + 1;
        let shown = states(&mut indicator, true, &vec![(true, true, false); frames]);
        assert_eq!(shown.first(), Some(&"failed"));
        assert_eq!(shown.last(), Some(&"saving"));
    }
}
