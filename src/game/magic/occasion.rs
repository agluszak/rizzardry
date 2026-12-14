//! Read what the party is doing from the state that owns it.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::game::camp::Camp;
use crate::game::combat::Battle;
use crate::game::freedom::Freedom;
use crate::game::magic::may::UseContext;
use crate::game::npcs::conversation::DialogueReadOnly;
use crate::game::party::body::PartyMotion;
use crate::game::world::interaction::{DeviceInteraction, Work};
use crate::game::world::props::PropPart;

#[derive(SystemParam)]
pub struct Occasion<'w, 's> {
    battle: Option<Res<'w, Battle>>,
    camp: Option<Res<'w, Camp>>,
    attempts: Query<'w, 's, &'static DeviceInteraction>,
    conversations: Query<'w, 's, DialogueReadOnly>,
    freedom: Freedom<'w, 's>,
    footing: Option<Single<'w, 's, &'static bevy_tnua::TnuaController<PartyMotion>>>,
    parts: Query<'w, 's, (), With<PropPart>>,
}

impl Occasion<'_, '_> {
    pub fn context(&self) -> UseContext {
        if self.battle.is_some() {
            UseContext::Combat
        } else if let Some(attempt) = self.attempts.iter().next() {
            match attempt.work {
                Work::Disarming(_) => UseContext::Trap,
                Work::Picking(_) | Work::Looting => UseContext::Lock,
            }
        } else if !self.conversations.is_empty() {
            UseContext::Conversation
        } else if self.camped() {
            UseContext::Camp
        } else {
            UseContext::World
        }
    }

    pub fn at_device(&self, attempt: Entity) -> bool {
        self.battle.is_none() && self.attempts.contains(attempt)
    }

    pub fn in_conversation(&self, target: Entity) -> bool {
        self.conversations.get(target).is_ok_and(|talk| talk.idle())
    }

    pub fn spoken_to(&self) -> bool {
        self.conversations.iter().any(|talk| talk.idle())
    }

    pub(super) fn occupied(&self) -> bool {
        !self.freedom.unoccupied()
    }

    pub(super) fn camped(&self) -> bool {
        self.camp.is_some()
    }

    // Retail HasLevelWalkableContact: neither airborne nor standing on a prop.
    pub(super) fn unsteady(&self) -> bool {
        self.footing.as_ref().is_some_and(|controller| {
            let on = controller.basis_access().ok().and_then(|b| b.memory.standing_on_entity());
            controller.is_airborne().unwrap_or(false)
                || on.is_some_and(|on| self.parts.contains(on))
        })
    }
}
