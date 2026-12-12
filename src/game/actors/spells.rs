//! The spells laid on an actor, or on the party for all its members
//! (`docs/rules/actors.md`, "Spells laid").
//!
//! A spell laid is an entity, [`LaidOn`] its bearer. What it is and does is
//! its components: how long it lasts ([`Turns`]), what it adds to its
//! bearer's numbers ([`Bonus`]), what it can still absorb ([`Absorbs`]),
//! whether it outlasts a fight ([`CombatOnly`]). Being laid and being
//! lifted are that entity's coming and going, and each refits the bearer.

use bevy::ecs::{entity_disabling::Disabled, query::Allow, system::SystemParam};
use bevy::prelude::*;
use enum_map::EnumMap;

use crate::content::characters::{Attribute, Realm};
use crate::content::items::Dice;
use crate::content::spells::{
    Amount, Boost, Pulse, Pulsing, SpellDefinition, SpellId, Spread, WhileLaid,
};
use crate::game::data::Catalogs;
use crate::game::hits::definitions::{Rows, row};
use crate::game::hits::effects::Strike;
use crate::game::magic::{Strength, power};
use crate::game::party::roster::PartyMember;

/// A spell laid: which, and the power and boost it was cast at. Razor Cloak
/// and Eye for an Eye lose a point of power each time they answer.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Enchantment {
    pub spell: SpellId,
    pub power: u32,
    pub boost: u32,
}

impl Enchantment {
    /// An amount raised by the cast's boost.
    pub fn scaled(&self, amount: u32) -> u32 {
        amount + amount * self.boost / 100
    }

    /// An amount raised by the cast's boost, rounded.
    pub fn adjusted(&self, amount: u32) -> u32 {
        ((self.boost + 100) * amount + 50) / 100
    }

    /// What a row's amount comes to at this power and boost.
    fn amount(&self, amount: &Amount) -> i32 {
        let base = amount.per_power * self.power as i32 + amount.plus;
        let base = if amount.halved_up { (base + 1) / 2 } else { base };
        let raised = match amount.boost {
            Boost::Unboosted => base,
            Boost::Rounded => self.adjusted(base as u32) as i32,
            Boost::Scaled => self.scaled(base as u32) as i32,
        };
        amount.cap.map_or(raised, |cap| raised.min(cap))
    }
}

/// Who a spell is laid on: an actor, or the party, whose spells hold for
/// every member, those who join after the casting too.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[relationship(relationship_target = Spells)]
pub struct LaidOn(pub Entity);

/// The spells laid on a bearer, which go with it.
#[derive(Component, Debug, Default)]
#[relationship_target(relationship = LaidOn, linked_spawn)]
pub struct Spells(Vec<Entity>);

/// The turns a spell has left. One laid without them lasts until lifted.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turns(pub u32);

/// It lasts only a fight.
#[derive(Component, Debug)]
pub struct CombatOnly;

/// It pulses as each round ends, as its row says: the clouds and burning on
/// whoever they hang over, and Ring of Fire about the party. What each pulse
/// does, and how strongly, is settled as it is laid; Purify Air weighs the
/// cloud's level.
#[derive(Component, Debug)]
pub struct Pulses {
    pub pulse: Pulse,
    pub strike: Strike,
}

/// What Guardian Angel can still absorb, rolled as it was laid.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Absorbs(pub u32);

/// What a spell adds to its bearer's numbers while it is laid; refit sums
/// these over the spells on an actor and on its party.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct Bonus {
    /// Armour against being struck at all.
    pub armour: i32,
    /// Armour against being pierced where struck.
    pub penetration: i32,
    pub to_hit: i32,
    pub resistance: EnumMap<Realm, i32>,
    pub attributes: EnumMap<Attribute, u32>,
    /// Percent chance a missile is turned aside.
    pub missiles: u32,
    /// Percent cut off damage.
    pub reduction: i32,
    /// The share of a stride added to a combat move.
    pub stride: f32,
    /// Sight percentage points lost by eyes behind the bearer.
    pub concealment: u32,
    /// The bearer is warned of what is about.
    pub warns: bool,
    /// The bearer finds what is hidden as they search.
    pub reveals: bool,
    /// The bearer can breathe as a Dracon does.
    pub breath: bool,
}

impl std::ops::AddAssign for Bonus {
    fn add_assign(&mut self, other: Self) {
        self.armour += other.armour;
        self.penetration += other.penetration;
        self.to_hit += other.to_hit;
        self.missiles += other.missiles;
        self.reduction += other.reduction;
        self.stride += other.stride;
        self.concealment += other.concealment;
        self.warns |= other.warns;
        self.reveals |= other.reveals;
        self.breath |= other.breath;
        for (realm, amount) in other.resistance {
            self.resistance[realm] += amount;
        }
        for (attribute, amount) in other.attributes {
            self.attributes[attribute] += amount;
        }
    }
}

/// What a spell adds while laid, at the power and boost it was cast at, from
/// its row in `assets/tables/spells_laid.ron`.
fn bonus(laid: Enchantment, row: &WhileLaid) -> Bonus {
    let amount = |amount: &Option<Amount>| amount.map_or(0, |amount| laid.amount(&amount));
    fn spread<T: PartialEq>(laid: Enchantment, spread: &Option<Spread<T>>, kind: T) -> i32 {
        spread
            .as_ref()
            .filter(|spread| spread.covers(kind))
            .map_or(0, |spread| laid.amount(&spread.amount))
    }
    Bonus {
        armour: amount(&row.armour),
        penetration: amount(&row.penetration),
        to_hit: amount(&row.to_hit),
        resistance: EnumMap::from_fn(|realm| spread(laid, &row.resistance, realm)),
        attributes: EnumMap::from_fn(|attribute| spread(laid, &row.attributes, attribute) as u32),
        missiles: amount(&row.missiles) as u32,
        reduction: amount(&row.reduction),
        stride: laid.power as f32 * row.stride_per_power,
        concealment: amount(&row.concealment) as u32,
        warns: row.warns,
        reveals: row.reveals,
        breath: row.breath,
    }
}

/// The relationship already records what changed. A last spell or a party
/// seat can disappear entirely, so include removals in the same read.
#[derive(SystemParam)]
pub(super) struct SpellChanges<'w, 's> {
    changed: Query<'w, 's, (), Changed<Spells>>,
    removed: RemovedComponents<'w, 's, Spells>,
    membership: Query<'w, 's, Ref<'static, PartyMember>>,
    left: RemovedComponents<'w, 's, PartyMember>,
}

impl SpellChanges<'_, '_> {
    pub fn for_actor(&mut self) -> impl Fn(Entity) -> bool + '_ {
        let removed: bevy::ecs::entity::EntityHashSet = self.removed.read().collect();
        let left: bevy::ecs::entity::EntityHashSet = self.left.read().collect();
        move |actor| {
            let changed = |bearer| self.changed.contains(bearer) || removed.contains(&bearer);
            changed(actor)
                || left.contains(&actor)
                || self
                    .membership
                    .get(actor)
                    .is_ok_and(|member| member.is_changed() || changed(member.0))
        }
    }
}

/// The spells laid, to read.
#[derive(SystemParam)]
pub struct Laid<'w, 's> {
    members: Query<'w, 's, &'static PartyMember>,
    bearers: Query<'w, 's, &'static Spells>,
    spells: Query<
        'w,
        's,
        (&'static Enchantment, &'static Bonus, Option<&'static Turns>),
        Allow<Disabled>,
    >,
}

impl Laid<'_, '_> {
    fn on(&self, bearer: Entity) -> impl Iterator<Item = (&Enchantment, &Bonus)> {
        entities(&self.bearers, bearer).map(|spell| {
            let (laid, bonus, _) = self.spells.get(spell).expect("a spell laid");
            (laid, bonus)
        })
    }

    /// Every spell on a bearer with the turns it has left, for whoever
    /// lists them.
    pub fn listed(&self, bearer: Entity) -> impl Iterator<Item = (Enchantment, Option<u32>)> + '_ {
        entities(&self.bearers, bearer).map(|spell| {
            let (laid, _, turns) = self.spells.get(spell).expect("a spell laid");
            (*laid, turns.map(|turns| turns.0))
        })
    }

    pub fn get(&self, bearer: Entity, spell: SpellId) -> Option<Enchantment> {
        self.on(bearer).map(|(laid, _)| *laid).find(|laid| laid.spell == spell)
    }

    pub fn has(&self, bearer: Entity, spell: SpellId) -> bool {
        self.get(bearer, spell).is_some()
    }

    pub fn for_actor(&self, actor: Entity) -> Bonus {
        let mut own = self.bonus(actor);
        if let Ok(member) = self.members.get(actor) {
            own += self.bonus(member.0);
        }
        own
    }

    /// What the spells on a bearer add together.
    pub fn bonus(&self, bearer: Entity) -> Bonus {
        self.on(bearer).fold(Bonus::default(), |mut sum, (_, bonus)| {
            sum += *bonus;
            sum
        })
    }
}

/// The spells laid, to lay, spend and lift.
#[derive(SystemParam)]
pub struct Laying<'w, 's> {
    commands: Commands<'w, 's>,
    content: Res<'w, Catalogs>,
    bearers: Query<'w, 's, &'static Spells>,
    spells: Query<
        'w,
        's,
        (&'static mut Enchantment, Option<&'static mut Turns>, Option<&'static mut Absorbs>),
    >,
    pulses: Query<'w, 's, Option<&'static Pulses>, With<Enchantment>>,
    combat_only: Query<'w, 's, (), With<CombatOnly>>,
}

impl Laying<'_, '_> {
    fn on(&self, bearer: Entity) -> impl Iterator<Item = (Entity, Enchantment)> + '_ {
        entities(&self.bearers, bearer)
            .map(|entity| (entity, *self.spells.get(entity).expect("a spell laid").0))
    }

    fn find(&self, bearer: Entity, spell: SpellId) -> Option<(Entity, Enchantment)> {
        self.on(bearer).find(|(_, laid)| laid.spell == spell)
    }

    pub fn get(&self, bearer: Entity, spell: SpellId) -> Option<Enchantment> {
        self.find(bearer, spell).map(|(_, laid)| laid)
    }

    fn answering<T>(
        &self,
        bearer: Entity,
        answer: impl Fn(&SpellDefinition) -> Option<T>,
    ) -> Option<(Entity, Enchantment, T)> {
        self.on(bearer).find_map(|(entity, laid)| {
            Some((entity, laid, answer(&self.content.spells[laid.spell])?))
        })
    }

    /// Lay a spell on a bearer for `turns`, in place of the same spell
    /// already there; a personal one only if at least as strong.
    /// `absorbs` is what Guardian Angel takes before it is spent. Whether
    /// it was laid.
    pub fn lay(&mut self, bearer: Entity, laid: Enchantment, turns: u32, absorbs: u32) -> bool {
        let old = self.find(bearer, laid.spell);
        let definition = &self.content.spells[laid.spell];
        let facts = &definition.facts;
        let weaker = facts.personal && old.is_some_and(|(_, old)| laid.power < old.power);
        if turns == 0 || weaker {
            return false;
        }
        if let Some((old, _)) = old {
            self.commands.entity(old).despawn();
        }
        let mut spell =
            self.commands.spawn((laid, bonus(laid, &facts.laid), Turns(turns), LaidOn(bearer)));
        if facts.only_in_a_fight {
            spell.insert(CombatOnly);
        }
        if let Some(pulse) = facts.pulse {
            // Ring of Fire about the party is as strong as three times its
            // power; any other pulse is as strong as its casting.
            let strength = if pulse.on == Pulsing::AroundParty {
                Strength { power: laid.power, boost: 0, against: laid.power * 3 }
            } else {
                power::strength(0, laid.power, laid.boost, definition)
            };
            let rows = Rows::Pulse(laid.spell);
            let strike = Strike::new(rows, strength, None);
            spell.insert(Pulses { pulse, strike });
        }
        if row(definition).is_some_and(|row| row.absorbs) {
            spell.insert(Absorbs(absorbs));
        }
        true
    }

    /// A slowing for `lasting` first spends itself on a spell of the bearer's
    /// that answers one (Haste): only what is left of it slows, and one
    /// without end ends that spell outright (retail `InflictCharacterCondition`,
    /// `InflictMonsterCondition`). What is left of the slowing, if any.
    pub fn slow(
        &mut self,
        bearer: Entity,
        lasting: crate::game::characters::Lasting,
    ) -> Option<crate::game::characters::Lasting> {
        use crate::game::characters::Lasting;
        let Some((haste, _, ())) = self.answering(bearer, |definition| {
            row(definition).filter(|row| row.answers_slowing).map(|_| ())
        }) else {
            return Some(lasting);
        };
        match lasting {
            Lasting::Indefinite => {
                self.commands.entity(haste).despawn();
                Some(lasting)
            }
            Lasting::Rounds(turns) => {
                let (_, left, _) = self.spells.get_mut(haste).expect("a spell laid");
                let spent = if let Some(mut left) = left {
                    let spent = left.0.min(turns);
                    left.wear(haste, turns, &mut self.commands);
                    spent
                } else {
                    0
                };
                (turns > spent).then_some(Lasting::Rounds(turns - spent))
            }
        }
    }

    /// Purify Air shortens each cloud hanging over a bearer by `strength`
    /// less the cloud's own level.
    pub fn purify(&mut self, bearer: Entity, strength: u32) {
        for entity in entities(&self.bearers, bearer) {
            let cloud = self.pulses.get(entity).expect("a spell laid");
            if let Some(cloud) = cloud.filter(|cloud| cloud.pulse.on == Pulsing::Bearer)
                && let (_, Some(mut turns), _) = self.spells.get_mut(entity).expect("a spell laid")
            {
                let level = cloud.strike.rows.spell().map_or(0, |id| self.content.spells[id].level);
                turns.wear(entity, strength.saturating_sub(level), &mut self.commands);
            }
        }
    }

    /// Anti-Magic ends the spells on a bearer that would outlast a fight.
    pub fn dispel(&mut self, bearer: Entity) {
        for entity in entities(&self.bearers, bearer) {
            if !self.combat_only.contains(entity) {
                self.commands.entity(entity).despawn();
            }
        }
    }

    /// A spell that absorbs (Guardian Angel) takes what it can of `amount`
    /// of damage to a bearer; what gets through is returned. One exactly
    /// spent stays until a blow gets past it, then lifts (as retail keeps
    /// it).
    pub fn absorb(&mut self, bearer: Entity, amount: u32) -> u32 {
        let absorbing = entities(&self.bearers, bearer)
            .find(|&e| self.spells.get(e).expect("a spell laid").2.is_some());
        let Some(entity) = absorbing else { return amount };
        let (.., angel) = self.spells.get_mut(entity).expect("a spell laid");
        let mut angel = angel.expect("it absorbs");
        if amount <= angel.0 {
            angel.0 -= amount;
            return 0;
        }
        let through = amount - angel.0;
        angel.0 = 0;
        self.commands.entity(entity).despawn();
        through
    }

    /// A spell on a bearer that answers close blows (Razor Cloak) answers
    /// one: what it was as it answered.
    pub fn answer_blow(&mut self, bearer: Entity) -> Option<(Enchantment, Dice)> {
        let (entity, _, dice) =
            self.answering(bearer, |spell| spell.dice.filter(|_| spell.facts.laid.answers_blows))?;
        Some((self.spend_point(entity)?, dice))
    }

    pub fn turns_back(&self, bearer: Entity) -> Option<u32> {
        self.answering(bearer, turns_back).map(|(_, laid, ())| laid.power)
    }

    pub fn turn_back(&mut self, bearer: Entity) -> Option<Enchantment> {
        let (entity, _, ()) = self.answering(bearer, turns_back)?;
        self.spend_point(entity)
    }

    /// A spell that answers loses a point of power and lifts at none.
    fn spend_point(&mut self, entity: Entity) -> Option<Enchantment> {
        let mut laid = self.spells.get_mut(entity).expect("a spell laid").0;
        let before = *laid;
        if before.power == 0 {
            return None;
        }
        laid.power -= 1;
        if laid.power == 0 {
            self.commands.entity(entity).despawn();
        }
        Some(before)
    }
}

fn turns_back(definition: &SpellDefinition) -> Option<()> {
    row(definition).filter(|row| row.turns_back).map(|_| ())
}

fn entities<'a>(bearers: &'a Query<&Spells>, bearer: Entity) -> impl Iterator<Item = Entity> + 'a {
    bearers.get(bearer).into_iter().flat_map(|spells| spells.0.iter().copied())
}

/// Time has worn on the spells laid, by so many aging ticks. After the
/// time that passed ([`Elapsed`](crate::game::actors::time::Elapsed)): a round's last pulses land between.
#[derive(Event, Clone, Copy, Debug)]
pub struct Aged {
    pub ticks: u32,
}

/// Every spell laid lasts less by the aging ticks that passed; one with no
/// turns left is lifted.
pub fn age(aged: On<Aged>, mut spells: Query<(Entity, &mut Turns)>, mut commands: Commands) {
    for (spell, mut turns) in &mut spells {
        turns.wear(spell, aged.ticks, &mut commands);
    }
}

impl Turns {
    /// The spell lasts less by so many aging ticks; with no turns left it is
    /// lifted.
    pub(super) fn wear(&mut self, spell: Entity, ticks: u32, commands: &mut Commands) {
        self.0 -= ticks.min(self.0);
        if self.0 == 0 {
            commands.entity(spell).despawn();
        }
    }
}

/// The spells laid on what is in a level that was away wear by the time it
/// missed.
pub(crate) fn age_the_woken(
    woke: On<crate::game::world::level::Woke>,
    mut spells: Query<(Entity, &mut Turns, &LaidOn)>,
    owners: Query<Option<&crate::game::world::level::LevelOwned>>,
    mut commands: Commands,
) -> Result {
    let ticks = (woke.away_ms / crate::game::time::AGING_TICK_MS) as u32;
    for (spell, mut turns, &LaidOn(bearer)) in &mut spells {
        // The party's own are not the level's.
        if owners.get(bearer)?.is_some_and(|owner| owner.0 == woke.level) {
            turns.wear(spell, ticks, &mut commands);
        }
    }
    Ok(())
}

/// What lasts only a fight is lifted when it ends.
pub(super) fn end_fight(
    _: On<Remove<crate::game::combat::Battle>>,
    spells: Query<Entity, With<CombatOnly>>,
    mut commands: Commands,
) {
    for spell in &spells {
        commands.entity(spell).despawn();
    }
}

/// The dead keep no spells.
pub(super) fn lift_from_the_dead(
    died: On<Add<crate::game::characters::Dead>>,
    mut commands: Commands,
) {
    commands.entity(died.entity).despawn_related::<Spells>();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::spells::SpellCatalog;

    /// The test catalog: every spell has a record, with the facts the game's
    /// table gives it.
    pub(crate) fn catalog() -> Catalogs {
        let spells = (0..=255)
            .map(|id| crate::content::spells::SpellDefinition {
                id: SpellId(id),
                realm: Some(Realm::Divine),
                ..default()
            })
            .collect();
        Catalogs { spells: SpellCatalog::new(spells), ..default() }
    }

    /// What a spell adds, laid at this power and boost.
    fn bonus_at(spell: SpellId, power: u32, boost: u32) -> Bonus {
        bonus(laid(spell, power, boost), &catalog().spells[spell].facts.laid)
    }

    fn laid(spell: SpellId, power: u32, boost: u32) -> Enchantment {
        Enchantment { spell, power, boost }
    }

    /// The rows give each amount as the rule works it out.
    #[test]
    fn the_last_party_enchantment_leaves_a_members_attributes() {
        use crate::game::actors::{Attributes, Settle};
        use crate::game::characters::Vitals;
        use crate::game::party::roster::Party;

        let mut app = App::new();
        app.add_plugins(crate::game::actors::plugin);
        app.init_resource::<Catalogs>();
        let world = app.world_mut();
        let party = world.spawn(Party).id();
        let actor = world.spawn((Vitals::full(30, 30), PartyMember(party))).id();
        world.run_schedule(Settle);
        let before = world.get::<Attributes>(actor).unwrap()[Attribute::Strength];
        let mut bonus = Bonus::default();
        bonus.attributes[Attribute::Strength] = 15;
        let spell = world
            .spawn((
                Enchantment { spell: SpellId::SUPERMAN, power: 3, boost: 0 },
                bonus,
                LaidOn(party),
            ))
            .id();
        world.run_schedule(Settle);
        assert_eq!(world.get::<Attributes>(actor).unwrap()[Attribute::Strength], before + 15);
        world.despawn(spell);
        world.run_schedule(Settle);
        assert_eq!(world.get::<Attributes>(actor).unwrap()[Attribute::Strength], before);
    }

    #[test]
    fn what_a_row_adds_is_worked_out_from_the_cast() {
        // Armorplate: half the power, rounded up, raised by the boost, rounded.
        assert_eq!(bonus_at(SpellId::ARMORPLATE, 3, 0).penetration, 2);
        assert_eq!(bonus_at(SpellId::ARMORPLATE, 3, 50).penetration, 3);
        // Magic Screen guards every realm by four a power and seven.
        let screen = bonus_at(SpellId::MAGIC_SCREEN, 2, 0).resistance;
        assert!(screen.values().all(|&amount| amount == 15));
        assert_eq!(bonus_at(SpellId::MISSILE_SHIELD, 1, 0).missiles, 30);
        // Superman raises every attribute five a power, the boost rounding down.
        let superman = bonus_at(SpellId::SUPERMAN, 3, 50).attributes;
        assert!(superman.values().all(|&amount| amount == 22));
        assert_eq!(bonus_at(SpellId::CHAMELEON, 3, 0).concealment, 3);
        // Haste adds a tenth of a stride a power.
        assert_eq!(bonus_at(SpellId::HASTE, 4, 0).stride, 4.0 * 0.1);
        assert_eq!(bonus_at(SpellId::ENCHANTED_BLADE, 5, 0).to_hit, 3);
        // Body of Stone's cut is held to all of the damage.
        assert_eq!(bonus_at(SpellId::BODY_OF_STONE, 13, 0).reduction, 100);
        assert_eq!(bonus_at(SpellId::BODY_OF_STONE, 13, 0).penetration, 13);
        // A spell with no row adds nothing.
        assert_eq!(bonus_at(SpellId::FIREBALL, 7, 100), Bonus::default());
    }

    /// A personal spell is replaced only by one as strong; an angel exactly
    /// spent stays until a blow gets past it; a spell with no turns left
    /// lifts and its bearer has it no more.
    #[test]
    fn laying_spending_and_ageing_through_the_world() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        world.insert_resource(catalog());
        world.add_observer(age);
        let bearer = world.spawn_empty().id();
        let lay = |world: &mut World, spell, power, turns| {
            let laid = world
                .run_system_once(move |mut laying: Laying| {
                    laying.lay(bearer, laid(spell, power, 0), turns, 12)
                })
                .unwrap();
            world.flush();
            laid
        };
        assert!(lay(&mut world, SpellId::HASTE, 3, 5));
        assert!(!lay(&mut world, SpellId::HASTE, 2, 5), "weaker");
        assert!(lay(&mut world, SpellId::BLESS, 3, 2));
        assert!(lay(&mut world, SpellId::BLESS, 1, 2), "not personal");
        assert!(lay(&mut world, SpellId::GUARDIAN_ANGEL, 1, 5));
        let absorb = |world: &mut World, amount| {
            let through = world
                .run_system_once(move |mut laying: Laying| laying.absorb(bearer, amount))
                .unwrap();
            world.flush();
            through
        };
        assert_eq!(absorb(&mut world, 12), 0);
        assert_eq!(absorb(&mut world, 3), 3);
        assert_eq!(absorb(&mut world, 3), 3, "the angel is gone");
        let ticks = crate::game::time::Ticks { stamina: 0, aging: 2 };
        world.trigger(Aged { ticks: ticks.aging });
        world.flush();
        let on = world
            .run_system_once(move |laid: Laid| {
                laid.listed(bearer).map(|(laid, _)| laid.spell).collect::<Vec<_>>()
            })
            .unwrap();
        assert_eq!(on, [SpellId::HASTE]);
    }
}
