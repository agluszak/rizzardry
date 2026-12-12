//! The party's map notes: short texts the player pins to the automap.
//!
//! Retail keeps them per level in the save's `AUTO` chunk
//! (`src/world/automap.cpp`): at most 200, each at most 39 characters plus
//! its terminator.

use bevy::prelude::*;

pub const MAX_NOTES: usize = 200;
/// UTF-16 code units, not counting the terminator retail stores.
pub const MAX_NOTE_LENGTH: usize = 39;

#[derive(Debug, Clone, PartialEq)]
pub struct MapNote {
    /// World x and z, in metres.
    pub position: Vec2,
    pub layer: usize,
    pub text: String,
}

/// The notes pinned on a level's map, on its root (retail saves them in
/// each level's state, the `AUTO` chunk).
#[derive(Component, Clone, Debug, Default)]
pub struct MapNotes {
    pub notes: Vec<MapNote>,
}

/// Pin, rewrite or erase a note on this level.
#[derive(EntityEvent, Debug)]
pub struct CommitNote {
    #[event_target]
    pub level: Entity,
    pub original: Option<usize>,
    pub note: MapNote,
}

pub fn commit_note(mut commit: On<CommitNote>, mut levels: Query<&mut MapNotes>) {
    if let Ok(mut notes) = levels.get_mut(commit.level) {
        let note = std::mem::take(&mut commit.note.text);
        notes.commit(
            commit.original,
            MapNote { position: commit.note.position, layer: commit.note.layer, text: note },
        );
    }
}

impl MapNotes {
    /// Pin a new note, or retype or (committed empty) erase the one at
    /// `original`.
    fn commit(&mut self, original: Option<usize>, note: MapNote) {
        if note.text.encode_utf16().count() > MAX_NOTE_LENGTH {
            return;
        }
        match original {
            Some(index) if index < self.notes.len() => {
                if note.text.is_empty() {
                    self.notes.remove(index);
                } else {
                    self.notes[index].text = note.text;
                }
            }
            None if !note.text.is_empty() && self.has_room() => self.notes.push(note),
            _ => {}
        }
    }

    /// Whether another note fits.
    pub fn has_room(&self) -> bool {
        self.notes.len() < MAX_NOTES
    }

    /// The note nearest a point, within `reach` metres.
    pub fn nearest(&self, point: Vec2, reach: f32, layer: usize) -> Option<usize> {
        self.notes
            .iter()
            .enumerate()
            .filter(|(_, note)| note.layer == layer)
            .map(|(i, note)| (i, note.position.distance(point)))
            .filter(|&(_, distance)| distance <= reach)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }
}
