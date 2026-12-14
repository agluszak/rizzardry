//! An actor's figures, each written by one system from what the actor is
//! made of, when that changes. A figure is what the actor has by nature,
//! what it has by training, what it wears, what is laid on it and what
//! ails it, taken together. The two families of the original's formulas
//! stay; which applies is a matter of what the actor carries, a calling or
//! not, never of what kind of entity it is.

use bevy::prelude::*;
use enum_map::EnumMap;
use enumset::EnumSet;

use super::sources::{Abilities, Drained, Frame, Nature, Traits};
use super::spells::{Laid, SpellChanges};
use super::time::Mending;
use super::{Attributes, Level, Reduction, Resistances, Skills, UsableSkills};
use crate::content::characters::{Attribute, Realm, Skill, Trait};
use crate::game::characters::{
    Birth, Calling, Condition, Conditions, Training, Vitals, scale_by_level, trained_stamina,
    traits_of,
};
use crate::game::items::Redressed;
use crate::game::items::{Burden, Items};
use crate::game::magic::castable::{SpellbookInputs, Spellbooks};
use crate::game::magic::{SpellPoints, max_points};

/// One who trained has the traits of their race and the profession they
/// follow now, and the level of all their professions together.
pub(super) fn follow_calling(
    mut trained: Query<(&Calling, &Birth, &mut Traits, &mut Level), Changed<Calling>>,
) {
    for (calling, birth, mut traits, mut level) in &mut trained {
        traits.set_if_neq(Traits(traits_of(birth.race, calling)));
        level.set_if_neq(Level(u32::from(calling.level())));
    }
}

pub(super) fn attributes(
    laid: Laid,
    mut actors: Query<(
        Entity,
        &Abilities,
        &Conditions,
        &Traits,
        &Level,
        Option<&Calling>,
        &mut Attributes,
    )>,
    changed: Query<
        Entity,
        Or<(
            Changed<Abilities>,
            Changed<Conditions>,
            Changed<Traits>,
            Changed<Calling>,
            Changed<Level>,
        )>,
    >,
    mut spells: SpellChanges,
) {
    let affected = spells.for_actor();
    let mut party_bonuses = bevy::ecs::entity::EntityHashMap::default();
    for (actor, base, conditions, traits, level, calling, mut written) in &mut actors {
        if !changed.contains(actor) && !affected(actor) {
            continue;
        }
        // Only a member has a trait that eases a condition; a monster's
        // conditions are never eased (`Gameplay Mods.cpp:417`).
        written.set_if_neq(Attributes::affected(
            base,
            &laid.for_actor_with_party(actor, &mut party_bonuses),
            conditions,
            (traits, level.mastery(calling)),
        ));
    }
}

pub(super) fn skills(
    mut trained: Query<
        (&Training, &Calling, &Conditions, &mut Skills),
        Or<(Changed<Training>, Changed<Calling>, Changed<Conditions>)>,
    >,
) {
    for (training, calling, conditions, mut written) in &mut trained {
        written.set_if_neq(Skills::affected(training, calling, conditions));
    }
}

/// The skills one who trained may use (retail `IsCharacterSkillAvailable`)
/// follow their calling, abilities, traits and the spells they know.
pub(super) fn usable_skills(
    mut trained: Query<(
        Entity,
        Ref<Calling>,
        Ref<Abilities>,
        Ref<Traits>,
        SpellbookInputs,
        &mut UsableSkills,
    )>,
    spells: Spellbooks,
) {
    for (actor, calling, abilities, traits, input, mut written) in &mut trained {
        let changed = calling.is_changed() || abilities.is_changed() || traits.is_changed();
        let Some(known) = spells.summarize(actor, input, changed) else { continue };
        let trained = (&*calling, &*abilities, traits.0);
        let usable = crate::game::magic::available_skills(trained, &known);
        written.set_if_neq(UsableSkills(usable));
    }
}

/// The most spell points each realm can hold, by the spells learned
/// ([`crate::game::magic::max_points`]); what is spent stays spent.
pub(super) fn spell_points(
    mut casters: Query<(
        Entity,
        SpellbookInputs,
        Ref<Level>,
        Ref<Attributes>,
        Ref<Skills>,
        &mut SpellPoints,
    )>,
    spells: Spellbooks,
) {
    for (actor, input, level, a, skills, mut points) in &mut casters {
        let changed = level.is_changed() || a.is_changed() || skills.is_changed();
        let Some(known) = spells.summarize(actor, input, changed) else { continue };
        let most = max_points(level.0, a[Attribute::Piety], |skill| skills[skill], &known);
        if EnumSet::<Realm>::all().iter().any(|realm| points.most(realm) != most[realm]) {
            points.set_most(most);
        }
    }
}

/// Maximum health and stamina from the body and its training, less drains.
pub(super) fn maxima(
    mut actors: Query<
        (&mut Vitals, &Frame, &Drained, &Level, &Attributes, Option<&Calling>),
        Or<(
            Changed<Frame>,
            Changed<Drained>,
            Changed<Calling>,
            Changed<Level>,
            Changed<Attributes>,
        )>,
    >,
) {
    for (mut vitals, frame, drained, level, a, calling) in &mut actors {
        let (trained_health, trained_stamina) = calling.map_or((0, 0), |calling| {
            (calling.health(a[Attribute::Vitality]), trained_stamina(level.0, a))
        });
        let health = (frame.health + trained_health).max(drained.health + 1) - drained.health;
        let stamina = (frame.stamina + trained_stamina).max(drained.stamina) - drained.stamina;
        if (vitals.health.max, vitals.stamina.max) != (health, stamina) {
            vitals.set_most(health, stamina);
        }
    }
}

/// Refresh the defenses and recovery of a body together; they share the
/// same training and worn items, and read the same spell relationships.
pub(super) fn defenses(
    mut actors: Query<(
        Entity,
        (&Nature, &Traits, &Level, &Attributes),
        (Option<&Calling>, &UsableSkills, &Skills, &Abilities, Option<&Burden>),
        (Ref<Vitals>, Ref<Conditions>, Option<Ref<crate::game::combat::turn::Waited>>),
        (&mut Resistances, &mut Reduction, &mut Mending),
        (&mut super::ArmourParts, &mut super::HitPlaces, &mut super::Armour),
        Option<&mut super::arm::Arms>,
    )>,
    changed: Query<
        (),
        Or<(
            Changed<Nature>,
            Changed<Traits>,
            Changed<Level>,
            Changed<Calling>,
            Changed<UsableSkills>,
            Changed<Skills>,
            Changed<Attributes>,
            Changed<Abilities>,
            Changed<Burden>,
        )>,
    >,
    (items, mut redressed): (Items, Redressed),
    laid: Laid,
    mut spells: SpellChanges,
    mut stopped_waiting: RemovedComponents<crate::game::combat::turn::Waited>,
) {
    let no_longer_waiting: bevy::ecs::entity::EntityHashSet = stopped_waiting.read().collect();
    let catalog_changed = items.catalog_changed();
    let dressed = redressed.wearers();
    let affected = spells.for_actor();
    let mut party_bonuses = bevy::ecs::entity::EntityHashMap::default();
    for (
        entity,
        (nature, traits, level, a),
        (calling, usable, skills, abilities, burden),
        (vitals, conditions, waited),
        (mut resistances, mut reduction, mut mending),
        armour,
        arms,
    ) in &mut actors
    {
        let redressed = catalog_changed || dressed.contains(&entity);
        let body_changed = changed.contains(entity) || redressed;
        let spells_changed = affected(entity);
        let protection_changed = body_changed
            || spells_changed
            || vitals.is_changed()
            || conditions.is_changed()
            || waited.as_ref().is_some_and(|waited| waited.is_changed())
            || no_longer_waiting.contains(&entity)
            || armour.0.is_changed()
            || armour.1.is_changed();
        let refresh_hands = arms.as_ref().is_some_and(|arms| {
            calling.is_some() && burden.is_some() && (body_changed || arms.is_added())
        });
        if !protection_changed && !refresh_hands {
            continue;
        }
        let mut equipment = EnumMap::<crate::game::inventory::EquipSlot, Option<_>>::default();
        for (slot, item) in items.in_use(entity) {
            if equipment[slot].is_none() {
                equipment[slot] = Some((item, items.definition_and_charges(item)));
            }
        }
        let worn =
            |slot| equipment[slot].and_then(|(_, data)| data.map(|(definition, _)| definition));
        if refresh_hands && let (Some(arms), Some(calling), Some(burden)) = (arms, calling, burden)
        {
            super::arm::write_hands(
                arms,
                (a, skills, calling, abilities, traits, burden),
                |slot| {
                    let (item, definition) = equipment[slot]?;
                    definition.map(|(definition, charges)| (item, definition, charges))
                },
            );
        }
        if !protection_changed {
            continue;
        }
        let spells = laid.for_actor_with_party(entity, &mut party_bonuses);
        super::armour::protection(
            (a, skills, calling.map(|calling| (calling, abilities)), nature, burden),
            (&vitals, &conditions, traits, waited.is_some()),
            armour,
            worn,
            &spells,
            redressed,
        );
        if !body_changed && !spells_changed {
            continue;
        }
        use crate::game::characters::resistance;
        let iron_will = usable.0.contains(Skill::IronWill).then(|| skills[Skill::IronWill]);
        let trained_resistance = EnumMap::from_fn(|realm: Realm| {
            calling.map_or(0, |calling| {
                resistance::trained(
                    realm,
                    skills[realm.skill()],
                    iron_will,
                    calling.profession.row().resistance,
                    (a[Attribute::Intelligence], a[Attribute::Piety]),
                )
            })
        });
        let own = resistance::resistances(
            &nature.resistance,
            &trained_resistance,
            a[Attribute::Vitality],
            worn,
        );
        let mut wards = EnumSet::new();
        if traits.has(Trait::AndroidConditionImmunity) {
            use Condition::*;
            wards.extend([Afraid, Diseased, Irritated, Nauseated, Poisoned, Asleep]);
        }
        if traits.has(Trait::Fearless) {
            wards.insert(Condition::Afraid);
        }
        if traits.has(Trait::MentalConditionImmunity) {
            wards.extend([Condition::Insane, Condition::Turncoat]);
        }
        resistances.set_if_neq(Resistances {
            base: own.map(|_, resistance| resistance.base),
            realms: EnumMap::from_fn(|realm| {
                (own[realm].total + spells.resistance[realm]).min(100)
            }),
            wards,
        });
        let trained = calling.map_or(0, |calling| {
            trained_reduction(
                traits.0,
                calling.scale(15.0) as i32,
                usable.0.contains(Skill::IronSkin).then(|| skills[Skill::IronSkin]),
                a[Attribute::Vitality],
            )
        });
        reduction.set_if_neq(Reduction((nature.reduction + trained + spells.reduction).min(100)));
        if !body_changed {
            continue;
        }
        let mut worn = [0; 3];
        for protection in equipment
            .values()
            .flatten()
            .filter_map(|(_, data)| data.map(|(definition, _)| definition))
        {
            for (sum, &bonus) in worn.iter_mut().zip(&protection.regeneration) {
                *sum += i32::from(bonus);
            }
        }
        let scale = level.mastery(calling);
        let scaled = |ability, value| traits.has(ability).then(|| scale_by_level(scale, value));
        let mut magic_rate = 1.0;
        if traits.has(Trait::FastMagicRecovery) {
            magic_rate *= 1.25;
        }
        if traits.has(Trait::LizardmanMagicRecovery) {
            magic_rate *= 0.75;
        }
        mending.set_if_neq(Mending {
            health: nature.mending.0 + worn[0],
            stamina: nature.mending.1 + worn[1],
            magic: worn[2],
            hale: scaled(Trait::HealthRegeneration, 16.67),
            tireless: scaled(Trait::StaminaRegeneration, 3.3),
            magic_rate,
        });
    }
}

/// Percent training takes off every blow (retail `RecalculateCharacterState`):
/// a Dwarf's toughness, a tenth of Vitality; a Monk's training, at its scale
/// of 15 by their level in the profession (`monk`); and Iron Skin, a quarter
/// of the skill and five, if it may be used.
pub fn trained_reduction(
    traits: EnumSet<Trait>,
    monk: i32,
    iron_skin: Option<u32>,
    vitality: u32,
) -> i32 {
    let mut reduction = 0;
    if traits.contains(Trait::DwarfDamageResistance) {
        reduction += vitality as i32 / 10;
    }
    if traits.contains(Trait::MonkDamageResistance) {
        reduction += monk;
    }
    if let Some(skill) = iron_skin {
        reduction += (skill >> 2) as i32 + 5;
    }
    reduction
}

/// When one who trained acts in a round: `(level + 1) / 2 + SEN / 5 + SPD /
/// 5 - 10`, plus Snake Speed, less 1, 2, 4 or 8 by load (retail
/// `CalcInitiative`).
pub fn trained_initiative(
    (level, training): (u32, &Training),
    a: &Attributes,
    skills: &Skills,
    load: crate::game::characters::Load,
) -> i32 {
    let mut initiative =
        (level as i32 + 1) / 2 + a[Attribute::Senses] as i32 / 5 + a[Attribute::Speed] as i32 / 5
            - 10;
    if training.0[Skill::SnakeSpeed] > 0 {
        initiative += skills[Skill::SnakeSpeed] as i32 / 10 + 1;
    }
    initiative - load.penalty()
}

/// Round initiative from nature and training.
pub(super) fn initiative(
    mut actors: Query<
        (
            &Nature,
            &Level,
            &Attributes,
            &Skills,
            Option<(&Training, &Burden)>,
            &mut super::Initiative,
        ),
        Or<(
            Changed<Nature>,
            Changed<Training>,
            Changed<Burden>,
            Changed<Level>,
            Changed<Attributes>,
            Changed<Skills>,
        )>,
    >,
) {
    for (nature, level, a, skills, trained, mut initiative) in &mut actors {
        let trained = trained.map_or(0, |(training, burden)| {
            trained_initiative((level.0, training), a, skills, burden.load)
        });
        initiative.set_if_neq(super::Initiative(nature.initiative + trained));
    }
}
