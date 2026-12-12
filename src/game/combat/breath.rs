//! A member's breath: of a breathing race, or under Dracon Breath.
use crate::content::characters::Trait;
use crate::game::actors::{Modifiers, Traits};
use crate::game::characters::Vitals;

pub(super) fn ready(traits: &Traits, modifiers: &Modifiers, vitals: &Vitals) -> bool {
    (traits.has(Trait::Breathe) || modifiers.laid.breath)
        && vitals.stamina.current >= vitals.stamina.max / 5
}
