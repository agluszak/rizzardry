//! A member's strike, and the other weapon set (`docs/rules/monsters.md`
//! section 8, `docs/rules/items.md`). A member whose strike finds nobody
//! tries their other set when Turncoat holds them (retail
//! `GetConditionInterrupt`, `Combat.cpp:3030`) or when the fight's own swap
//! is on (retail `ChooseFallbackMonsterTarget`, `Targeting.cpp:3340`): the
//! sets swap, and once their arms follow they take up their attacks anew and
//! strike again; finding nobody again, the sets swap back.

use bevy::prelude::*;

use super::action::{Fights, Interrupt};
use super::swings::strike_with;
use super::{Battle, CombatNews, CombatSettings};
use crate::game::characters::{Condition, Conditions, Identity, Vitals};
use crate::game::inventory::EquipSlot;
use crate::game::inventory::weapon_sets::{SwapNews, SwapsWeaponSets, held};
use crate::game::items::{Cursed, ItemNews, Items};

/// The fight's own swap left the stored set in use: it swaps back as the
/// fight ends (retail `weapon_swap_pending`).
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct SwappedForFight;

/// A member found someone to strike. One Turncoat holds is told so
/// (interrupt 9). With the set swapped to, they say so: a Turncoat that
/// they swapped to strike, otherwise that the fight's swap found someone,
/// which stays in use until the fight ends.
pub(super) fn found(
    In((actor, with_other)): In<(Entity, bool)>,
    mut commands: Commands,
    members: Query<(&Identity, &Conditions, Has<SwappedForFight>)>,
    mut news: MessageWriter<CombatNews>,
    mut items: MessageWriter<ItemNews>,
) -> Result {
    let (identity, conditions, swapped) = members.get(actor)?;
    let turned = conditions.has(Condition::Turncoat);
    if with_other {
        let what = if turned { SwapNews::SwappedToStrike } else { SwapNews::SwappedToFind };
        items.write(ItemNews::WeaponSets { member: identity.name.clone(), what });
        let mut member = commands.entity(actor);
        if !turned {
            match swapped {
                true => member.remove::<SwappedForFight>(),
                false => member.insert(SwappedForFight),
            };
        }
    }
    if turned {
        news.write(CombatNews::Interrupted { actor, interrupt: Interrupt::Turncoat });
    }
    Ok(())
}

/// A member's strike found nobody. One whose eye missed someone it could
/// have struck is done. With the set swapped to, the sets swap back. One
/// Turncoat holds, or with the fight's swap on, who has weapons to swap and
/// no curse holding one in use, swaps and retries with the new arms. One
/// Turncoat holds who can strike nobody loses the action (interrupt 10).
pub(super) fn nobody(
    In((actor, fights, evaded, with_other)): In<(Entity, Fights, bool, bool)>,
    mut commands: Commands,
    members: Query<(&Conditions, &Vitals)>,
    curses: Query<&Cursed>,
    settings: Res<CombatSettings>,
    items: Items,
    mut news: MessageWriter<CombatNews>,
) -> Result {
    let (conditions, vitals) = members.get(actor)?;
    let turned = conditions.has(Condition::Turncoat);
    let hands = [
        EquipSlot::Primary,
        EquipSlot::Secondary,
        EquipSlot::AlternatePrimary,
        EquipSlot::AlternateSecondary,
    ];
    let has_weapons = hands.into_iter().any(|slot| items.worn(actor, slot).is_some());
    if with_other {
        commands.trigger(SwapsWeaponSets { member: actor, told: false });
    } else if !evaded
        && (turned || settings.autoswap_weapons)
        && has_weapons
        && !held(&items, &curses, actor, vitals)
    {
        commands.trigger(SwapsWeaponSets { member: actor, told: false });
        commands.queue(move |world: &mut World| -> Result {
            // Let the changed gear settle before attempting the same strike.
            crate::game::actors::settle(world);
            if !world.contains_resource::<Battle>()
                || world.get::<super::Combatant>(actor).is_none()
            {
                return Ok(());
            }
            if world
                .get::<Conditions>(actor)
                .is_some_and(|conditions| conditions.has(Condition::Turncoat))
            {
                let () = world.run_system_cached_with(super::turn::take_up_attacks, actor)?;
            }
            let () = world.run_system_cached_with(strike_with, (actor, fights, true))?;
            Ok(())
        });
        return Ok(());
    }
    if turned {
        news.write(CombatNews::Interrupted { actor, interrupt: Interrupt::CannotStrike });
        commands.run_system_cached(super::turn::pause);
    }
    super::turn::finish(&mut commands, actor);
    Ok(())
}

/// As the fight ends, the fight's swap is undone for each living member it
/// left on the stored set (retail `ReconcilePartyEquipmentAfterCombat`).
fn swap_back(
    _: On<Remove<Battle>>,
    mut commands: Commands,
    members: Query<(Entity, &Vitals), With<SwappedForFight>>,
    settings: Res<CombatSettings>,
) {
    for (member, vitals) in &members {
        commands.entity(member).remove::<SwappedForFight>();
        if settings.autoswap_weapons && !vitals.is_dead() {
            commands.trigger(SwapsWeaponSets { member, told: false });
        }
    }
}

pub(super) fn plugin(app: &mut App) {
    app.add_observer(swap_back);
}
