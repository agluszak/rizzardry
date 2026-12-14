//! How well an actor is guarded (`docs/rules/arms.md`, "Armour").
//!
//! An actor's armour is a list of named parts that add up, as the character
//! screen lists them. Each part is written by what it comes from, when that
//! changes; [`Armour`] is what they come to, overall and at each place of
//! the body. A blow reads `Armour`, and the parts it gets past by name.
//!
//! A monster has the same thing with fewer parts: what its species gives it
//! overall and at each of its places, and what spells, conditions and
//! tiredness make of that.

use bevy::prelude::*;
use enum_map::{Enum, EnumMap};
use serde::Deserialize;

use super::sources::{Abilities, Nature, Traits};
use super::{Attributes, Skills, fatigue};
use crate::content::characters::{Attribute, BodyPart, Race, Skill};
use crate::content::items::AttackMode;
use crate::game::characters::{Calling, Condition, Conditions, Vitals, skill_available};
use crate::game::inventory::EquipSlot;
use crate::game::items::Burden;

/// A part of an actor's armour, as the character screen lists them.
#[derive(Enum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArmourPart {
    Race,
    Speed,
    Stealth,
    Shield,
    MagicItems,
    MagicSpells,
    VsPenetration,
    Encumbrance,
    Conditions,
    Fatigue,
    DefensiveAction,
    Reflextion,
}

/// The breakdown shown on the character sheet.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct ArmourParts(pub EnumMap<ArmourPart, i32>);

/// A place of a body where a blow can land.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitPlace {
    /// The part of a character's body it is: what is worn there covers it,
    /// and an attacker with chances of its own for the parts lands by those.
    pub part: Option<BodyPart>,
    /// How often a blow lands here, in a hundred.
    pub chance: u32,
    /// What covers it, beyond the parts.
    pub cover: i32,
    slot: Option<EquipSlot>,
}

/// The places of a body where a blow can land.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct HitPlaces {
    pub places: Vec<HitPlace>,
    /// Where a blow lands that the chances do not place.
    pub trunk: usize,
}

/// What it has against each way of attacking.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct Against(pub EnumMap<AttackMode, i32>);

/// A monster caught unaware is 2 worse guarded, and it blocks what misses
/// it by 10 or less (retail monster flag 0x02).
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct VulnerableFromBehind;

/// How well an actor is guarded: the parts together. Higher is better
/// guarded, five off a blow for each point.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct Armour {
    /// Against being struck at all.
    pub total: i32,
    /// Against being pierced where struck, besides the total.
    pub pierced: i32,
}

impl Armour {
    /// Where struck: the total, what it has against being pierced, and what
    /// covers the place.
    pub fn at(&self, place: &HitPlace) -> i32 {
        self.total + self.pierced + place.cover
    }

    /// The displayed armour, weighted by where blows land.
    pub fn average(&self, places: &HitPlaces) -> i32 {
        let weighed: i32 = places.places.iter().map(|p| p.chance as i32 * self.at(p)).sum();
        if weighed < 0 { (weighed - 50) / 100 } else { (weighed + 50) / 100 }
    }
}

/// One row of `assets/tables/hit_places.ron`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BodyRow {
    part: BodyPart,
    chance: u32,
    slot: EquipSlot,
}

static BODY: std::sync::LazyLock<Vec<BodyRow>> = std::sync::LazyLock::new(|| {
    ron::from_str(include_str!("../../../assets/tables/hit_places.ron"))
        .expect("assets/tables/hit_places.ron is a table of a character's hit places")
});

/// The armour one born of a race is made with: what the race gives, and
/// the places of a character's body, bare.
pub fn born(race: Race) -> impl Bundle {
    let mut parts = ArmourParts::default();
    parts.0[ArmourPart::Race] = race.row().armour;
    let places = BODY
        .iter()
        .map(|row| HitPlace {
            part: Some(row.part),
            chance: row.chance,
            cover: 0,
            slot: Some(row.slot),
        })
        .collect();
    let trunk = BODY.iter().position(|row| row.part == BodyPart::Body).unwrap_or(0);
    (parts, HitPlaces { places, trunk })
}

/// The armour one of a species is made with: its own, its places and what
/// it has against each way of attacking.
pub fn of_species(kind: &crate::content::species::Species) -> impl Bundle {
    let mut parts = ArmourParts::default();
    parts.0[ArmourPart::Race] = kind.armour;
    let places = kind
        .places
        .iter()
        .map(|place| HitPlace {
            part: None,
            chance: u32::from(place.chance),
            cover: place.cover,
            slot: None,
        })
        .collect();
    (parts, HitPlaces { places, trunk: kind.trunk }, Against(kind.against))
}

/// Where what guards the whole body is worn: the two accessory places, as
/// a cloak, and in the hands in use. The stored weapon set counts for
/// nothing.
const GUARDING: [EquipSlot; 5] = [
    EquipSlot::Misc1,
    EquipSlot::Misc2,
    EquipSlot::Cloak,
    EquipSlot::Primary,
    EquipSlot::Secondary,
];

/// Alive and not taken away: no worse than unconscious.
fn about(vitals: &Vitals, conditions: &Conditions) -> bool {
    !vitals.is_dead() && conditions.below(Condition::Missing)
}

/// The parts worn, which still guard one who is dead or away.
const WORN: [ArmourPart; 2] = [ArmourPart::Shield, ArmourPart::MagicItems];

/// Build the sheet breakdown and the combat totals from the same inputs.
pub(super) fn protection<'a>(
    (attributes, skills, trained, nature, burden): (
        &Attributes,
        &Skills,
        Option<(&Calling, &Abilities)>,
        &Nature,
        Option<&Burden>,
    ),
    (vitals, conditions, traits, waited): (&Vitals, &Conditions, &Traits, bool),
    (mut parts, mut places, mut armour): (Mut<ArmourParts>, Mut<HitPlaces>, Mut<Armour>),
    worn: impl Fn(EquipSlot) -> Option<&'a crate::content::items::ItemDefinition>,
    spells: &super::spells::Bonus,
    redressed: bool,
) {
    let mut now = ArmourParts::default();
    now.0[ArmourPart::Race] = parts.0[ArmourPart::Race];
    if let Some((calling, abilities)) = trained {
        let speed = attributes[Attribute::Speed];
        now.0[ArmourPart::Speed] = i32::from(speed >= 80) + i32::from(speed >= 90)
            - i32::from(speed < 20)
            - i32::from(speed < 10);
        now.0[ArmourPart::Stealth] = skills[Skill::Stealth] as i32 / 10;
        if skill_available(calling, abilities, Skill::Reflextion) {
            now.0[ArmourPart::Reflextion] = skills[Skill::Reflextion] as i32 / 20 + 1;
        }
    }
    let about = about(vitals, conditions);
    let mut shield = 0;
    for protection in GUARDING.into_iter().filter_map(&worn) {
        if protection.class == crate::content::items::EquipClass::Shield {
            shield += protection.armor_class_bonus;
        } else {
            now.0[ArmourPart::MagicItems] += protection.armor_class_bonus;
        }
    }
    if shield > 0 && about {
        let skill = skills[Skill::Shield] as i32;
        let limit = if waited { shield * 3 / 2 } else { shield };
        shield += (skill / if waited { 15 } else { 25 }).min(limit);
    }
    now.0[ArmourPart::Shield] = shield;
    now.0[ArmourPart::MagicSpells] = spells.armour;
    now.0[ArmourPart::VsPenetration] = spells.penetration;
    now.0[ArmourPart::Conditions] = conditions.armour();
    now.0[ArmourPart::Encumbrance] = burden.map_or(0, |burden| -burden.load.armour_penalty());
    let tired = fatigue(vitals.stamina.spent_percent()) / 10;
    now.0[ArmourPart::Fatigue] = if nature.fatigue_guards { tired } else { -tired };
    now.0[ArmourPart::DefensiveAction] = if waited { 2 } else { 0 };

    let counts = |part| part != ArmourPart::VsPenetration && (about || WORN.contains(&part));
    let sum: i32 = now.0.iter().filter(|&(part, _)| counts(part)).map(|(_, value)| value).sum();
    let unseated = conditions.unseats(traits.0);
    let total = if unseated { sum.min(-5) } else { sum };
    let pierced = if about { spells.penetration } else { 0 };
    if redressed || places.is_changed() {
        for i in 0..places.places.len() {
            let place = places.places[i];
            let Some(slot) = place.slot else { continue };
            let cover = worn(slot).map_or(0, |protection| protection.armor_class_bonus);
            if cover != place.cover {
                places.places[i].cover = cover;
            }
        }
    }
    armour.set_if_neq(Armour { total, pierced });
    parts.set_if_neq(now);
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::characters::{Gender, Profession};
    use crate::content::items::{EquipClass, ItemDefinition};
    use crate::game::actors::Settle;
    use crate::game::characters::Lasting;
    use crate::game::items::{CarriedAt, CarriedBy, make};
    use bevy::ecs::system::RunSystemOnce;

    /// A world that settles bodies, and a Mage in it.
    fn mage() -> (App, Entity) {
        let mut app = App::new();
        app.add_plugins(crate::game::actors::plugin)
            .init_resource::<crate::game::rng::GameRng>()
            .insert_resource(crate::game::actors::spells::tests::catalog());
        let mage = crate::game::characters::born("A", Race::Human, Gender::Male, Profession::Mage);
        let member = app.world_mut().spawn(mage).id();
        // Seated, so that dying happens to them.
        crate::game::party::roster::test_party(app.world_mut(), &[member]);
        (app, member)
    }

    fn wear(app: &mut App, member: Entity, slot: EquipSlot, class: EquipClass, armour: i32) {
        let world = app.world_mut();
        let mut content = world.get_resource_or_insert_with(crate::game::data::Catalogs::default);
        let definitions = &mut content.items.0;
        let definition = ItemDefinition {
            id: crate::content::items::ItemId(definitions.len() as u16),
            class,
            armor_class_bonus: armour,
            ..ItemDefinition::default()
        };
        definitions.push(definition.clone());
        let item = world
            .run_system_once(move |mut commands: Commands| {
                make(&mut commands, &definition, 1, true)
            })
            .unwrap();
        world.flush();
        world.entity_mut(item).insert(CarriedBy { member, at: CarriedAt::Worn(slot) });
    }

    fn settled(app: &mut App, member: Entity) -> (ArmourParts, Armour) {
        app.world_mut().run_schedule(Settle);
        let world = app.world();
        (world.get::<ArmourParts>(member).unwrap().clone(), *world.get::<Armour>(member).unwrap())
    }

    /// What is worn at a place covers only that place; what guards against
    /// piercing counts only where a blow lands; one kept from their place is
    /// guarded no better than -5 overall; only what is worn guards the dead.
    #[test]
    fn the_parts_come_to_a_total_and_a_figure_at_each_place() {
        let (mut app, member) = mage();
        wear(&mut app, member, EquipSlot::Head, EquipClass::Head, 3);
        wear(&mut app, member, EquipSlot::Cloak, EquipClass::Cloak, 1);
        use crate::content::spells::SpellId;
        use crate::game::actors::spells::{Enchantment, LaidOn};
        app.world_mut().spawn((
            LaidOn(member),
            Enchantment { spell: SpellId::ARMORPLATE, power: 3, boost: 0 },
        ));
        let (parts, armour) = settled(&mut app, member);
        assert_eq!(parts.0[ArmourPart::MagicItems], 1);
        let total = armour.total;
        let at = |app: &App, armour: &Armour| -> Vec<i32> {
            let places = app.world().get::<HitPlaces>(member).unwrap();
            places.places.iter().map(|place| armour.at(place)).collect()
        };
        // Head, body, legs, hands, feet.
        assert_eq!(at(&app, &armour), [total + 5, total + 2, total + 2, total + 2, total + 2]);
        // 15 in a hundred land on the head: 3 x 15 = 45 of 100, under a half.
        assert_eq!(armour.average(app.world().get::<HitPlaces>(member).unwrap()), total + 2);

        let asleep = (Condition::Asleep, Lasting::Rounds(3));
        app.world_mut().get_mut::<Conditions>(member).unwrap().afflict(asleep.0, asleep.1);
        let (_, armour) = settled(&mut app, member);
        assert_eq!((armour.total, at(&app, &armour)[0]), (-5, -5 + 5));

        app.world_mut().get_mut::<Vitals>(member).unwrap().slay(None);
        let (_, armour) = settled(&mut app, member);
        let dead = at(&app, &armour);
        assert_eq!((armour.total, dead[0], dead[1]), (1, 4, 1));
    }

    #[test]
    fn renewed_protection_follows_waiting_and_removed_equipment() {
        use crate::game::combat::turn::Waited;
        let (mut app, member) = mage();
        wear(&mut app, member, EquipSlot::Head, EquipClass::Head, 3);
        let (parts, original) = settled(&mut app, member);
        assert_eq!(parts.0[ArmourPart::DefensiveAction], 0);
        app.world_mut().entity_mut(member).insert(Waited);
        let (parts, waiting) = settled(&mut app, member);
        assert_eq!(parts.0[ArmourPart::DefensiveAction], 2);
        assert_eq!(waiting.total, original.total + 2);
        app.world_mut().entity_mut(member).remove::<Waited>();
        assert_eq!(settled(&mut app, member).1, original);
        let world = app.world_mut();
        let helmet = world
            .run_system_once(move |items: crate::game::items::Items| {
                items.worn(member, EquipSlot::Head).unwrap()
            })
            .unwrap();
        world.despawn(helmet);
        settled(&mut app, member);
        let places = app.world().get::<HitPlaces>(member).unwrap();
        assert_eq!(places.places.iter().find(|p| p.part == Some(BodyPart::Head)).unwrap().cover, 0);
    }
}
