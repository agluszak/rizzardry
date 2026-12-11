//! What an actor strikes with (`docs/rules/arms.md`): its arms, each an
//! entity related to it. A monster's are its species' natural attacks,
//! made with it and fixed. A member's are their two hands, and each fact
//! of a hand is derived from what it holds and the member's training
//! (retail `CalcAttacks`).

use bevy::prelude::*;
use enum_map::EnumMap;
use enumset::EnumSet;

use super::{Attributes, Skills, Traits};
use crate::content::characters::{Attribute, BodyPart, Skill, Trait};
use crate::content::items::{AttackEffect, AttackEffects, AttackMode, Dice};
use crate::content::species::{AttackWord, MonsterKind, Reach};
use crate::game::characters::{Calling, skill_available};
use crate::game::inventory::WeaponSlot;
use crate::game::items::{
    Burden, Charges, Fit, Items, Launcher, Missile, Strength, Weapon, Weight, partners,
};

/// The sound class of a blow with nothing in hand (retail's class 9).
const FIST_SOUND: u8 = 9;

/// An arm of an actor.
#[derive(Component, Clone, Copy, Debug)]
#[relationship(relationship_target = Arms)]
pub struct ArmOf(pub Entity);

/// What an actor strikes with, in the order its arms were made.
#[derive(Component, Debug, Default)]
#[relationship_target(relationship = ArmOf, linked_spawn)]
#[require(Tempo, Furthest, GuardReach)]
pub struct Arms(Vec<Entity>);

impl Arms {
    pub fn entities(&self) -> &[Entity] {
        &self.0
    }
}

/// The hand it is; a monster's natural attacks are all its main hand's.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hand(pub WeaponSlot);

/// What a member's hand fights with now: a weapon (with the ammunition the
/// other hand holds for it, if any), its fist, or nothing.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[require(
    Reaches,
    Modes,
    Rolls,
    BlowEffects,
    Slays,
    Rating,
    ToHit,
    DamagePercent,
    AttacksARound,
    ArmInitiative,
    Swings
)]
pub enum Grip {
    /// A shield, a missile, a launcher without its missile, a gun out of
    /// shots, anything else: it does not strike.
    #[default]
    Idle,
    /// Empty, and fighting with Martial Arts.
    Fist,
    Weapon {
        item: Entity,
        ammunition: Option<Entity>,
    },
}

impl Grip {
    pub fn strikes(self) -> bool {
        self != Grip::Idle
    }

    /// The weapon held, which an accepted attack is locked to.
    pub fn weapon(self) -> Option<Entity> {
        match self {
            Grip::Weapon { item, .. } => Some(item),
            _ => None,
        }
    }
}

/// How far it reaches.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reaches(pub Reach);

/// The ways it strikes.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes(pub EnumSet<AttackMode>);

/// The dice its blows roll; a punch rolls the off hand's (what it holds,
/// else its fist), a kick the main hand's fist.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rolls {
    pub dice: Dice,
    pub punch: Dice,
    pub kick: Dice,
}

impl Rolls {
    pub fn of(&self, mode: AttackMode) -> Dice {
        match mode {
            AttackMode::Punch => self.punch,
            AttackMode::Kick => self.kick,
            _ => self.dice,
        }
    }
}

/// What its blows may do besides damage.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlowEffects(pub AttackEffects);

/// The monster kinds it slays, each a die more.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
pub struct Slays(pub Vec<MonsterKind>);

/// How well it strikes: a member's hand rating with five times its to-hit, a
/// monster's attack score. What spells and conditions add is the bearer's
/// own ([`super::AimBonus`]).
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rating(pub i32);

/// What its blows' dice are raised by, in percent.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DamagePercent(pub i32);

/// Attacks a round with it.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AttacksARound(pub u32);

/// Its initiative, added to its bearer's.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArmInitiative(pub i32);

/// Most swings an attack with it makes, before what its weapon adds (which
/// may be negative).
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Swings {
    pub most: u32,
    pub extra: i32,
}

/// The ways of a launcher's missile, from which the mode that pierces is
/// drawn.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Loaded(pub EnumSet<AttackMode>);

/// Training that adds a kill chance to its blows: the skill's points.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Critical(pub u32);

/// The skills a blow of it that does damage practises.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trains(pub &'static [Skill]);

/// What swinging it weighs, for the stamina it costs.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heft(pub u16);

/// Swinging it costs stamina.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct Tires;

/// A modern weapon's: fatigue tells on its aim half as much.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct Modern;

/// Fatigue tells on its penetration too.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct FatiguePierces;

/// A sword, which a Samurai's Lightning Strike needs.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct Sword;

/// It strikes naturally from hiding at arm's length: a Rogue's sword or
/// dagger, a rogue kind's close attack.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct Ambushes;

/// A Ninja's throw: it always gets through armour when it strikes.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct SureThrow;

/// How a monster's attack is announced, and whether "at" follows.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Word(pub AttackWord, pub bool);

/// Where its blows land on a member, by its species' chances.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct LandsOnParty(pub EnumMap<BodyPart, u8>);

/// How its blows sound (a row of the hit-sound table).
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoundClass(pub u8);

/// Unarmed damage by Martial Arts level / 11 (retail
/// `g_unarmed_damage_dice`).
fn unarmed_dice(martial_arts: u32) -> Dice {
    const DICE: [(i32, i32, i32); 12] = [
        (0, 1, 2),
        (0, 1, 3),
        (0, 2, 2),
        (0, 2, 3),
        (0, 2, 4),
        (0, 3, 3),
        (1, 3, 3),
        (2, 3, 3),
        (0, 3, 5),
        (0, 4, 4),
        (2, 4, 4),
        (4, 4, 4),
    ];
    let (base, count, sides) = DICE[(martial_arts as usize / 11).min(11)];
    Dice { base, count, sides }
}

/// A member has two hands.
fn grow_hands(added: On<Add<Calling>>, mut commands: Commands) {
    for slot in [WeaponSlot::Primary, WeaponSlot::Secondary] {
        commands.spawn((ArmOf(added.entity), Hand(slot), Grip::default(), Tires));
    }
}

#[derive(bevy::ecs::query::QueryData)]
struct HeldWeapon {
    entity: Entity,
    fit: Fit,
    weapon: Option<&'static Weapon>,
    launcher: Option<&'static Launcher>,
    missile: Option<&'static Missile>,
    charges: Option<&'static Charges>,
    weight: &'static Weight,
}

impl HeldWeaponItem<'_, '_> {
    /// A shield or ammunition alone cannot attack. A launcher needs a
    /// compatible missile opposite it, and a gun needs shots.
    fn grip(&self, other: Option<&Self>, primary: bool) -> Grip {
        let Some(weapon) = self.weapon else { return Grip::Idle };
        let ammunition = other.filter(|other| {
            other.missile.is_some()
                && (other.weapon.is_none()
                    || (primary && self.launcher.is_some_and(|l| l.fires_weapons)))
        });
        if weapon.ranged
            && ((weapon.shots && self.charges.is_some_and(|charges| charges.left == 0))
                || (self.launcher.is_some()
                    && !ammunition.is_some_and(|ammo| partners(&self.fit, &ammo.fit))))
        {
            Grip::Idle
        } else {
            Grip::Weapon { item: self.entity, ammunition: ammunition.map(|ammo| ammo.entity) }
        }
    }
}

/// How strength counts: not at all for modern weapons, by half when
/// thrown, lashed or shot, and a bonus by half again in the off hand.
fn strength_divisor(weapon: Option<&Weapon>, slot: WeaponSlot, bonus: bool) -> Option<i32> {
    let divisor = match weapon.map(|weapon| weapon.strength) {
        Some(Strength::None) => return None,
        Some(Strength::Half) => 2,
        _ => 1,
    };
    Some(if bonus && slot == WeaponSlot::Secondary { divisor * 2 } else { divisor })
}

/// The attack bonus shown on the character sheet.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ToHit(pub i32);

#[derive(bevy::ecs::query::QueryData)]
#[query_data(mutable)]
struct HandStats {
    entity: Entity,
    slot: &'static Hand,
    grip: &'static mut Grip,
    reaches: &'static mut Reaches,
    modes: &'static mut Modes,
    rolls: &'static mut Rolls,
    effects: &'static mut BlowEffects,
    slays: &'static mut Slays,
    to_hit: &'static mut ToHit,
    rating: &'static mut Rating,
    damage: &'static mut DamagePercent,
    attacks: &'static mut AttacksARound,
    initiative: &'static mut ArmInitiative,
    swings: &'static mut Swings,
    critical: Option<&'static Critical>,
}

fn write_hands(
    members: Query<(
        Entity,
        &Arms,
        &Attributes,
        &Skills,
        &Calling,
        &super::Abilities,
        Ref<Traits>,
        &Burden,
    )>,
    held: Items,
    items: Query<HeldWeapon>,
    strikers: Query<(Option<&Weapon>, Option<&Missile>)>,
    mut hands: Query<HandStats>,
    mut commands: Commands,
) -> Result {
    for (member, arms, a, skills, calling, abilities, traits, burden) in &members {
        let [main, off] = *arms.entities() else { return Err("a member has two hands".into()) };
        let [mut main, mut off] = hands.get_many_mut([main, off])?;
        if main.slot.0 != WeaponSlot::Primary {
            std::mem::swap(&mut main, &mut off);
        }
        let get = |slot: WeaponSlot| {
            held.worn(member, slot.equip()).map(|item| items.get(item)).transpose()
        };
        let (main_item, off_item) = (get(WeaponSlot::Primary)?, get(WeaponSlot::Secondary)?);
        let combat = |item: Option<&HeldWeaponItem>| match item {
            None => Some(false),
            Some(item) => item.weapon.map(|weapon| weapon.ranged),
        };
        let main_grip =
            main_item.as_ref().map_or(Grip::Fist, |main| main.grip(off_item.as_ref(), true));
        let off_idle = combat(main_item.as_ref()) != combat(off_item.as_ref())
            || main_item
                .as_ref()
                .is_some_and(|main| main.launcher.is_some_and(|l| l.fires_weapons))
            || (off_item.is_none() && main_item.is_some());
        let off_grip = if off_idle {
            Grip::Idle
        } else {
            off_item.as_ref().map_or(Grip::Fist, |off| off.grip(main_item.as_ref(), false))
        };
        let main_weapon = main_item.as_ref().and_then(|item| main_grip.weapon().and(item.weapon));
        let off_weapon = off_item.as_ref().and_then(|item| off_grip.weapon().and(item.weapon));
        let martial = skills[Skill::MartialArts];
        let fist = unarmed_dice(martial);
        let kick = Dice { base: fist.base + 2, ..fist };
        // A punch uses what the off hand actually holds, even if it can't
        // attack with it (retail `ResolveCharacterAttackDamage`).
        let punch = match held.worn(member, WeaponSlot::Secondary.equip()) {
            Some(item) => {
                let (weapon, missile) = strikers.get(item)?;
                weapon.map(|w| w.dice).or_else(|| missile.map(|m| m.dice)).unwrap_or_default()
            }
            None => fist,
        };
        let [strength, dexterity, senses, speed] =
            [Attribute::Strength, Attribute::Dexterity, Attribute::Senses, Attribute::Speed]
                .map(|attribute| a[attribute] as i32);
        let main_item = main_item.as_ref();
        let off_item = off_item.as_ref();
        for (mut hand, grip, item, partner, other) in [
            (main, main_grip, main_item, off_item, off_weapon),
            (off, off_grip, off_item, main_item, main_weapon),
        ] {
            let slot = hand.slot.0;
            let primary = slot == WeaponSlot::Primary;
            let item = item.filter(|_| grip.weapon().is_some());
            let (weapon, launcher) = item.map_or((None, None), |item| (item.weapon, item.launcher));
            let dual = weapon.is_some() && other.is_some();
            let ammunition = match grip {
                Grip::Weapon { ammunition: Some(_), .. } => partner.and_then(|item| item.missile),
                _ => None,
            };
            let shot = ammunition.filter(|_| launcher.is_some());
            let skill = weapon.map_or(Skill::MartialArts, |w| w.skill);
            let ranged = weapon.is_some_and(|w| w.ranged);
            let modern = skill == Skill::ModernWeapon;
            let sling = weapon.is_some_and(|w| w.sling);
            let reach = weapon.map_or(Reach::Touch, |w| w.reach);
            let dice = match grip {
                Grip::Weapon { .. } => shot.map_or_else(|| weapon.unwrap().dice, |m| m.dice),
                Grip::Fist if primary => kick,
                Grip::Fist => fist,
                Grip::Idle => Dice::default(),
            };
            let modes = weapon.map_or_else(
                || {
                    if martial > 4 {
                        AttackMode::Punch | AttackMode::Kick
                    } else {
                        EnumSet::only(AttackMode::Punch)
                    }
                },
                |w| w.modes,
            );
            let effects = weapon.map_or_else(
                || {
                    let mut fist = AttackEffects::default();
                    fist.chances[AttackEffect::KnockOut] = ((strength - 50).max(0) / 5) as u32;
                    fist
                },
                |w| shot.map_or(w.effects, |m| w.effects.with(&m.effects)),
            );
            hand.reaches.set_if_neq(Reaches(reach));
            hand.modes.set_if_neq(Modes(modes));
            hand.rolls.set_if_neq(Rolls { dice, punch, kick });
            hand.effects.set_if_neq(BlowEffects(effects));
            hand.slays.set_if_neq(Slays(
                [weapon.and_then(|w| w.slays), shot.and_then(|m| m.slays)]
                    .into_iter()
                    .flatten()
                    .collect(),
            ));

            let (mut to_hit, mut rating, mut damage, mut attacks, mut initiative, mut swings) =
                (0, 0, 0, 0, 0, Swings::default());
            if grip.strikes() {
                let combat = if ranged { Skill::RangedCombat } else { Skill::CloseCombat };
                let mut score = ((skills[combat] + skills[skill] * 2) * 2 / 3) as i32;
                let mut divisor = 20;
                if let Some(other) = other {
                    score += skills[other.skill] as i32 >> 1;
                    divisor = 25;
                }
                let mut dual_penalty = 0;
                if dual {
                    let skill = skills[Skill::DualWeapons] as i32;
                    score += skill;
                    divisor += 10;
                    dual_penalty = -(if primary { 10 } else { 20 }) - (100 - skill) / 4;
                }
                let handling = score * 10 / divisor;
                let physical = calling.physical_levels();
                let felt = |penalty| if modern { penalty / 2 } else { penalty };
                to_hit = weapon.map_or(0, |w| w.to_hit) + ammunition.map_or(0, |m| m.to_hit);
                damage = launcher.map_or(0, |l| l.damage);
                if let Some(divisor) = strength_divisor(weapon, slot, strength > 50) {
                    let above = strength - 50;
                    to_hit += above / (divisor * 10);
                    damage += if above > 0 { above * 2 } else { above } / divisor;
                }
                to_hit +=
                    (dexterity - 50) / 10 + ((senses - 30).min(0) + (senses - 70).max(0)) / 10;
                let load = -burden.load.penalty();
                to_hit += felt(if primary { load } else { load * 3 / 2 });
                let expert = if ranged { Skill::EagleEye } else { Skill::PowerStrike };
                if skill_available(calling, abilities, expert) {
                    to_hit += skills[expert] as i32 / 20 + 1;
                }
                rating =
                    (dual_penalty + dexterity / 2 + handling * 2 + physical) / 3 + 60 + to_hit * 5;
                let shared =
                    dual_penalty + physical + felt(-burden.load.attack_penalty()) + handling;
                let score = (((speed + dexterity) >> 1) + shared) / 3;
                attacks = if primary {
                    1 + (score > 49) as u32 + (score > 99) as u32
                } else {
                    1 + (score > 74) as u32
                };
                initiative = weapon.map_or(handling / 10, |w| w.initiative);
                let score = (speed + initiative * 10 + shared) / 3;
                let most = if main_weapon.is_some_and(|w| w.single_swing) {
                    1
                } else {
                    1 + (score > 66) as u32 + (score > 99) as u32
                };
                swings = Swings { most, extra: weapon.map_or(0, |w| w.extra_swings) };
            }
            hand.to_hit.set_if_neq(ToHit(to_hit));
            hand.rating.set_if_neq(Rating(rating));
            hand.damage.set_if_neq(DamagePercent(damage));
            hand.attacks.set_if_neq(AttacksARound(attacks));
            hand.initiative.set_if_neq(ArmInitiative(initiative));
            hand.swings.set_if_neq(swings);

            let critical = if !ranged {
                Some(Skill::CriticalStrike)
            } else if matches!(skill, Skill::ModernWeapon | Skill::Bow)
                || (skill == Skill::ThrowingAndSling && sling)
            {
                traits.has(Trait::RangedCriticals).then_some(Skill::RangedCombat)
            } else if skill == Skill::ThrowingAndSling && traits.has(Trait::ThrownCriticals) {
                Some(Skill::CriticalStrike)
            } else {
                None
            }
            .map(|skill| Critical(skills[skill]));
            let mut entity = commands.entity(hand.entity);
            if critical != hand.critical.copied() {
                if let Some(critical) = critical {
                    entity.insert(critical);
                } else {
                    entity.remove::<Critical>();
                }
            }
            let grip_changed = hand.grip.set_if_neq(grip);
            if !grip_changed && !hand.grip.is_added() && !traits.is_changed() {
                continue;
            }
            entity.remove::<(Loaded, SureThrow, Heft, SoundClass, Modern, FatiguePierces, Sword, Ambushes)>();
            if let Some(shot) = shot {
                entity.insert(Loaded(shot.modes));
            }
            let thrown_criticals = traits.has(Trait::ThrownCriticals);
            if thrown_criticals && ranged && skill == Skill::ThrowingAndSling && !sling {
                entity.insert(SureThrow);
            }
            entity.insert(Trains(match (ranged, thrown_criticals) {
                (false, _) => &[Skill::CriticalStrike, Skill::PowerStrike],
                (true, true) => &[Skill::EagleEye, Skill::CriticalStrike],
                (true, false) => &[Skill::EagleEye],
            }));
            if let Some(item) = item {
                entity.insert(Heft(item.weight.0));
            }
            if let Some(sound) = weapon.map_or(Some(FIST_SOUND), |w| w.sound_class) {
                entity.insert(SoundClass(sound));
            }
            if modern {
                entity.insert(Modern);
            } else {
                entity.insert(FatiguePierces);
            }
            if skill == Skill::Sword {
                entity.insert(Sword);
            }
            if traits.has(Trait::Backstab)
                && reach <= Reach::Touch
                && matches!(skill, Skill::Sword | Skill::Dagger)
            {
                entity.insert(Ambushes);
            }
        }
    }
    Ok(())
}

/// Each hand's attacks a round and initiative: the most of its arms'.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tempo {
    pub attacks: EnumMap<WeaponSlot, u32>,
    pub initiative: EnumMap<WeaponSlot, i32>,
}

impl Tempo {
    /// The hand an attack opens with: the one with the most attacks, then
    /// the bigger initiative, the main hand on a tie (retail
    /// `ChooseCharacterAttackHand`).
    pub fn opening(&self) -> Option<WeaponSlot> {
        [WeaponSlot::Primary, WeaponSlot::Secondary]
            .into_iter()
            .filter(|&slot| self.attacks[slot] > 0)
            .reduce(|best, slot| {
                let rank = |slot: WeaponSlot| (self.attacks[slot], self.initiative[slot]);
                if rank(slot) > rank(best) { slot } else { best }
            })
    }
}

/// How far the furthest of an actor's arms that strike reaches; none when
/// it has none.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Furthest(pub Option<Reach>);

impl Furthest {
    /// Whether it reaches someone `gap` metres off.
    pub fn reaches(self, gap: f32) -> bool {
        self.0.is_some_and(|reach| gap <= reach.metres())
    }
}

/// How far an actor guards a fellow from: its first arm's reach (retail
/// reads the first attack); none when it has no arm.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GuardReach(pub Option<Reach>);

/// An actor's tempo follows its arms'.
fn tempo_of_hands(
    mut bearers: Query<(&Arms, &mut Tempo)>,
    arms: Query<(&Hand, &AttacksARound, &ArmInitiative)>,
) -> Result {
    for (own, mut tempo) in &mut bearers {
        let mut now = Tempo::default();
        for &arm in own.entities() {
            let (&Hand(slot), attacks, initiative) = arms.get(arm)?;
            now.attacks[slot] = now.attacks[slot].max(attacks.0);
            now.initiative[slot] = now.initiative[slot].max(initiative.0);
        }
        tempo.set_if_neq(now);
    }
    Ok(())
}

/// How far an actor reaches, and guards from, follows its arms that strike.
fn furthest(
    mut bearers: Query<(&Arms, &mut Furthest, &mut GuardReach)>,
    arms: Query<(&Reaches, &AttacksARound)>,
) -> Result {
    for (own, mut furthest, mut guard) in &mut bearers {
        let mut striking = arms
            .iter_many(own.entities())
            .flatten()
            .filter_map(|(reach, attacks)| (attacks.0 > 0).then_some(reach.0));
        let first = striking.next();
        furthest.set_if_neq(Furthest(first.into_iter().chain(striking).max()));
        guard.set_if_neq(GuardReach(first));
    }
    Ok(())
}

pub fn plugin(app: &mut App) {
    // A body's arms are set aside with it.
    crate::game::world::aside::follows::<ArmOf>(app);
    app.add_observer(grow_hands).add_systems(
        super::Settle,
        (write_hands, (tempo_of_hands, furthest))
            .chain()
            .in_set(super::Written)
            .after(super::figures::skills)
            .before(super::figures::mending),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::characters::{Gender, Profession, Race};
    use crate::content::items::{EquipClass, ItemDefinition, ItemId, ItemKind};
    use crate::game::actors::Abilities;
    use crate::game::actors::Settle;
    use crate::game::characters::{Calling, Training, born};
    use crate::game::inventory::EquipSlot;
    use crate::game::items::{CarriedAt, CarriedBy, make};
    use bevy::ecs::system::RunSystemOnce;

    fn weapon(id: u16, class: EquipClass, skill: Skill) -> ItemDefinition {
        ItemDefinition {
            id: ItemId(id),
            class,
            weapon_skill: Some(skill),
            damage: Dice { base: 0, count: 1, sides: 6 },
            attack_modes: EnumSet::only(AttackMode::Swing),
            professions: EnumSet::all(),
            races: EnumSet::all(),
            genders: EnumSet::all(),
            ..ItemDefinition::default()
        }
    }

    fn shield() -> ItemDefinition {
        ItemDefinition { id: ItemId(1), class: EquipClass::Shield, ..ItemDefinition::default() }
    }

    fn arrows() -> ItemDefinition {
        let mut arrows = weapon(3, EquipClass::Ammunition, Skill::Bow);
        arrows.kind = ItemKind::ARROW;
        arrows.damage = Dice { base: 0, count: 1, sides: 8 };
        arrows
    }

    /// A member of this profession, wearing these, once their body has
    /// settled; and their two hands, main first.
    fn member(
        profession: Profession,
        worn: &[(EquipSlot, &ItemDefinition)],
        train: impl FnOnce(&mut Training),
    ) -> (App, [Entity; 2]) {
        let mut app = App::new();
        app.add_plugins(crate::game::actors::plugin).init_resource::<crate::game::rng::GameRng>();
        let world = app.world_mut();
        let member = world.spawn(born("A", Race::Human, Gender::Male, profession)).id();
        train(&mut world.get_mut::<Training>(member).unwrap());
        for &(slot, definition) in worn {
            let definition = definition.clone();
            let item = world
                .run_system_once(move |mut commands: Commands| {
                    make(&mut commands, &definition, 1, true)
                })
                .unwrap();
            world.flush();
            world.entity_mut(item).insert(CarriedBy { member, at: CarriedAt::Worn(slot) });
        }
        world.run_schedule(Settle);
        world.run_schedule(Settle);
        let hands = world.get::<Arms>(member).unwrap().entities().to_vec();
        let slot = |hand: Entity| world.get::<Hand>(hand).unwrap().0;
        let main = *hands.iter().find(|&&hand| slot(hand) == WeaponSlot::Primary).unwrap();
        let off = *hands.iter().find(|&&hand| slot(hand) == WeaponSlot::Secondary).unwrap();
        (app, [main, off])
    }

    fn get<T: Component + Clone>(app: &App, entity: Entity) -> T {
        app.world().get::<T>(entity).unwrap().clone()
    }

    /// Retail `ResolveCharacterAttackDamage`: empty hands roll Martial Arts
    /// 0's 1d2, the main hand's two more on the base; a punch rolls what the
    /// off hand holds as its record gives it (retail reads `Hand[1]`'s item),
    /// a shield's none.
    #[test]
    fn a_punch_rolls_the_dice_of_whatever_the_off_hand_holds() {
        let fighter = Profession::Fighter;
        let (app, [main, _]) = member(fighter, &[], |_| {});
        assert_eq!(get::<Modes>(&app, main).0, EnumSet::only(AttackMode::Punch));
        let rolls = get::<Rolls>(&app, main);
        assert_eq!(rolls.punch, Dice { base: 0, count: 1, sides: 2 });
        assert_eq!(rolls.kick, Dice { base: 2, count: 1, sides: 2 });
        let (app, [main, _]) = member(fighter, &[(EquipSlot::Secondary, &shield())], |_| {});
        assert_eq!(get::<Rolls>(&app, main).punch, Dice::default());
        let arrows = arrows();
        let (app, [main, _]) = member(fighter, &[(EquipSlot::Secondary, &arrows)], |_| {});
        assert_eq!(get::<Rolls>(&app, main).punch, arrows.damage);
    }

    /// Retail `CalcAttacks`: an empty off hand beside a weapon does not
    /// punch; two weapons both strike, each paying 10 per hand number and a
    /// quarter of the Dual Weapons it lacks off its rating, and the main hand
    /// opens.
    #[test]
    fn two_weapons_each_attack_with_their_dual_wielding_penalty() {
        let sword = weapon(0, EquipClass::ShortWeapon, Skill::Sword);
        let dagger = weapon(2, EquipClass::ShortWeapon, Skill::Dagger);
        let train = |training: &mut Training| training.0[Skill::DualWeapons] = 40;
        let fighter = Profession::Fighter;
        let (app, [_, off]) = member(fighter, &[(EquipSlot::Primary, &sword)], train);
        assert_eq!(get::<Grip>(&app, off), Grip::Idle);
        let both = [(EquipSlot::Primary, &sword), (EquipSlot::Secondary, &dagger)];
        let (app, [main, off]) = member(fighter, &both, train);
        assert!(get::<Grip>(&app, main).weapon().is_some());
        assert!(get::<Grip>(&app, off).weapon().is_some());
        assert_eq!(get::<Modes>(&app, off).0, dagger.attack_modes);
        assert!(get::<Rating>(&app, main).0 > get::<Rating>(&app, off).0);
    }

    /// A shield keeps the off hand out; a bow without arrows cannot shoot,
    /// and with them shoots theirs: their dice, their effects with its own,
    /// their modes to pierce by, and its own base as a damage bonus (+20%)
    /// besides strength's.
    #[test]
    fn a_shield_or_a_mismatched_weapon_keeps_the_off_hand_out() {
        let sword = weapon(0, EquipClass::ShortWeapon, Skill::Sword);
        let ranger = Profession::Ranger;
        let shielded = [(EquipSlot::Primary, &sword), (EquipSlot::Secondary, &shield())];
        let (app, [main, off]) = member(ranger, &shielded, |_| {});
        assert!(get::<Grip>(&app, main).strikes() && !get::<Grip>(&app, off).strikes());
        let mut bow = weapon(2, EquipClass::RangedWeapon, Skill::Bow);
        bow.kind = ItemKind::LONGBOW;
        bow.reach = Reach::Long;
        bow.damage = Dice { base: 2, count: 1, sides: 4 };
        let (app, [main, _]) = member(ranger, &[(EquipSlot::Primary, &bow)], |_| {});
        assert_eq!(get::<Grip>(&app, main), Grip::Idle);
        let mut arrows = arrows();
        arrows.effects.chances[AttackEffect::Poison] = 10;
        let loaded = [(EquipSlot::Primary, &bow), (EquipSlot::Secondary, &arrows)];
        let (app, [main, off]) = member(ranger, &loaded, |_| {});
        assert!(get::<Grip>(&app, main).strikes() && !get::<Grip>(&app, off).strikes());
        assert_eq!(get::<Loaded>(&app, main).0, arrows.attack_modes);
        assert_eq!(get::<Rolls>(&app, main).dice, arrows.damage);
        assert_eq!(get::<BlowEffects>(&app, main).0.chances[AttackEffect::Poison], 10);
        let mut app = app;
        let world = app.world_mut();
        let abilities = world.query_filtered::<&Abilities, With<Calling>>().single(world).unwrap();
        let strength = abilities.0[Attribute::Strength] as i32;
        let from_strength = match strength {
            ..50 => -(50 - strength),
            50 => 0,
            _ => 2 * strength - 100,
        };
        assert_eq!(get::<DamagePercent>(&app, main).0, 20 + from_strength);
    }
}
