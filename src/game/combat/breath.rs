//! A member's breath: of a breathing race, or under Dracon Breath.
use crate::content::characters::Trait;
use crate::game::actors::Traits;
use crate::game::characters::Vitals;

pub(super) fn ready(traits: &Traits, enchanted: bool, vitals: &Vitals) -> bool {
    (traits.has(Trait::Breathe) || enchanted) && vitals.stamina.current >= vitals.stamina.max / 5
}
