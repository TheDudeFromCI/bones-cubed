//! Queue edits per world, wait for their chunks, and keep undo history.

use std::collections::VecDeque;

use bevy::ecs::component::Mutable;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bones_cubed_block::asset::Block;
use bones_cubed_world::builtin::BuiltinContent;
use bones_cubed_world::fixed_actor::FixedActorTypes;
use bones_cubed_world::pos::ChunkPos;
use bones_cubed_world::world::BWorld;

use crate::change::ChangeSet;
use crate::edit::{Edit, EditContext};
use crate::shape::BlockBox;
use crate::writer::{EditParams, EditWriter};

/// Undo history keeps this many entries unless set otherwise.
pub const DEFAULT_HISTORY_LIMIT: usize = 256;

/// Identifies a queued edit, undo or redo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EditId(u64);

/// Where an [`EditQueue`]'s history stands. Compare two states to tell
/// whether a world changed since: undoing back to a saved state gives that
/// state again, and every other change gives a new one. See
/// [`EditQueue::history_state`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct HistoryState {
    /// The newest undo entry, or, with none, the newest one dropped or
    /// forgotten (`0` for none).
    top: u64,
    /// Changes made while the queue kept no history.
    untracked: u64,
}

/// What a finished edit, undo or redo changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EditSummary {
    /// Blocks, fixed actors and chunks that changed.
    pub changed: usize,
    /// Writes skipped because their chunk could not be loaded or created.
    pub clipped: usize,
}

/// Reported by [`EditQueue::poll`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditEvent {
    /// An edit ran. If it changed anything, it is the newest undo entry.
    Applied(EditId, EditSummary),
    /// The newest undo entry was undone and can be redone.
    Undone(EditId, EditSummary),
    /// The newest redo entry was redone and can be undone again.
    Redone(EditId, EditSummary),
    /// An undo ran with no history to undo.
    NothingToUndo(EditId),
    /// A redo ran with nothing to redo.
    NothingToRedo(EditId),
    /// An edit or history action failed without changing the world.
    Failed(EditId, String),
}

/// Loads or creates chunks for edits that need them, such as a world file.
/// Add it to an app with [`EditAppExt::add_chunk_source`].
///
/// Without a chunk source on the world entity, edits only write to chunks
/// that are already loaded, and clip the rest.
pub trait ChunkSource: Component<Mutability = Mutable> {
    /// Whether the chunk can be loaded or created. Writes to chunks that
    /// cannot are clipped.
    fn can_provide(&self, pos: ChunkPos) -> bool;

    /// Starts loading or creating the chunk. Called once per chunk an edit
    /// waits for.
    fn request(&mut self, pos: ChunkPos);

    /// Whether a requested chunk is still on its way. A chunk that is neither
    /// pending nor loaded failed, and is clipped.
    fn is_pending(&self, pos: ChunkPos) -> bool;
}

/// Adds chunk sources to an app.
pub trait EditAppExt {
    /// Lets edit queues on worlds with an `S` component load and create the
    /// chunks their edits need.
    fn add_chunk_source<S: ChunkSource>(&mut self) -> &mut Self;
}

impl EditAppExt for App {
    fn add_chunk_source<S: ChunkSource>(&mut self) -> &mut Self {
        self.add_systems(
            Update,
            request_chunks::<S>.in_set(crate::EditSystems::RequestChunks),
        )
    }
}

/// An undoable edit to the ECS world, such as adding or deleting a chunk.
///
/// After making a change, retain enough state for the next call to reverse it.
/// Return `Ok(false)` for a no-op, or an error if the edit could not be
/// applied.
pub trait WorldEdit: Send + Sync + 'static {
    fn toggle(&mut self, ecs: &mut World, world: Entity) -> Result<bool, String>;
}

enum History {
    Cells(ChangeSet),
    World(Box<dyn WorldEdit>),
}

#[derive(Clone, Copy)]
enum Direction {
    Apply,
    Undo(u64),
    Redo(u64),
}

enum Work {
    Edit(Box<dyn Edit>),
    World(Box<dyn WorldEdit>),
    Undo,
    Redo,
}

enum Ready {
    Edit(Box<dyn Edit>),
    Undo(u64, ChangeSet),
    Redo(u64, ChangeSet),
    World(Box<dyn WorldEdit>, Direction),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChunkState {
    /// Not asked for yet.
    New,
    /// Asked for from the chunk source.
    Pending,
    /// Could not be loaded or created: writes to it are clipped.
    Unavailable,
}

struct Active {
    id: EditId,
    work: Ready,
    chunks: HashMap<ChunkPos, ChunkState>,
}

/// Edits waiting for a world, and its undo history. Insert it on a
/// [`BWorld`] entity.
///
/// Edits, undos and redos run one per frame, in the order they were queued.
/// Each waits until every chunk it needs is loaded, or known to be
/// unavailable; later work never overtakes it.
#[derive(Component)]
pub struct EditQueue {
    queue: VecDeque<(EditId, Work)>,
    active: Option<Active>,
    /// Undo entries, each with its serial number.
    undo: VecDeque<(u64, History)>,
    redo: Vec<(u64, History)>,
    history_limit: usize,
    /// The serial number of the next undo entry. Starts at `1`.
    next_serial: u64,
    /// The serial number the history stands at when the undo list is
    /// empty: the newest entry dropped or forgotten, or `0`.
    base: u64,
    /// Edits that changed something while the history limit was `0`.
    untracked: u64,
    air: Option<Handle<Block>>,
    limit: Option<BlockBox>,
    events: VecDeque<EditEvent>,
    next_id: u64,
    /// A chunk source handled this queue this frame.
    sourced: bool,
}

impl Default for EditQueue {
    fn default() -> Self {
        Self {
            queue: VecDeque::new(),
            active: None,
            undo: VecDeque::new(),
            redo: Vec::new(),
            history_limit: DEFAULT_HISTORY_LIMIT,
            next_serial: 1,
            base: 0,
            untracked: 0,
            air: None,
            limit: None,
            events: VecDeque::new(),
            next_id: 0,
            sourced: false,
        }
    }
}

impl EditQueue {
    /// Uses this air block for fixed actor footprints instead of the built-in
    /// `<block:bones3:air>`.
    pub fn with_air(mut self, air: Handle<Block>) -> Self {
        self.air = Some(air);
        self
    }

    /// Only lets edits write inside `limit`. See [`Self::set_limit`].
    pub fn with_limit(mut self, limit: BlockBox) -> Self {
        self.limit = Some(limit);
        self
    }

    /// The box edits may write in, if any.
    pub fn limit(&self) -> Option<BlockBox> {
        self.limit
    }

    /// Sets or clears the box edits may write in. Edits that run after this
    /// clip block writes outside the box, and refuse fixed actors whose
    /// footprint is not all inside it. Undo and redo write back history as
    /// it was, ignoring the limit.
    pub fn set_limit(&mut self, limit: Option<BlockBox>) {
        self.limit = limit;
    }

    /// Queues an edit. Running it clears the redo history.
    pub fn push(&mut self, edit: impl Edit) -> EditId {
        self.push_boxed(Box::new(edit))
    }

    /// Queues a boxed edit.
    pub fn push_boxed(&mut self, edit: Box<dyn Edit>) -> EditId {
        self.enqueue(Work::Edit(edit))
    }

    /// Queues an edit which operates directly on the ECS world.
    pub fn push_world(&mut self, edit: impl WorldEdit) -> EditId {
        self.enqueue(Work::World(Box::new(edit)))
    }

    /// Queues undoing the newest undo entry at the time the undo runs, after
    /// everything queued before it. Cell edits load affected chunks first.
    pub fn undo(&mut self) -> EditId {
        self.enqueue(Work::Undo)
    }

    /// Queues redoing the newest undone entry.
    pub fn redo(&mut self) -> EditId {
        self.enqueue(Work::Redo)
    }

    /// The number of entries that can be undone, not counting queued work.
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    /// The number of entries that can be redone, not counting queued work.
    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    /// The most undo entries kept. Older entries are dropped.
    pub fn history_limit(&self) -> usize {
        self.history_limit
    }

    /// Sets the most undo entries kept, dropping the oldest ones if needed.
    pub fn set_history_limit(&mut self, limit: usize) {
        self.history_limit = limit;
        while self.undo.len() > limit {
            self.drop_oldest();
        }
    }

    /// Where the history stands now. Keep the state when a world is saved,
    /// and compare it later to tell whether the world has changed since:
    /// an edit that changes something, an undo or a redo gives a new state,
    /// and undoing or redoing back gives the old one. Queued work that has
    /// not run yet does not count.
    pub fn history_state(&self) -> HistoryState {
        HistoryState {
            top: self.undo.back().map_or(self.base, |(serial, _)| *serial),
            untracked: self.untracked,
        }
    }

    /// Forgets every undo and redo entry. The [`HistoryState`] stays the
    /// same.
    pub fn clear_history(&mut self) {
        self.base = self.history_state().top;
        self.undo.clear();
        self.redo.clear();
    }

    /// Whether nothing is queued or waiting.
    pub fn is_idle(&self) -> bool {
        self.queue.is_empty() && self.active.is_none()
    }

    /// Chunks the running edit is still waiting for.
    pub fn waiting_for(&self) -> impl Iterator<Item = ChunkPos> + '_ {
        self.active.iter().flat_map(|active| {
            active
                .chunks
                .iter()
                .filter(|(_, state)| **state != ChunkState::Unavailable)
                .map(|(pos, _)| *pos)
        })
    }

    /// Returns the next finished edit, undo or redo, if any.
    pub fn poll(&mut self) -> Option<EditEvent> {
        self.events.pop_front()
    }

    fn enqueue(&mut self, work: Work) -> EditId {
        let id = EditId(self.next_id);
        self.next_id += 1;
        self.queue.push_back((id, work));
        id
    }

    /// Starts the next queued work if nothing is running.
    fn start_next(&mut self, context: &EditContext) {
        while self.active.is_none() {
            let Some((id, work)) = self.queue.pop_front() else {
                return;
            };
            let work = match work {
                Work::Edit(edit) => Ready::Edit(edit),
                Work::World(edit) => Ready::World(edit, Direction::Apply),
                Work::Undo => match self.undo.pop_back() {
                    Some((serial, History::Cells(changes))) => Ready::Undo(serial, changes),
                    Some((serial, History::World(edit))) => {
                        Ready::World(edit, Direction::Undo(serial))
                    }
                    None => {
                        self.events.push_back(EditEvent::NothingToUndo(id));
                        continue;
                    }
                },
                Work::Redo => match self.redo.pop() {
                    Some((serial, History::Cells(changes))) => Ready::Redo(serial, changes),
                    Some((serial, History::World(edit))) => {
                        Ready::World(edit, Direction::Redo(serial))
                    }
                    None => {
                        self.events.push_back(EditEvent::NothingToRedo(id));
                        continue;
                    }
                },
            };
            let chunks = match &work {
                Ready::Edit(edit) => edit.chunks(context),
                Ready::Undo(_, changes) | Ready::Redo(_, changes) => changes.chunks(),
                Ready::World(..) => Vec::new(),
            };
            self.active = Some(Active {
                id,
                work,
                chunks: chunks
                    .into_iter()
                    .map(|pos| (pos, ChunkState::New))
                    .collect(),
            });
        }
    }

    fn record(&mut self, changes: History) {
        let serial = self.next_serial;
        self.next_serial += 1;
        self.push_undo(serial, changes);
        self.redo.clear();
    }

    fn push_undo(&mut self, serial: u64, changes: History) {
        if self.history_limit == 0 {
            self.untracked += 1;
            return;
        }
        self.undo.push_back((serial, changes));
        while self.undo.len() > self.history_limit {
            self.drop_oldest();
        }
    }

    fn drop_oldest(&mut self) {
        if let Some((serial, _)) = self.undo.pop_front() {
            self.base = serial;
        }
    }
}

pub(crate) fn start_edits(mut queues: Query<&mut EditQueue>, fixed_types: Res<FixedActorTypes>) {
    let context = EditContext {
        fixed_types: &fixed_types,
    };
    for mut queue in &mut queues {
        if queue.active.is_none() && !queue.queue.is_empty() {
            queue.start_next(&context);
        }
    }
}

/// Asks the world's chunk source for the chunks the running edit needs.
pub fn request_chunks<S: ChunkSource>(mut queues: Query<(&mut EditQueue, &BWorld, &mut S)>) {
    for (mut queue, world, mut source) in &mut queues {
        queue.sourced = true;
        let Some(active) = &mut queue.active else {
            continue;
        };
        for (&pos, state) in &mut active.chunks {
            if world.get_chunk(pos).is_some() {
                continue;
            }
            *state = match *state {
                ChunkState::New if source.can_provide(pos) => {
                    source.request(pos);
                    ChunkState::Pending
                }
                ChunkState::New => ChunkState::Unavailable,
                ChunkState::Pending if !source.is_pending(pos) => ChunkState::Unavailable,
                state => state,
            };
        }
    }
}

pub(crate) fn apply_edits(
    mut queues: Query<(Entity, &mut EditQueue, &BWorld)>,
    mut commands: Commands,
    mut params: EditParams,
    builtin: Res<BuiltinContent>,
) {
    for (root, mut queue, world) in &mut queues {
        let sourced = std::mem::take(&mut queue.sourced);
        let ready = queue.active.as_ref().is_some_and(|active| {
            active.chunks.iter().all(|(pos, state)| {
                world.get_chunk(*pos).is_some()
                    || *state == ChunkState::Unavailable
                    || (*state == ChunkState::New && !sourced)
            })
        });
        if !ready {
            continue;
        }
        let Active { id, work, .. } = queue.active.take().unwrap();
        let air = queue.air.as_ref().unwrap_or(builtin.air()).clone();
        let mut writer =
            EditWriter::new(world, &mut params, &air, builtin.composite(), queue.limit);
        match work {
            Ready::Edit(edit) => {
                edit.apply(&mut writer);
                let (changes, changed, clipped) = writer.finish();
                if !changes.is_empty() {
                    queue.record(History::Cells(changes));
                }
                queue
                    .events
                    .push_back(EditEvent::Applied(id, EditSummary { changed, clipped }));
            }
            Ready::Undo(serial, changes) => {
                writer.replay(&changes, true);
                let (_, changed, clipped) = writer.finish();
                queue.redo.push((serial, History::Cells(changes)));
                queue
                    .events
                    .push_back(EditEvent::Undone(id, EditSummary { changed, clipped }));
            }
            Ready::Redo(serial, changes) => {
                writer.replay(&changes, false);
                let (_, changed, clipped) = writer.finish();
                queue.push_undo(serial, History::Cells(changes));
                queue
                    .events
                    .push_back(EditEvent::Redone(id, EditSummary { changed, clipped }));
            }
            Ready::World(edit, direction) => {
                commands
                    .queue(move |ecs: &mut World| apply_world_edit(ecs, root, id, edit, direction));
            }
        }
    }
}

fn apply_world_edit(
    ecs: &mut World,
    root: Entity,
    id: EditId,
    mut edit: Box<dyn WorldEdit>,
    direction: Direction,
) {
    if ecs.get::<EditQueue>(root).is_none() {
        return;
    }
    let result = edit.toggle(ecs, root);
    let Some(mut queue) = ecs.get_mut::<EditQueue>(root) else {
        return;
    };
    let summary = EditSummary {
        changed: usize::from(matches!(result, Ok(true))),
        clipped: 0,
    };
    let history = History::World(edit);
    let event = match result {
        Ok(changed) => match direction {
            Direction::Apply => {
                if changed {
                    queue.record(history);
                }
                EditEvent::Applied(id, summary)
            }
            Direction::Undo(serial) => {
                queue.redo.push((serial, history));
                EditEvent::Undone(id, summary)
            }
            Direction::Redo(serial) => {
                queue.push_undo(serial, history);
                EditEvent::Redone(id, summary)
            }
        },
        Err(error) => {
            match direction {
                Direction::Apply => {}
                Direction::Undo(serial) => queue.push_undo(serial, history),
                Direction::Redo(serial) => queue.redo.push((serial, history)),
            }
            EditEvent::Failed(id, error)
        }
    };
    queue.events.push_back(event);
}
