//! The full screen that is up. Which one is drawn routes input: the world
//! takes it only while no other screen is up or about to be, and the game
//! itself leaves the party free ([`Freedom`]). No screen pauses the game.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::game::freedom::Freedom;

/// The full screen that is up; they are mutually exclusive.
#[derive(States, Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Screen {
    #[default]
    World,
    Automap,
    Inventory,
    Journal,
    Options,
}

/// Whether the world takes the player's input: the world screen is up and
/// staying up, and the party is free.
#[derive(SystemParam)]
pub struct WorldInput<'w, 's> {
    freedom: Freedom<'w, 's>,
    screen: Res<'w, State<Screen>>,
    next: Res<'w, NextState<Screen>>,
}

impl WorldInput<'_, '_> {
    pub fn free(&self) -> bool {
        *self.screen.get() == Screen::World
            && matches!(*self.next, NextState::Unchanged | NextState::Pending(Screen::World))
            && self.freedom.free()
    }
}

/// A full-screen view requested by a world shortcut or HUD control.
#[derive(Component, Message, Clone, Copy)]
pub enum OpenWorldView {
    Automap,
    Journal,
    Options,
}

pub(super) fn open_world_view(
    mut requests: MessageReader<OpenWorldView>,
    mut world: ParamSet<(WorldInput, ResMut<NextState<Screen>>)>,
) {
    let requested = requests.read().last().map(|view| match view {
        OpenWorldView::Automap => Screen::Automap,
        OpenWorldView::Journal => Screen::Journal,
        OpenWorldView::Options => Screen::Options,
    });
    if let Some(view) = requested
        && world.p0().free()
    {
        world.p1().set(view);
    }
}
