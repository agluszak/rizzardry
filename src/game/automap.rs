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

/// Pin a note, or change only the text of one that is already pinned.
#[derive(EntityEvent, Debug)]
pub struct CommitNote {
    #[event_target]
    pub level: Entity,
    pub edit: Edit,
}

#[derive(Debug)]
pub enum Edit {
    Pin(MapNote),
    Retype { index: usize, text: String },
}

pub fn commit_note(mut commit: On<CommitNote>, mut levels: Query<&mut MapNotes>) {
    let level = commit.level;
    let Ok(mut notes) = levels.get_mut(level) else { return };
    let valid = |text: &str| text.encode_utf16().count() <= MAX_NOTE_LENGTH;
    match &mut commit.event_mut().edit {
        Edit::Pin(note) if !note.text.is_empty() && valid(&note.text) && notes.has_room() => {
            notes.notes.push(MapNote { text: std::mem::take(&mut note.text), ..*note });
        }
        Edit::Retype { index, text } if *index < notes.notes.len() && valid(text) => {
            if text.is_empty() {
                notes.notes.remove(*index);
            } else {
                notes.notes[*index].text = std::mem::take(text);
            }
        }
        _ => {}
    }
}

impl MapNotes {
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
