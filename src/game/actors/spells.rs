//! The spells laid on an actor, or on the party for all its members
//! (`docs/rules/actors.md`, "Spells laid").
//!
//! A spell laid is an entity, [`LaidOn`] its bearer. What it is and does is
//! its components: how long it lasts ([`Turns`]), what it adds to its
//! bearer's numbers ([`Bonus`]), what it can still absorb ([`Absorbs`]),
//! whether it outlasts a fight (from the spell definition). Being laid and being
//! lifted are that entity's coming and going, and each refits the bearer.

use bevy::ecs::{entity_disabling::Disabled, query::Allow, system::SystemParam};
use bevy::prelude::*;
use enum_map::EnumMap;

use crate::content::characters::{Attribute, Realm};
use crate::content::items::Dice;
use crate::content::spells::{Amount, Boost, Pulsing, SpellDefinition, SpellId, WhileLaid};
use crate::game::data::Catalogs;
use crate::game::hits::definitions::row;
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
        crate::game::magic::power::boosted(amount, self.boost)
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

/// What Guardian Angel can still absorb, rolled as it was laid.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Absorbs(pub u32);

/// What a spell adds to its bearer's numbers while it is laid; refit sums
/// these over the spells on an actor and on its party.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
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
    let resistance = row.resistance.as_ref().map(|spread| (spread, laid.amount(&spread.amount)));
    let attributes =
        row.attributes.as_ref().map(|spread| (spread, laid.amount(&spread.amount) as u32));
    Bonus {
        armour: amount(&row.armour),
        penetration: amount(&row.penetration),
        to_hit: amount(&row.to_hit),
        resistance: EnumMap::from_fn(|realm| {
            resistance.filter(|(spread, _)| spread.covers(realm)).map_or(0, |(_, amount)| amount)
        }),
        attributes: EnumMap::from_fn(|attribute| {
            attributes
                .filter(|(spread, _)| spread.covers(attribute))
                .map_or(0, |(_, amount)| amount)
        }),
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
    revised: Query<'w, 's, &'static LaidOn, Changed<Enchantment>>,
    content: Option<Res<'w, Catalogs>>,
    removed: RemovedComponents<'w, 's, Spells>,
    membership: Query<'w, 's, Ref<'static, PartyMember>>,
    left: RemovedComponents<'w, 's, PartyMember>,
}

impl SpellChanges<'_, '_> {
    pub fn for_actor(&mut self) -> impl Fn(Entity) -> bool + '_ {
        let revised: bevy::ecs::entity::EntityHashSet =
            self.revised.iter().map(|on| on.0).collect();
        let removed: bevy::ecs::entity::EntityHashSet = self.removed.read().collect();
        let left: bevy::ecs::entity::EntityHashSet = self.left.read().collect();
        move |actor| {
            let changed = |bearer| {
                self.changed.contains(bearer)
                    || removed.contains(&bearer)
                    || revised.contains(&bearer)
            };
            self.content.as_ref().is_some_and(|content| content.is_changed())
                || changed(actor)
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
    content: Option<Res<'w, Catalogs>>,
    members: Query<'w, 's, &'static PartyMember>,
    bearers: Query<'w, 's, &'static Spells>,
    spells: Query<'w, 's, (&'static Enchantment, Option<&'static Turns>), Allow<Disabled>>,
}

impl Laid<'_, '_> {
    /// Every spell on a bearer with the turns it has left, for whoever
    /// lists them.
    pub fn listed(&self, bearer: Entity) -> impl Iterator<Item = (Enchantment, Option<u32>)> + '_ {
        entities(&self.bearers, bearer).map(|spell| {
            let (laid, turns) = self.spells.get(spell).expect("a spell laid");
            (*laid, turns.map(|turns| turns.0))
        })
    }

    pub fn get(&self, bearer: Entity, spell: SpellId) -> Option<Enchantment> {
        self.enchantments(bearer).find(|laid| laid.spell == spell)
    }

    pub fn has(&self, bearer: Entity, spell: SpellId) -> bool {
        self.get(bearer, spell).is_some()
    }

    pub fn warns(&self, bearer: Entity) -> bool {
        self.any_bonus(bearer, |row| row.warns)
    }

    pub fn reveals(&self, bearer: Entity) -> bool {
        self.any_bonus(bearer, |row| row.reveals)
    }

    fn enchantments(&self, bearer: Entity) -> impl Iterator<Item = Enchantment> + '_ {
        entities(&self.bearers, bearer)
            .map(|entity| *self.spells.get(entity).expect("a spell laid").0)
    }

    fn any_bonus(&self, bearer: Entity, receives: impl Fn(&WhileLaid) -> bool) -> bool {
        let Some(content) = &self.content else { return false };
        self.enchantments(bearer).any(|laid| {
            content.spells.get(laid.spell).is_some_and(|spell| receives(&spell.facts.laid))
        })
    }

    pub fn for_actor(&self, actor: Entity) -> Bonus {
        self.bonus_for(actor, |party| self.bonus(party))
    }

    /// One settle pass can reuse a party's total across all of its members.
    pub(super) fn for_actor_with_party(
        &self,
        actor: Entity,
        parties: &mut bevy::ecs::entity::EntityHashMap<Bonus>,
    ) -> Bonus {
        self.bonus_for(actor, |party| *parties.entry(party).or_insert_with(|| self.bonus(party)))
    }

    fn bonus_for(&self, actor: Entity, party: impl FnOnce(Entity) -> Bonus) -> Bonus {
        let mut own = self.bonus(actor);
        if let Ok(member) = self.members.get(actor) {
            own += party(member.0);
        }
        own
    }

    /// What the spells on a bearer add together.
    pub fn bonus(&self, bearer: Entity) -> Bonus {
        let Some(content) = &self.content else { return Bonus::default() };
        self.enchantments(bearer).fold(Bonus::default(), |mut sum, laid| {
            if let Some(spell) = content.spells.get(laid.spell) {
                sum += bonus(laid, &spell.facts.laid);
            }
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
    pub fn lay(
        &mut self,
        bearer: Entity,
        laid: Enchantment,
        turns: u32,
        absorbs: Option<u32>,
    ) -> bool {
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
        let mut spell = self.commands.spawn((laid, Turns(turns), LaidOn(bearer)));
        if let Some(absorbs) = absorbs {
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
            let (laid, turns, _) = self.spells.get_mut(entity).expect("a spell laid");
            let spell = &self.content.spells[laid.spell];
            if spell.facts.pulse.is_some_and(|pulse| pulse.on == Pulsing::Bearer)
                && let Some(mut turns) = turns
            {
                turns.wear(entity, strength.saturating_sub(spell.level), &mut self.commands);
            }
        }
    }

    /// Anti-Magic ends the spells on a bearer that would outlast a fight.
    pub fn dispel(&mut self, bearer: Entity) {
        for entity in entities(&self.bearers, bearer) {
            let (laid, ..) = self.spells.get(entity).expect("a spell laid");
            if !self.content.spells[laid.spell].facts.only_in_a_fight {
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

/// Away from combat, spells age with the other effects of elapsed time.
pub(super) fn age_on_elapsed(elapsed: On<super::time::Elapsed>, mut commands: Commands) {
    if !matches!(elapsed.pace, super::time::Pace::Fighting) && elapsed.ticks.aging != 0 {
        commands.run_system_cached_with(age, elapsed.ticks.aging);
    }
}

/// In combat the round invokes the same rule after the last cloud pulse.
pub(crate) fn age(
    In(ticks): In<u32>,
    mut spells: Query<(Entity, &mut Turns)>,
    mut commands: Commands,
) {
    for (spell, mut turns) in &mut spells {
        turns.wear(spell, ticks, &mut commands);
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
    let ticks = woke.aging_ticks();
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
    spells: Query<(Entity, &Enchantment)>,
    content: Option<Res<Catalogs>>,
    mut commands: Commands,
) {
    let Some(content) = content else { return };
    for (entity, laid) in &spells {
        if content.spells.get(laid.spell).is_some_and(|spell| spell.facts.only_in_a_fight) {
            commands.entity(entity).despawn();
        }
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
pub(super) mod tests {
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
        app.insert_resource(catalog());
        let world = app.world_mut();
        let party = world.spawn(Party).id();
        let actor = world.spawn((Vitals::full(30, 30), PartyMember(party))).id();
        world.run_schedule(Settle);
        let before = world.get::<Attributes>(actor).unwrap()[Attribute::Strength];
        let spell = world
            .spawn((Enchantment { spell: SpellId::SUPERMAN, power: 3, boost: 0 }, LaidOn(party)))
            .id();
        world.run_schedule(Settle);
        assert_eq!(world.get::<Attributes>(actor).unwrap()[Attribute::Strength], before + 15);
        world.get_mut::<Enchantment>(spell).unwrap().power = 2;
        world.run_schedule(Settle);
        assert_eq!(world.get::<Attributes>(actor).unwrap()[Attribute::Strength], before + 10);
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
        world.add_observer(age_on_elapsed);
        let bearer = world.spawn_empty().id();
        let lay = |world: &mut World, spell, power, turns| {
            let laid = world
                .run_system_once(move |mut laying: Laying| {
                    laying.lay(
                        bearer,
                        laid(spell, power, 0),
                        turns,
                        (spell == SpellId::GUARDIAN_ANGEL).then_some(12),
                    )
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
        world.trigger(super::super::time::Elapsed { ticks, pace: super::super::time::Pace::Still });
        world.flush();
        let on = world
            .run_system_once(move |laid: Laid| {
                laid.listed(bearer).map(|(laid, _)| laid.spell).collect::<Vec<_>>()
            })
            .unwrap();
        assert_eq!(on, [SpellId::HASTE]);
    }
}
