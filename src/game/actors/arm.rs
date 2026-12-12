//! A member's two hands or a monster's natural attacks, owned by that actor.
use bevy::prelude::*;
use enum_map::EnumMap;
use enumset::EnumSet;

use super::{Attributes, Skills, Traits};
use crate::content::characters::{Attribute, BodyPart, Skill, Trait};
use crate::content::items::{AttackEffect, AttackEffects, AttackMode, Dice};
use crate::content::items::{ItemDefinition, QuantityKind, WEAPONS, WeaponKind};
use crate::content::species::{AttackWord, MonsterKind, Reach};
use crate::game::characters::{Calling, skill_available};
use crate::game::inventory::WeaponSlot;
use crate::game::items::{Burden, Items, Redressed, Strength, missile, weapon_skill};

/// The sound class of a blow with nothing in hand (retail's class 9).
const FIST_SOUND: u8 = 9;

#[derive(Component)]
pub enum Arms {
    Hands(Box<[Arm; 2]>),
    Natural(Box<[Arm]>),
}

impl Default for Arms {
    fn default() -> Self {
        Self::Hands(Box::new([WeaponSlot::Primary, WeaponSlot::Secondary].map(|hand| Arm {
            hand,
            grip: Some(Grip::Idle),
            ..default()
        })))
    }
}

impl Arms {
    pub fn all(&self) -> &[Arm] {
        match self {
            Self::Hands(hands) => hands.as_slice(),
            Self::Natural(attacks) => attacks,
        }
    }

    pub fn get(&self, index: usize) -> Result<&Arm> {
        self.all().get(index).ok_or_else(|| "attack is no longer available".into())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Arm {
    pub hand: WeaponSlot,
    /// Present only on party members; monsters have natural attacks.
    pub grip: Option<Grip>,
    pub reach: Reach,
    pub modes: EnumSet<AttackMode>,
    pub rolls: Rolls,
    pub effects: AttackEffects,
    pub slays: [Option<MonsterKind>; 2],
    pub rating: i32,
    pub to_hit: i32,
    pub damage: i32,
    pub attacks: u32,
    pub initiative: i32,
    pub swings: Swings,
    pub loaded: Option<EnumSet<AttackMode>>,
    pub critical: Option<u32>,
    pub trains: &'static [Skill],
    pub heft: Option<u16>,
    pub modern: bool,
    pub fatigue_pierces: bool,
    pub sword: bool,
    pub ambushes: bool,
    pub sure_throw: bool,
    /// Monster announcement and whether it is named.
    pub word: Option<(AttackWord, bool)>,
    pub lands_on_party: Option<EnumMap<BodyPart, u8>>,
    pub sound: Option<u8>,
}

/// What a party member's hand fights with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

/// The dice its blows roll; a punch rolls the off hand's (what it holds,
/// else its fist), a kick the main hand's fist.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

/// Most swings an attack with it makes, before what its weapon adds (which
/// may be negative).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Swings {
    pub most: u32,
    pub extra: i32,
}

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

struct HeldWeapon<'a> {
    entity: Entity,
    definition: &'a ItemDefinition,
    weapon: Option<(Skill, bool)>,
    launcher: Option<&'static WeaponKind>,
    charges: Option<u16>,
}

impl HeldWeapon<'_> {
    fn grip(&self, other: Option<&Self>, primary: bool) -> Grip {
        let Some((_, ranged)) = self.weapon else { return Grip::Idle };
        let ammunition = other.filter(|other| {
            missile(other.definition)
                && (other.weapon.is_none()
                    || (primary && self.launcher.is_some_and(|l| l.fires_weapons)))
        });
        let item = self.definition;
        if ranged
            && ((item.quantity == QuantityKind::Shots && self.charges == Some(0))
                || (self.launcher.is_some()
                    && !ammunition.is_some_and(|ammo| {
                        crate::game::items::takes(
                            item.id,
                            item.kind,
                            ammo.definition.kind,
                            ammo.definition.class,
                        )
                    })))
        {
            Grip::Idle
        } else {
            Grip::Weapon { item: self.entity, ammunition: ammunition.map(|ammo| ammo.entity) }
        }
    }
}

/// How strength counts: not at all for modern weapons, by half when
/// thrown, lashed or shot, and a bonus by half again in the off hand.
fn strength_divisor(weapon: Option<&ItemDefinition>, slot: WeaponSlot, bonus: bool) -> Option<i32> {
    let strength = weapon.map(|weapon| {
        if !weapon.attack_modes.is_subset(AttackMode::Throw | AttackMode::Lash | AttackMode::Shoot)
        {
            Strength::Full
        } else if WEAPONS.kind(weapon.kind).is_some_and(|row| row.unaided) {
            Strength::None
        } else {
            Strength::Half
        }
    });
    let divisor = match strength {
        Some(Strength::None) => return None,
        Some(Strength::Half) => 2,
        _ => 1,
    };
    Some(if bonus && slot == WeaponSlot::Secondary { divisor * 2 } else { divisor })
}

/// Keep the shared hand figures until their inputs change. The two hands
/// are one calculation: each can use the other's weapon or ammunition.
#[allow(clippy::type_complexity)]
fn write_hands(
    mut members: Query<(
        Entity,
        &mut Arms,
        &Attributes,
        &Skills,
        &Calling,
        &super::Abilities,
        &Traits,
        &Burden,
    )>,
    changed: Query<
        (),
        Or<(
            Changed<Attributes>,
            Changed<Skills>,
            Changed<Calling>,
            Changed<super::Abilities>,
            Changed<Traits>,
            Changed<Burden>,
        )>,
    >,
    (held, mut redressed): (Items, Redressed),
) {
    let dressed = redressed.wearers();
    for (member, mut arms, a, skills, calling, abilities, traits, burden) in &mut members {
        if !arms.is_added() && !changed.contains(member) && !dressed.contains(&member) {
            continue;
        }
        let Arms::Hands(hands) = &*arms else { continue };
        let mut next = (**hands).clone();
        let [main, off] = &mut next;
        let get = |slot: WeaponSlot| {
            let entity = held.worn(member, slot.equip())?;
            let definition = held.definition(entity)?;
            Some(HeldWeapon {
                entity,
                definition,
                weapon: weapon_skill(definition),
                launcher: WEAPONS.kind(definition.kind).filter(|row| row.launcher),
                charges: held.charges(entity),
            })
        };
        let (main_item, off_item) = (get(WeaponSlot::Primary), get(WeaponSlot::Secondary));
        let combat = |item: Option<&HeldWeapon>| match item {
            None => Some(false),
            Some(item) => item.weapon.map(|(_, ranged)| ranged),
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
        let main_weapon = main_item.as_ref().and_then(|item| main_grip.weapon().map(|_| item));
        let off_weapon = off_item.as_ref().and_then(|item| off_grip.weapon().map(|_| item));
        let martial = skills[Skill::MartialArts];
        let fist = unarmed_dice(martial);
        let kick = Dice { base: fist.base + 2, ..fist };
        // A punch uses what the off hand actually holds, even if it can't
        // attack with it (retail `ResolveCharacterAttackDamage`).
        let punch = off_item.as_ref().map_or(fist, |item| {
            if item.weapon.is_some() || missile(item.definition) {
                item.definition.damage
            } else {
                Dice::default()
            }
        });
        let [strength, dexterity, senses, speed] =
            [Attribute::Strength, Attribute::Dexterity, Attribute::Senses, Attribute::Speed]
                .map(|attribute| a[attribute] as i32);
        let main_item = main_item.as_ref();
        let off_item = off_item.as_ref();
        for (hand, grip, item, partner, other) in [
            (main, main_grip, main_item, off_item, off_weapon),
            (off, off_grip, off_item, main_item, main_weapon),
        ] {
            let slot = hand.hand;
            let primary = slot == WeaponSlot::Primary;
            let item = item.filter(|_| grip.weapon().is_some());
            let weapon = item.map(|item| item.definition);
            let launcher = item.and_then(|item| item.launcher);
            let dual = weapon.is_some() && other.is_some();
            let ammunition = match grip {
                Grip::Weapon { ammunition: Some(_), .. } => partner.map(|item| item.definition),
                _ => None,
            };
            let shot = ammunition.filter(|_| launcher.is_some());
            let (skill, ranged) =
                item.and_then(|item| item.weapon).unwrap_or((Skill::MartialArts, false));
            let modern = skill == Skill::ModernWeapon;
            let sling = weapon.and_then(|w| WEAPONS.kind(w.kind)).is_some_and(|row| row.sling);
            let reach = weapon.map_or(Reach::Touch, |w| w.reach);
            let dice = match grip {
                Grip::Weapon { .. } => shot.map_or_else(|| weapon.unwrap().damage, |m| m.damage),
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
                |w| w.attack_modes,
            );
            let effects = weapon.map_or_else(
                || {
                    let mut fist = AttackEffects::default();
                    fist.chances[AttackEffect::KnockOut] = ((strength - 50).max(0) / 5) as u32;
                    fist
                },
                |w| shot.map_or(w.effects, |m| w.effects.with(&m.effects)),
            );
            let (mut to_hit, mut rating, mut damage, mut attacks, mut initiative, mut swings) =
                (0, 0, 0, 0, 0, Swings::default());
            if grip.strikes() {
                let combat = if ranged { Skill::RangedCombat } else { Skill::CloseCombat };
                let mut score = ((skills[combat] + skills[skill] * 2) * 2 / 3) as i32;
                let mut divisor = 20;
                if let Some((skill, _)) = other.and_then(|other| other.weapon) {
                    score += skills[skill] as i32 >> 1;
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
                to_hit = weapon.map_or(0, |w| w.hit_bonus) + ammunition.map_or(0, |m| m.hit_bonus);
                damage = weapon.filter(|_| launcher.is_some()).map_or(0, |w| w.damage.base * 10);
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
                initiative = weapon.map_or(handling / 10, |w| w.damage_bonus);
                let score = (speed + initiative * 10 + shared) / 3;
                let most = if main_weapon
                    .and_then(|w| WEAPONS.kind(w.definition.kind))
                    .is_some_and(|row| row.single_swing)
                {
                    1
                } else {
                    1 + (score > 66) as u32 + (score > 99) as u32
                };
                swings = Swings { most, extra: weapon.map_or(0, |w| w.extra_swings) };
            }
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
            .map(|skill| skills[skill]);
            let thrown_criticals = traits.has(Trait::ThrownCriticals);
            let now = Arm {
                hand: slot,
                grip: Some(grip),
                reach,
                modes,
                rolls: Rolls { dice, punch, kick },
                effects,
                slays: [weapon.and_then(|w| w.slays), shot.and_then(|m| m.slays)],
                rating,
                to_hit,
                damage,
                attacks,
                initiative,
                swings,
                loaded: shot.map(|shot| shot.attack_modes),
                critical,
                trains: match (ranged, thrown_criticals) {
                    (false, _) => &[Skill::CriticalStrike, Skill::PowerStrike],
                    (true, true) => &[Skill::EagleEye, Skill::CriticalStrike],
                    (true, false) => &[Skill::EagleEye],
                },
                heft: weapon.map(|item| item.weight),
                modern,
                fatigue_pierces: !modern,
                sword: skill == Skill::Sword,
                ambushes: traits.has(Trait::Backstab)
                    && reach <= Reach::Touch
                    && matches!(skill, Skill::Sword | Skill::Dagger),
                sure_throw: thrown_criticals
                    && ranged
                    && skill == Skill::ThrowingAndSling
                    && !sling,
                sound: weapon.map_or(Some(FIST_SOUND), |w| w.sound_class),
                ..default()
            };
            *hand = now;
        }
        if *hands.as_ref() != next
            && let Arms::Hands(hands) = &mut *arms
        {
            **hands = next;
        }
    }
}

impl Arms {
    pub fn tempo(&self) -> Tempo {
        let mut tempo = Tempo::default();
        for arm in self.all() {
            tempo.attacks[arm.hand] = tempo.attacks[arm.hand].max(arm.attacks);
            tempo.initiative[arm.hand] = tempo.initiative[arm.hand].max(arm.initiative);
        }
        tempo
    }

    pub fn longest(&self) -> Option<Reach> {
        self.all().iter().filter(|arm| arm.attacks > 0).map(|arm| arm.reach).max()
    }

    pub fn reaches(&self, gap: f32) -> bool {
        self.longest().is_some_and(|reach| gap <= reach.metres())
    }

    pub fn guard_reach(&self) -> Option<Reach> {
        self.all().iter().find(|arm| arm.attacks > 0).map(|arm| arm.reach)
    }
}

/// Each hand's attacks a round and initiative.
#[derive(Default)]
pub struct Tempo {
    pub attacks: EnumMap<WeaponSlot, u32>,
    pub initiative: EnumMap<WeaponSlot, i32>,
}

impl Tempo {
    /// Most attacks, then biggest initiative, then primary on a tie.
    pub fn opening(&self) -> Option<WeaponSlot> {
        [WeaponSlot::Secondary, WeaponSlot::Primary]
            .into_iter()
            .filter(|&slot| self.attacks[slot] > 0)
            .max_by_key(|&slot| (self.attacks[slot], self.initiative[slot]))
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(
        super::Settle,
        write_hands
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
    fn spawn_member(
        profession: Profession,
        worn: &[(EquipSlot, &ItemDefinition)],
        train: impl FnOnce(&mut Training),
    ) -> (App, Entity) {
        let mut app = App::new();
        app.add_plugins(crate::game::actors::plugin).init_resource::<crate::game::rng::GameRng>();
        let world = app.world_mut();
        let mut definitions = Vec::new();
        for &(_, definition) in worn {
            let id = definition.id.0 as usize;
            if id >= definitions.len() {
                definitions.resize_with(id + 1, ItemDefinition::default);
            }
            definitions[id] = definition.clone();
        }
        world.insert_resource(crate::game::data::Catalogs {
            items: crate::content::items::ItemCatalog(definitions),
            ..default()
        });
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
        (app, member)
    }

    fn hand(app: &App, member: Entity, slot: WeaponSlot) -> &Arm {
        &app.world().get::<Arms>(member).unwrap().all()[slot as usize]
    }

    /// Retail `ResolveCharacterAttackDamage`: empty hands roll Martial Arts
    /// 0's 1d2, the main hand's two more on the base; a punch rolls what the
    /// off hand holds as its record gives it (retail reads `Hand[1]`'s item),
    /// a shield's none.
    #[test]
    fn a_punch_rolls_the_dice_of_whatever_the_off_hand_holds() {
        let fighter = Profession::Fighter;
        let (app, member) = spawn_member(fighter, &[], |_| {});
        let main = hand(&app, member, WeaponSlot::Primary);
        assert_eq!(main.modes, EnumSet::only(AttackMode::Punch));
        let rolls = main.rolls;
        assert_eq!(rolls.punch, Dice { base: 0, count: 1, sides: 2 });
        assert_eq!(rolls.kick, Dice { base: 2, count: 1, sides: 2 });
        let (app, member) = spawn_member(fighter, &[(EquipSlot::Secondary, &shield())], |_| {});
        let main = hand(&app, member, WeaponSlot::Primary);
        assert_eq!(main.rolls.punch, Dice::default());
        let arrows = arrows();
        let (app, member) = spawn_member(fighter, &[(EquipSlot::Secondary, &arrows)], |_| {});
        let main = hand(&app, member, WeaponSlot::Primary);
        assert_eq!(main.rolls.punch, arrows.damage);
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
        let (app, member) = spawn_member(fighter, &[(EquipSlot::Primary, &sword)], train);
        let off = hand(&app, member, WeaponSlot::Secondary);
        assert_eq!(off.grip.unwrap(), Grip::Idle);
        let both = [(EquipSlot::Primary, &sword), (EquipSlot::Secondary, &dagger)];
        let (app, member) = spawn_member(fighter, &both, train);
        let off = hand(&app, member, WeaponSlot::Secondary);
        let main = hand(&app, member, WeaponSlot::Primary);
        assert!(main.grip.unwrap().weapon().is_some());
        assert!(off.grip.unwrap().weapon().is_some());
        assert_eq!(off.modes, dagger.attack_modes);
        assert!(main.rating > off.rating);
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
        let (app, member) = spawn_member(ranger, &shielded, |_| {});
        let off = hand(&app, member, WeaponSlot::Secondary);
        let main = hand(&app, member, WeaponSlot::Primary);
        assert!(main.grip.unwrap().strikes() && !off.grip.unwrap().strikes());
        let mut bow = weapon(2, EquipClass::RangedWeapon, Skill::Bow);
        bow.kind = ItemKind::LONGBOW;
        bow.reach = Reach::Long;
        bow.damage = Dice { base: 2, count: 1, sides: 4 };
        let (app, member) = spawn_member(ranger, &[(EquipSlot::Primary, &bow)], |_| {});
        let main = hand(&app, member, WeaponSlot::Primary);
        assert_eq!(main.grip.unwrap(), Grip::Idle);
        let mut arrows = arrows();
        arrows.effects.chances[AttackEffect::Poison] = 10;
        let loaded = [(EquipSlot::Primary, &bow), (EquipSlot::Secondary, &arrows)];
        let (app, member) = spawn_member(ranger, &loaded, |_| {});
        let off = hand(&app, member, WeaponSlot::Secondary);
        assert!(
            hand(&app, member, WeaponSlot::Primary).grip.unwrap().strikes()
                && !off.grip.unwrap().strikes()
        );
        assert_eq!(hand(&app, member, WeaponSlot::Primary).loaded.unwrap(), arrows.attack_modes);
        assert_eq!(hand(&app, member, WeaponSlot::Primary).rolls.dice, arrows.damage);
        assert_eq!(
            hand(&app, member, WeaponSlot::Primary).effects.chances[AttackEffect::Poison],
            10
        );
        let mut app = app;
        let world = app.world_mut();
        let abilities = world.query_filtered::<&Abilities, With<Calling>>().single(world).unwrap();
        let strength = abilities.0[Attribute::Strength] as i32;
        let from_strength = match strength {
            ..50 => -(50 - strength),
            50 => 0,
            _ => 2 * strength - 100,
        };
        assert_eq!(hand(&app, member, WeaponSlot::Primary).damage, 20 + from_strength);
    }
}
