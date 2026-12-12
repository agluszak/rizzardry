//! A level's particle systems as the game keeps them: whether each emits.
//! Presentation updates the same emitter when its birth limit runs out.
use crate::{content::level::LevelDefinition, game::world::level::LevelOwned};
use bevy::prelude::*;

#[derive(Component, Debug)]
pub struct Emitter {
    definition: usize,
    emitting: bool,
}
impl Emitter {
    pub fn definition(&self) -> usize {
        self.definition
    }
    pub fn emitting(&self) -> bool {
        self.emitting
    }
    /// A trigger turns it on or off (retail `stParticle::SetActive`).
    pub fn set_active(&mut self, active: bool) {
        self.emitting = active;
    }
}

pub fn spawn_emitters(commands: &mut Commands, root: Entity, definition: &LevelDefinition) {
    for (index, config) in definition.particles.iter().enumerate() {
        commands.spawn((
            Emitter { definition: index, emitting: config.initially_active },
            Transform::default(),
            LevelOwned(root),
        ));
    }
}
