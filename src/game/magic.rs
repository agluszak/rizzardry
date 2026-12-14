//! Spellcasting (`docs/rules/casting.md`): the spells a character has learned,
//! the spell points of each realm, and the rules of a cast, each a function of
//! the facts it is about.
//!
//! - [`may`]: who may cast what, from what, and when (2)
//! - [`power`]: the power of a cast and the strength it goes off at (3)
//! - [`roll`]: how likely a cast is to fail, and what a roll becomes (4)
//! - [`reach`]: whom a cast reaches, and what a backfire turns it on (5)
//! - [`cost`]: what a cast costs and trains (7)
//! - [`workings`]: what a utility spell does once it comes off (8)
//!
//! What lands is [`crate::game::hits`]. A cast is one chain, for a learned
//! spell and an item's, in a fight and out of it: [`casting`] reads the facts,
//! asks the rules in the order of the page and makes happen what they decide;
//! a utility spell then does its own thing, one observer to a kind.

pub mod aim;
pub mod castable;
pub mod casting;
pub mod cost;
pub(crate) mod dialogue;
pub mod landed;
pub mod may;
pub mod occasion;
pub(crate) mod pointcasts;
pub mod portals;
pub mod power;
pub mod reach;
pub mod roll;
pub(crate) mod traps;
pub(crate) mod utilities;
pub mod workings;

use bevy::prelude::*;
use enum_map::EnumMap;
use enumset::EnumSet;

use crate::content::characters::Trait;
use crate::content::characters::{Realm, Skill};
use crate::content::spells::{SpellDefinition, SpellId, Spellbook, min_caster_level};
use crate::game::GameplaySet;
use crate::game::characters::{Calling, Profession, Training};
use crate::game::combat::Battle;
use crate::game::rng::GameRng;

/// Skill eligibility combines profile rules with the actual learned spell set.
pub(crate) fn available_skills(
    (calling, abilities, traits): (&Calling, &crate::game::actors::Abilities, EnumSet<Trait>),
    known: &EnumMap<Realm, castable::Known>,
) -> EnumSet<Skill> {
    let can_use = |skill| crate::game::characters::skill_available(calling, abilities, skill);
    let may_cast = calling.profession.row().books.iter().any(|book| can_use(book.skill()));
    let cannot_learn = traits.contains(Trait::CannotLearn);
    EnumSet::<Skill>::all()
        .iter()
        .filter(|&skill| {
            if skill as usize >= Skill::Wizardry as usize
                && (skill as usize) < Skill::PowerStrike as usize
                && cannot_learn
            {
                return false;
            }
            skill.realm().map_or_else(|| can_use(skill), |realm| may_cast && known[realm].count > 0)
        })
        .collect()
}

/// An actor's spell points, realm by realm: the most each can hold, a
/// figure written by [`crate::game::actors::figures::spell_points`] from the
/// spells learned, the level, Piety and the magic skills; and what is spent
/// of it. What is left is the most less what is spent, so when the most moves
/// what is left moves with it (retail `RebuildRealmSpellPointCeilings`); a
/// loss of the most can leave a realm below nothing, and its return does not
/// refill it for free. A fraction of a point recovered waits for the next.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct SpellPoints {
    most: EnumMap<Realm, u32>,
    spent: EnumMap<Realm, i32>,
    pub fraction: EnumMap<Realm, f32>,
}

impl SpellPoints {
    /// The most a realm can hold.
    pub fn most(&self, realm: Realm) -> u32 {
        self.most[realm]
    }

    pub fn current(&self, realm: Realm) -> i32 {
        self.most[realm] as i32 - self.spent[realm]
    }

    pub fn available(&self, realm: Realm) -> u32 {
        self.current(realm).max(0) as u32
    }

    /// The points of every realm together, and the most they could be.
    pub fn total(&self) -> (u32, u32) {
        self.most.iter().fold((0, 0), |(have, total), (realm, &most)| {
            (have + (most as i32 - self.spent[realm]).max(0) as u32, total + most)
        })
    }

    pub fn drain_realm(&mut self, realm: Realm, amount: u32) -> u32 {
        let taken = amount.min(self.available(realm));
        self.spend(realm, taken);
        taken
    }

    /// Record spending after the caller has checked what is available.
    pub fn spend(&mut self, realm: Realm, amount: u32) {
        self.spent[realm] += amount as i32;
    }

    /// Drain randomly chosen realms, at most fifty draws (retail
    /// `DrainCharacterSpellPoints`). Fractional recovery is not spent.
    pub fn drain(&mut self, amount: u32, rng: &mut GameRng) -> u32 {
        let mut remaining = amount;
        for _ in 0..50 {
            if remaining == 0 {
                break;
            }
            let realm = Realm::try_from(rng.below(6) as u8).unwrap();
            remaining -= self.drain_realm(realm, remaining);
        }
        amount - remaining
    }

    /// Restore the largest realm deficits first (retail
    /// `RestoreCharacterSpellPointsEvenly`). Ties keep the initial deficit order
    /// (initial ties use realm order). Excess is wasted; recovery fractions stay.
    pub fn restore_evenly(&mut self, amount: u32) -> u32 {
        let mut realms = self.spent.into_array();
        let mut order =
            [Realm::Fire, Realm::Water, Realm::Air, Realm::Earth, Realm::Mental, Realm::Divine];
        let mut left = amount;
        order.sort_unstable_by_key(|&realm| (std::cmp::Reverse(self.spent[realm]), realm as u8));
        for count in 1..=order.len() {
            let at = order[count - 1] as usize;
            let ceiling = realms[at].max(0) as u32;
            let floor = order.get(count).map_or(0, |&next| realms[next as usize].max(0) as u32);
            let restored = u64::from(ceiling - floor) * count as u64;
            if restored > u64::from(left) {
                let (each, extra) = (left / count as u32, left as usize % count);
                for (i, &realm) in order[..count].iter().enumerate() {
                    realms[realm as usize] -= (each + u32::from(i < extra)) as i32;
                }
                left = 0;
                break;
            }
            left -= restored as u32;
            if restored != 0 {
                for &realm in &order[..count] {
                    realms[realm as usize] = floor as i32;
                }
            }
            if left == 0 || floor == 0 {
                break;
            }
        }
        self.spent = EnumMap::from_array(realms);
        amount - left
    }

    /// Each realm gains `amount` points, or loses them when negative, as
    /// what is worn gives or takes a minute (retail `GameTurnsPassedChar`).
    pub fn adjust(&mut self, amount: i32) {
        for realm in EnumSet::<Realm>::all() {
            if amount < 0 {
                self.drain_realm(realm, (-amount) as u32);
            } else if self.spent[realm] > 0 {
                self.spent[realm] = (self.spent[realm] - amount).max(0);
            }
        }
    }

    /// Whether any realm is short of its most.
    pub fn short(&self) -> bool {
        self.spent.values().any(|&spent| spent > 0)
    }

    /// Full pools need no write unless a previous operation left a fraction
    /// for the aging boundary to clear.
    pub(crate) fn needs_recovery(&self) -> bool {
        self.short() || self.fraction.values().any(|&fraction| fraction != 0.0)
    }

    /// Recover over `ticks` aging ticks at `(0.65·most + 20)/240` per tick
    /// times `scale` (retail aging, `GameplayTime.cpp`).
    pub fn recover(&mut self, ticks: u32, scale: f32) {
        for (realm, &most) in &self.most {
            if self.spent[realm] <= 0 {
                self.fraction[realm] = 0.0;
                continue;
            }
            self.fraction[realm] += ticks as f32 * (0.65 * most as f32 + 20.0) / 240.0 * scale;
            let whole = self.fraction[realm].trunc();
            self.fraction[realm] -= whole;
            self.spent[realm] = (self.spent[realm] - whole as i32).max(0);
            if self.spent[realm] == 0 {
                self.fraction[realm] = 0.0;
            }
        }
    }

    /// The most each realm can hold is this now; what is spent stays spent.
    pub(crate) fn set_most(&mut self, most: EnumMap<Realm, u32>) {
        self.most = most;
    }
}

/// The share of spell points recovered while health recovers at
/// `health_scale`: never under half (retail `spellScale`).
pub fn recovery_scale(health_scale: f32) -> f32 {
    health_scale.max(0.5)
}

/// Retail `GetProfessionCasterLevel`; -1 for a profession that cannot cast.
pub fn caster_level(calling: &Calling, profession: Profession) -> i32 {
    profession_caster_level(profession, calling.levels[profession])
}

/// A profession's caster level after `levels` of it; -1 if it cannot cast.
fn profession_caster_level(profession: Profession, levels: u8) -> i32 {
    profession.row().caster_offset.map_or(-1, |offset| i32::from(levels) + offset)
}

/// Total caster level for the spell's books (retail `GetTotalCasterLevel`).
/// Only positive levels of other professions count; the current one can be -1.
fn trained_level(calling: &Calling, books: EnumSet<Spellbook>) -> i32 {
    caster_level(calling, calling.profession)
        + calling
            .levels
            .iter()
            .filter(|&(profession, &levels)| {
                levels > 0
                    && profession != calling.profession
                    && !(profession.row().books & books).is_empty()
            })
            .map(|(profession, _)| caster_level(calling, profession).max(0))
            .sum::<i32>()
}

/// A trained actor casts by their profession history; a monster by its own level.
#[derive(bevy::ecs::query::QueryData)]
struct CastingLevel {
    calling: Option<&'static Calling>,
    level: &'static crate::game::actors::Level,
}

impl CastingLevelItem<'_, '_> {
    fn for_spell(&self, spell: &SpellDefinition) -> i32 {
        self.calling.map_or(self.level.0 as i32, |calling| trained_level(calling, spell.books))
    }
}

/// The books the character has ever cast from.
fn character_books(character: &Calling) -> EnumSet<Spellbook> {
    character
        .levels
        .iter()
        .filter(|&(_, &levels)| levels > 0)
        .map(|(profession, _)| profession.row().books)
        .fold(character.profession.row().books, |all, books| all | books)
}

/// The book skill a spell is cast by: the best of the character's (retail
/// `GetBestSpellbookSkillForSpell`).
pub(crate) fn best_book(
    (calling, training): (&Calling, &Training),
    spell: &SpellDefinition,
) -> Skill {
    let books = spell.books & character_books(calling);
    let books = if books.is_empty() { spell.books } else { books };
    books.iter().map(Spellbook::skill).max_by_key(|&s| training.0[s]).unwrap_or(Skill::Wizardry)
}

/// Whether the character may learn a spell now (retail `CanLearnSpell`): it is
/// in one of their books and its level is within both their caster level and
/// their realm and book training.
pub fn can_learn(
    (character, traits, training): (&Calling, EnumSet<Trait>, impl Fn(Skill) -> u32),
    skills: &crate::game::actors::Skills,
    spell: &SpellDefinition,
) -> bool {
    let books = character.profession.row().books;
    if spell.id.0 == 0 || spell.id.0 >= SpellId::LEARNABLE || (spell.books & books).is_empty() {
        return false;
    }
    if traits.contains(Trait::CannotLearn)
        || caster_level(character, character.profession) <= 0
        || spell.realm.is_none()
    {
        return false;
    }
    let caster = trained_level(character, spell.books);
    let by_level = (1..=7).filter(|&l| min_caster_level(l) <= caster).max().unwrap_or(0);
    let realm_points = spell.realm.map_or(0, |r| training(r.skill()));
    let book = spell.books.iter().max_by_key(|book| training(book.skill()));
    let best = book.map_or(0, |book| skills[book.skill()]);
    let by_skill = (realm_points / 10 + best) / 15 + 1;
    spell.level <= by_level.min(by_skill)
}

/// How many first spells a new character picks: two for the pure casters,
/// none for the others (retail `CharGeneration.cpp`).
pub fn starting_picks(profession: Profession) -> usize {
    if profession_caster_level(profession, 1) > 0 { 2 } else { 0 }
}

/// Spell points per realm at a level (retail `RecalculateRealmSpellPoints`):
/// `(books + 3 * realm skill + Piety) * 0.02 * (spells known in the realm +
/// level + 1)`, rounded, where `books` is the best magic skill, half the
/// next, a quarter and an eighth of the others, at most 125; none in a realm
/// without a learned spell, and never under its dearest learned spell.
pub(crate) fn max_points(
    level: u32,
    piety: u32,
    skill: impl Fn(Skill) -> u32,
    known: &EnumMap<Realm, castable::Known>,
) -> EnumMap<Realm, u32> {
    if known.values().all(|realm| realm.count == 0) {
        return EnumMap::default();
    }
    let mut books = enum_map::EnumMap::from_fn(|book: Spellbook| skill(book.skill())).into_array();
    books.sort_unstable_by(|a, b| b.cmp(a));
    let weight =
        (books[0] as f32 + (books[1] / 2) as f32 + (books[2] / 4) as f32 + (books[3] / 8) as f32)
            .min(125.0);
    EnumMap::from_fn(|realm| {
        let castable::Known { count, dearest } = known[realm];
        if count == 0 {
            return 0;
        }
        let levels = (count + level + 1) as f32;
        let points = ((weight + 3.0 * skill(realm.skill()) as f32 + piety as f32) * 0.02 * levels
            + 0.5) as u32;
        points.max(dearest)
    })
}

/// The strength a cast's victims save against, and the percent its rolls are
/// raised by (retail `CastSpellFromSource`).
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Strength {
    pub power: u32,
    pub against: u32,
    pub boost: u32,
}

/// Whether a cast came off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Cast,
    Fizzled,
    /// It turned on the caster.
    Backfired,
}

pub struct MagicPlugin;

impl Plugin for MagicPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(casting::plugin)
            .add_message::<MagicRequest>()
            .add_message::<casting::MagicNews>()
            .add_observer(pointcasts::calls)
            .add_systems(
                Update,
                (accept_magic, pointcasts::expire_lures, pointcasts::follow_lures)
                    .chain()
                    .after(GameplaySet::Bodies)
                    .before(GameplaySet::Combat)
                    .run_if(crate::game::world::level::level_active),
            );
    }
}

/// A member asks to cast or use an item. In a fight it becomes their order
/// for the next round; otherwise it happens at once.
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct MagicRequest {
    pub caster: Entity,
    pub choice: casting::MagicChoice,
}

/// Accept magic requests (retail `ChooseAction`): in combat only record the
/// choice, except for a utility spell, which is cast at once, unless it is cast
/// at a spot, which waits for its turn as any other order; outside combat, cast
/// now.
pub fn accept_magic(
    mut requests: MessageReader<MagicRequest>,
    mut commands: Commands,
    battle: Option<Res<Battle>>,
    mut orders: Query<&mut crate::game::party::Order>,
    spells: castable::SpellSources,
) {
    for &MagicRequest { caster, choice } in requests.read() {
        let at_once = if battle.is_none() || matches!(choice.aim, reach::Aim::Device(_)) {
            true
        } else {
            let Some(spell) = spells.spell(choice.castable) else {
                commands.trigger(casting::Refused { caster, refusal: may::Refusal::NoItem });
                continue;
            };
            spell.facts.working.is_some_and(|working| !working.at_a_spot())
        };
        if at_once {
            commands.trigger(casting::Cast { caster, choice, again: false });
        } else {
            orders.get_mut(caster).unwrap().set_if_neq(crate::game::party::Order::Magic(choice));
        }
    }
}

#[cfg(test)]
pub(crate) fn test_set_points(world: &mut World, member: Entity, realm: Realm, current: i32) {
    let mut points = world.get_mut::<SpellPoints>(member).unwrap();
    points.spent[realm] = points.most[realm] as i32 - current;
}

#[cfg(test)]
pub(crate) fn test_points(world: &World, member: Entity, realm: Realm) -> i32 {
    world.get::<SpellPoints>(member).unwrap().current(realm)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::content::characters::Skill;
    use crate::content::items::{Dice, ItemCatalog, ItemDefinition, ItemId};
    use crate::content::spells::SpellCatalog;
    use crate::content::spells::{PowerChoice, Reach, Targeting, Usable};
    use crate::game::characters::{Gender, Race, Training, born};
    use crate::game::data::Catalogs;
    use crate::game::items::{Place, Put, make};
    use bevy::ecs::system::RunSystemOnce;
    use casting::{MagicChoice, MagicNews};
    use reach::Aim;

    fn load(
        world: &mut World,
        items: Vec<ItemDefinition>,
        spells: impl IntoIterator<Item = SpellDefinition>,
    ) {
        let mut definitions = vec![SpellDefinition::default(); 117];
        for spell in spells {
            let at = usize::from(spell.id.0);
            definitions[at] = spell;
        }
        world.insert_resource(Catalogs {
            items: ItemCatalog(items),
            spells: SpellCatalog::new(definitions),
            ..default()
        });
    }

    fn put(world: &mut World, id: ItemId, amount: u16, known: bool, at: Place) -> Entity {
        let item = world
            .run_system_once(move |mut commands: Commands, content: Res<Catalogs>| {
                make(&mut commands, &content.items[id], amount, known)
            })
            .unwrap();
        world.trigger(Put { item, at });
        world.flush();
        item
    }

    fn in_play(world: &mut World, party: &[Entity]) {
        crate::game::party::roster::test_party(world, party);
        world.spawn(crate::game::world::level::Level::test(default()));
        world.spawn((
            crate::game::party::body::PartyBody::default(),
            avian3d::prelude::Position::default(),
        ));
    }

    fn cast(app: &mut App, caster: Entity, castable: castable::Source, aim: Aim) -> Vec<MagicNews> {
        app.world_mut().write_message(MagicRequest {
            caster,
            choice: MagicChoice { castable, power: 1, aim },
        });
        app.update();
        app.world_mut().resource_mut::<Messages<MagicNews>>().drain().collect()
    }

    /// Magic as the game has it.
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_resource::<crate::game::factions::Factions>()
            .init_resource::<crate::game::time::GameClock>()
            .add_message::<crate::game::factions::FactionNews>()
            .init_resource::<crate::game::difficulty::Difficulty>()
            .init_resource::<avian3d::collider_tree::ColliderTrees>()
            .insert_resource(GameRng::seeded(3))
            .add_message::<crate::game::combat::CombatNews>()
            .add_plugins((
                crate::game::hits::HitsPlugin,
                crate::game::items::plugin,
                crate::game::actors::plugin,
                MagicPlugin,
            ));
        app
    }

    pub(crate) fn heal_wounds() -> SpellDefinition {
        SpellDefinition {
            id: SpellId::HEAL_WOUNDS,
            name: "Heal Wounds".into(),
            realm: Some(Realm::Divine),
            level: 1,
            cost: 3,
            books: Spellbook::Divinity | Spellbook::Alchemy | Spellbook::Psionics,
            power: PowerChoice::ChosenOrRepeat,
            reach: Reach::Long,
            targeting: Targeting::Ally,
            usable: Usable::Always,
            dice: Some(Dice { base: 0, count: 4, sides: 4 }),
            ..default()
        }
    }

    #[test]
    fn using_items_spends_a_dose_or_a_charge_and_the_last_dose_still_heals() {
        use crate::content::items::{EquipClass, QuantityKind, UseType};
        use crate::content::spells::ItemSpell;
        use crate::game::characters::Vitals;
        use crate::game::inventory::EquipSlot;
        use crate::game::items::{Charges, Count};
        use may::Refusal;
        let mut app = app();
        let potion = ItemDefinition {
            id: ItemId(0),
            name: "Potion of Light Heal".into(),
            class: EquipClass::Potion,
            use_type: UseType::Potion,
            quantity: QuantityKind::Stack,
            stack_limit: 5,
            spell: Some(ItemSpell { spell: SpellId::HEAL_WOUNDS, power: 1 }),
            ..default()
        };
        let wand = ItemDefinition {
            id: ItemId(1),
            name: "Healing Wand".into(),
            armor_class_bonus: 1,
            class: EquipClass::MiscMagic,
            use_type: UseType::Charged,
            quantity: QuantityKind::Charges,
            professions: enumset::EnumSet::all(),
            races: enumset::EnumSet::all(),
            genders: enumset::EnumSet::all(),
            spell: Some(ItemSpell { spell: SpellId::HEAL_WOUNDS, power: 1 }),
            ..default()
        };
        let world = app.world_mut();
        load(world, vec![potion, wand], [heal_wounds()]);
        let member =
            world.spawn(born("Drinker", Race::Human, Gender::Male, Profession::Fighter)).id();
        world.get_mut::<Vitals>(member).unwrap().health.current = 1;
        let potion_id = put(world, ItemId(0), 2, true, Place::packed(member, 0));
        let wand_id = put(world, ItemId(1), 1, true, Place::worn(member, EquipSlot::Misc1));
        in_play(world, &[member]);
        let request = |app: &mut App, item| {
            cast(app, member, castable::Source::Item(item), Aim::Body(member)).into_iter().next()
        };
        let hp = |app: &App| app.world().get::<Vitals>(member).unwrap().health.current;
        let doses = |app: &App| app.world().get::<Count>(potion_id).map(|count| count.of);
        assert!(matches!(request(&mut app, potion_id), Some(MagicNews::Done(_))));
        assert_eq!(doses(&app), Some(1));
        let before = hp(&app);
        assert!(before > 1, "4d4 heals at power 1");
        // Hurt again, and drink the last one: it is gone, and it heals.
        app.world_mut().get_mut::<Vitals>(member).unwrap().health.current = 1;
        assert!(matches!(request(&mut app, potion_id), Some(MagicNews::Done(_))));
        assert_eq!(doses(&app), None, "the last dose is used up");
        assert!(hp(&app) > 1, "the effect outlives the potion");
        assert!(matches!(
            request(&mut app, potion_id),
            Some(MagicNews::Refused { refusal: Refusal::NoItem, .. })
        ));
        // A charged item keeps its body when emptied, and refuses then.
        assert!(matches!(request(&mut app, wand_id), Some(MagicNews::Done(_))));
        assert_eq!(app.world().get::<Charges>(wand_id).unwrap().left, 0);
        assert!(matches!(
            request(&mut app, wand_id),
            Some(MagicNews::Refused { refusal: Refusal::NoCharges, .. })
        ));
    }

    /// A utility spell is cast like any other up to the point where it lands: it
    /// is paid for in points and stamina (cost 2 at power 1 is 2 points, and a
    /// level 1 spell at power 1 tires by 1 + 1 = 2), and then does its own
    /// thing: Identify Item reveals what the party holds; Set Portal saves
    /// where the party stands on its caster.
    #[test]
    fn a_utility_spell_is_paid_for_like_any_cast_and_then_does_its_own_thing() {
        use crate::content::items::QuantityKind;
        use crate::game::characters::Vitals;
        use crate::game::items::Known;
        let mut app = app();
        let scroll = ItemDefinition {
            id: ItemId(0),
            name: "Scroll".into(),
            quantity: QuantityKind::Stack,
            stack_limit: 5,
            identify_difficulty: 3,
            ..default()
        };
        let world = app.world_mut();
        load(
            world,
            vec![scroll],
            [(SpellId::IDENTIFY_ITEM, Targeting::Item), (SpellId::SET_PORTAL, Targeting::Caster)]
                .map(|(id, targeting)| SpellDefinition {
                    id,
                    realm: Some(Realm::Divine),
                    level: 1,
                    cost: 2,
                    books: Spellbook::Divinity.into(),
                    targeting,
                    ..default()
                }),
        );
        let member = world
            .spawn(born("Seer", Race::Human, Gender::Male, Profession::Priest))
            .insert(SpellPoints::default())
            .id();
        castable::test_learn(world, member, &[SpellId::IDENTIFY_ITEM, SpellId::SET_PORTAL]);
        let mut training = world.get_mut::<Training>(member).unwrap();
        training.0[Skill::Divinity] = 100;
        training.0[Skill::DivineMagic] = 100;
        let item = put(world, ItemId(0), 1, false, Place::packed(member, 0));
        in_play(world, &[member]);
        world.run_schedule(crate::game::actors::Settle);
        let before = test_points(world, member, Realm::Divine);
        let stamina = world.get::<Vitals>(member).unwrap().stamina.current;
        assert!(!world.get::<Known>(item).unwrap().identified);
        let castable = castable::Source::Learned(SpellId::IDENTIFY_ITEM);
        let news = cast(&mut app, member, castable, Aim::Item(item));
        let world = app.world();
        assert!(
            matches!(news.as_slice(), [MagicNews::Done(report)] if report.outcome == Outcome::Cast),
            "{news:?}"
        );
        assert!(
            world.get::<Known>(item).unwrap().identified,
            "3 a power reveals a difficulty of 3"
        );
        assert_eq!(test_points(world, member, Realm::Divine), before - 2);
        assert_eq!(world.get::<Vitals>(member).unwrap().stamina.current, stamina - 2);
        // An item wholly known is no target; the refusal costs nothing.
        let after = test_points(world, member, Realm::Divine);
        let news = cast(&mut app, member, castable, Aim::Item(item));
        let world = app.world();
        assert!(
            matches!(news.as_slice(), [MagicNews::Refused { refusal: may::Refusal::NoTarget, .. }]),
            "{news:?}"
        );
        assert_eq!(test_points(world, member, Realm::Divine), after);
        // Set Portal is cast at nothing, and its caster carries the portal.
        assert!(world.get::<portals::Portal>(member).is_none());
        let castable = castable::Source::Learned(SpellId::SET_PORTAL);
        let news = cast(&mut app, member, castable, Aim::Body(member));
        let world = app.world();
        assert!(
            matches!(news.as_slice(), [MagicNews::Done(report)] if report.outcome == Outcome::Cast),
            "{news:?}"
        );
        assert!(world.get::<portals::Portal>(member).is_some());
    }

    /// A pool whose realms can hold these, all of it spent.
    fn spent(most: &[(Realm, u32)]) -> SpellPoints {
        let mut points = SpellPoints::default();
        for &(realm, amount) in most {
            points.most[realm] = amount;
            points.spent[realm] = amount as i32;
        }
        points
    }

    #[test]
    fn mana_restoration_levels_deficits_and_wastes_excess_without_resetting_recovery() {
        let mut points = spent(&[(Realm::Fire, 10), (Realm::Water, 5), (Realm::Air, 3)]);
        points.fraction[Realm::Fire] = 0.75;
        assert_eq!(points.restore_evenly(8), 8);
        // Five go to Fire; then the equal deficits share, in realm order.
        assert_eq!((points.current(Realm::Fire), points.current(Realm::Water)), (7, 1));
        assert_eq!(points.current(Realm::Air), 0);
        assert_eq!(points.restore_evenly(100), 10);
        assert!(!points.short());
        assert_eq!(points.restore_evenly(5), 0);

        // The larger initial deficit wins ties even when it is later in realm
        // order. Once all three reach the same deficit they keep that priority.
        let mut points = spent(&[(Realm::Fire, 2), (Realm::Water, 2), (Realm::Air, 7)]);
        assert_eq!(points.restore_evenly(7), 7);
        assert_eq!(
            (points.current(Realm::Fire), points.current(Realm::Water), points.current(Realm::Air)),
            (1, 0, 6)
        );
    }

    #[test]
    fn restorative_items_pay_once_and_keep_their_target() {
        use crate::content::items::{EquipClass, QuantityKind, UseType};
        use crate::content::spells::ItemSpell;
        use crate::game::characters::{Condition, Lasting, Vitals};
        use crate::game::items::Count;

        for id in [
            SpellId::RESTORE_HEALTH,
            SpellId::RESTORE_MAGIC,
            SpellId::SMELLING_SALTS,
            SpellId::CURE_POISON,
        ] {
            let mut app = app();
            let definition = ItemDefinition {
                id: ItemId(0),
                class: EquipClass::Potion,
                use_type: if id == SpellId::SMELLING_SALTS {
                    UseType::Thrown
                } else {
                    UseType::Potion
                },
                quantity: QuantityKind::Stack,
                stack_limit: 5,
                professions: EnumSet::all(),
                races: EnumSet::all(),
                genders: EnumSet::all(),
                spell: Some(ItemSpell { spell: id, power: 4 }),
                ..default()
            };
            let world = app.world_mut();
            load(
                world,
                vec![definition],
                [
                    heal_wounds(),
                    SpellDefinition {
                        id,
                        realm: Some(Realm::Divine),
                        targeting: Targeting::Ally,
                        dice: Some(Dice { base: 0, count: 1, sides: 1 }),
                        ..default()
                    },
                ],
            );
            let user =
                world.spawn(born("User", Race::Human, Gender::Male, Profession::Priest)).id();
            world.get_mut::<Training>(user).unwrap().0[Skill::ThrowingAndSling] = 100;
            let stack_id = put(world, ItemId(0), 2, true, Place::packed(user, 0));
            let mut ailing = crate::game::characters::Conditions::default();
            ailing.afflict(Condition::Asleep, Lasting::Rounds(8));
            ailing.afflict(Condition::Unconscious, Lasting::Rounds(8));
            ailing.poison(Lasting::Rounds(20), 10);
            let ally = world
                .spawn(born("Ally", Race::Human, Gender::Male, Profession::Priest))
                .insert((ailing, SpellPoints::default()))
                .id();
            castable::test_learn(world, ally, &[SpellId::HEAL_WOUNDS]);
            let mut vitals = world.get_mut::<Vitals>(ally).unwrap();
            vitals.health.current = 1;
            vitals.stamina.current = 1;
            test_set_points(world, ally, Realm::Divine, 0);
            in_play(world, &[user, ally]);
            let user_before = world.get::<Vitals>(user).unwrap().clone();
            let ailed_before =
                world.get::<crate::game::characters::Conditions>(user).unwrap().clone();
            let news = cast(&mut app, user, castable::Source::Item(stack_id), Aim::Body(ally));
            let world = app.world();
            assert!(matches!(news.as_slice(), [MagicNews::Done(_), ..]), "{id:?}: {news:?}");
            assert_eq!(world.get::<Count>(stack_id).unwrap().of, 1);
            let user_after = world.get::<Vitals>(user).unwrap();
            assert_eq!(user_after.health.current, user_before.health.current);
            assert_eq!(
                world.get::<crate::game::characters::Conditions>(user).unwrap(),
                &ailed_before
            );
            let fatigue = user_before.stamina.current - user_after.stamina.current;
            if id == SpellId::SMELLING_SALTS {
                assert_eq!(fatigue, 10);
            } else {
                assert!((1..=2).contains(&fatigue), "using an item still pays its normal fatigue");
            }
            let vitals = world.get::<Vitals>(ally).unwrap();
            let ailing = world.get::<crate::game::characters::Conditions>(ally).unwrap();
            match id {
                SpellId::RESTORE_HEALTH => {
                    assert_eq!(vitals.health.current, 5, "power four heals 4d1");
                    assert_eq!(
                        vitals.stamina.current, 9,
                        "stamina rolls twice the dice, independently"
                    );
                }
                SpellId::RESTORE_MAGIC => {
                    assert!(test_points(world, ally, Realm::Divine) > 0);
                    assert_eq!((vitals.health.current, vitals.stamina.current), (1, 1));
                }
                SpellId::SMELLING_SALTS => {
                    assert!(!ailing.has(Condition::Asleep) && !ailing.has(Condition::Unconscious))
                }
                // Power four takes sixteen rounds off, and the poison weakens
                // by the same share, as aging would (retail
                // `TickCharacterCondition`).
                SpellId::CURE_POISON => {
                    assert_eq!(ailing.lasting(Condition::Poisoned), Some(Lasting::Rounds(4)));
                    assert_eq!(ailing.poison, 2);
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn lowered_capacity_keeps_debt_until_the_capacity_returns() {
        let mut points = spent(&[(Realm::Divine, 20)]);
        points.spent[Realm::Divine] = 19;
        let mut low = EnumMap::default();
        low[Realm::Divine] = 10;
        points.set_most(low);
        assert_eq!(points.current(Realm::Divine), -9);
        assert_eq!(points.drain_realm(Realm::Divine, 5), 0);
        assert_eq!(power::affordable(points.available(Realm::Divine), 1), 0);
        low[Realm::Divine] = 20;
        points.set_most(low);
        assert_eq!(points.current(Realm::Divine), 1);
    }

    #[test]
    fn points_recover_by_retail_rate_and_never_beyond_the_maximum() {
        let mut points = spent(&[(Realm::Divine, 20)]);
        // (0.65·20 + 20)/240 = 0.1375 a tick at half rate: 0.06875.
        points.recover(100, recovery_scale(0.0));
        assert_eq!(points.current(Realm::Divine), 6);
        points.recover(10_000, 1.0);
        assert_eq!(points.current(Realm::Divine), 20);
        points.spent[Realm::Divine] = -5;
        points.fraction[Realm::Divine] = 0.5;
        points.recover(1, 1.0);
        assert_eq!(points.current(Realm::Divine), 25, "retail skips full realms");
        assert!(!points.needs_recovery());
    }
}
