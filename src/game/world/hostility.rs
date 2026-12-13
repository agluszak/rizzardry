//! Whose side everyone is on (`docs/rules/actors.md`, "Side").
//!
//! A living actor is on its group's side or follows its faction and species.
//! A corpse keeps its side at death; Turncoat only changes the live reading.

use bevy::prelude::*;

use super::identify::{GroupMember, GroupMembers, Leader};
use super::population::Monster;
use crate::content::species::{Disposition, Species};
use crate::game::actors::time::Elapsed;
use crate::game::characters::{Condition, Conditions, Vitals};
use crate::game::data::Catalogs;
use crate::game::factions::{Factions, PARTY, UNALIGNED};
use crate::game::time::GameClock;

pub use crate::content::factions::Stance;

impl Stance {
    pub fn opposes(self, other: Self) -> bool {
        matches!((self, other), (Self::Hostile, Self::Friendly) | (Self::Friendly, Self::Hostile))
    }

    /// Turned about: Turncoat makes a hostile friendly and a friendly
    /// hostile (retail `InflictConditionOnMonster`); a neutral shrugs it
    /// off.
    pub fn turned(self) -> Self {
        match self {
            Self::Hostile => Self::Friendly,
            Self::Friendly => Self::Hostile,
            Self::Neutral => Self::Neutral,
        }
    }
}

#[derive(bevy::ecs::query::QueryData)]
pub struct Allegiances {
    pub(crate) member: Option<&'static GroupMember>,
    dead: Option<&'static crate::game::characters::Dead>,
    monster: Option<&'static Monster>,
    party: Has<crate::game::party::roster::PartyMember>,
}

#[derive(bevy::ecs::query::QueryData)]
pub struct StandingBody {
    side: Allegiances,
    conditions: &'static Conditions,
}

impl StandingBodyItem<'_, '_> {
    pub fn own_with(
        &self,
        groups: &Query<&SetStance>,
        factions: &Factions,
        content: &Catalogs,
    ) -> Stance {
        own(&self.side, groups, Some(factions), Some(content))
    }

    pub fn turned(&self) -> bool {
        self.conditions.has(Condition::Turncoat)
    }

    pub fn own(&self, sides: &Sides) -> Stance {
        sides.own(&self.side)
    }

    pub fn stance(&self, sides: &Sides) -> Stance {
        sides.stance(&self.side, self.conditions)
    }

    pub fn standing(&self, sides: &Sides) -> Standing {
        sides.standing(&self.side, self.conditions)
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct Sides<'w, 's> {
    groups: Query<'w, 's, &'static SetStance>,
    factions: Option<Res<'w, Factions>>,
    content: Option<Res<'w, Catalogs>>,
}

impl Sides<'_, '_> {
    pub fn species(&self, actor: &AllegiancesItem) -> Option<&Species> {
        species(self.content.as_deref(), actor.monster)
    }

    pub fn hostility_radius(&self, actor: &AllegiancesItem) -> Option<f32> {
        hostility_radius(self.species(actor)?)
    }

    pub fn own(&self, actor: &AllegiancesItem) -> Stance {
        own(actor, &self.groups, self.factions.as_deref(), self.content.as_deref())
    }

    pub fn stance(&self, actor: &AllegiancesItem, conditions: &Conditions) -> Stance {
        let own = self.own(actor);
        if actor.dead.is_none() && conditions.has(Condition::Turncoat) { own.turned() } else { own }
    }

    pub fn standing(&self, actor: &AllegiancesItem, conditions: &Conditions) -> Standing {
        let species = self.species(actor);
        let turned = conditions.has(Condition::Turncoat);
        let loyalty = match (actor.monster, species) {
            (Some(monster), _) if monster.species == BYSTANDER_SPECIES => Loyalty::Bystander,
            (_, Some(own)) if own.faction != UNALIGNED && !turned => Loyalty::Faction(own.faction),
            _ => Loyalty::None,
        };
        let own = own_from(actor, &self.groups, self.factions.as_deref(), || species);
        let stance = if actor.dead.is_none() && turned { own.turned() } else { own };
        Standing { stance, loyalty }
    }
}

fn own(
    actor: &AllegiancesItem,
    groups: &Query<&SetStance>,
    factions: Option<&Factions>,
    content: Option<&Catalogs>,
) -> Stance {
    own_from(actor, groups, factions, || species(content, actor.monster))
}

fn own_from<'a>(
    actor: &AllegiancesItem,
    groups: &Query<&SetStance>,
    factions: Option<&Factions>,
    species: impl FnOnce() -> Option<&'a Species>,
) -> Stance {
    if let Some(dead) = actor.dead {
        return dead.side;
    }
    if actor.party {
        return Stance::Friendly;
    }
    actor
        .member
        .and_then(|m| groups.get(m.0).ok())
        .map(|set| set.stance)
        .or_else(|| species().map(|kind| default_stance(kind, factions)))
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    pub stance: Stance,
    pub loyalty: Loyalty,
}

/// The band an actor keeps to besides its side, which two monsters on
/// different sides weigh before they quarrel (retail `MonsterHostility`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Loyalty {
    /// Of no faction: a member or an unaligned monster.
    #[default]
    None,
    Faction(i32),
    /// A bystander, who stays out of every quarrel.
    Bystander,
}

/// The species retail keeps out of every quarrel (record 0x224): neutral to
/// everyone, and only ever waiting in a fight.
pub const BYSTANDER_SPECIES: u32 = 0x224;

fn species<'a>(content: Option<&'a Catalogs>, monster: Option<&Monster>) -> Option<&'a Species> {
    content?.species.kind(monster?.species)
}

// An unaligned kind with a radius starts neutral until something turns it
// hostile. NPCs use dialogue disposition rather than their faction here.
fn default_stance(kind: &Species, factions: Option<&Factions>) -> Stance {
    match (kind.npc.is_some(), kind.faction, kind.disposition) {
        (true, ..) => Stance::Neutral,
        (_, UNALIGNED, Disposition::Hostile) => Stance::Hostile,
        (_, UNALIGNED, _) => Stance::Neutral,
        (_, PARTY, _) => Stance::Friendly,
        (_, faction, _) => factions.map_or(Stance::Neutral, |factions| factions.band(faction)),
    }
}

fn hostility_radius(kind: &Species) -> Option<f32> {
    match kind.disposition {
        Disposition::HostileWithin(radius) if kind.npc.is_none() && kind.faction == UNALIGNED => {
            Some(radius)
        }
        _ => None,
    }
}

// Holds for Intelligence squared game minutes, or until its faction's band moves.
fn forgets(kind: &Species, at: u64, now: u64, factions: &Factions) -> bool {
    let intelligence = u64::from(kind.attributes.intelligence);
    now - at > intelligence * intelligence * crate::game::time::MINUTE_MS
        || (kind.faction != UNALIGNED && at < factions.band_changed_at(kind.faction))
}

/// A stance something set on a group, and when (game milliseconds): the
/// party provoking it, or coming within its hostility radius.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetStance {
    pub stance: Stance,
    pub at: u64,
}

/// A group is made to stand some way toward the party from now, or, with
/// no stance, goes back to what its members' kinds make them.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Stand {
    #[event_target]
    pub group: Entity,
    pub stance: Option<Stance>,
}

fn stand(event: On<Stand>, clock: Res<GameClock>, mut commands: Commands) {
    if let Some(stance) = event.stance {
        commands.entity(event.group).try_insert(SetStance { stance, at: clock.ms });
    } else {
        commands.entity(event.group).try_remove::<SetStance>();
    }
}

/// As time passes ([`Elapsed`]), a stance set on a group wears off: once its leader's
/// grudge has run out, or its faction's band has moved since. Never while
/// the group fights (retail `RefreshMonsterGroupHostility`, which runs only
/// outside a fight).
fn forget(
    _: On<Elapsed>,
    groups: Query<(Entity, &SetStance, &GroupMembers, Option<&Leader>)>,
    monsters: Query<(&Monster, Has<crate::game::combat::Combatant>)>,
    content: Option<Res<Catalogs>>,
    (factions, clock): (Res<Factions>, Res<GameClock>),
    mut commands: Commands,
) {
    for (group, set, members, leader) in &groups {
        let fighting = monsters.iter_many(members.iter()).matched().any(|(_, fighting)| fighting);
        let expired = leader
            .and_then(|leader| monsters.get(leader.member()).ok())
            .and_then(|(monster, _)| species(content.as_deref(), Some(monster)))
            .is_some_and(|kind| forgets(kind, set.at, clock.ms, &factions));
        if !fighting && expired {
            commands.trigger(Stand { group, stance: None });
        }
    }
}

/// How two bodies stand toward each other, by their sides and loyalties
/// (retail `MonsterHostility`, `MonsterVsCharDisposition`): a bystander
/// stays out; alike, friends; either neutral, neutral; otherwise foes, but
/// for two loyal to one faction, who stay out of it.
pub fn between(first: Standing, second: Standing) -> Stance {
    use Loyalty::*;
    match ((first.stance, first.loyalty), (second.stance, second.loyalty)) {
        ((_, Bystander), _) | (_, (_, Bystander)) => Stance::Neutral,
        ((a, _), (b, _)) if a == b => Stance::Friendly,
        ((Stance::Neutral, _), _) | (_, (Stance::Neutral, _)) => Stance::Neutral,
        ((_, Faction(a)), (_, Faction(b))) if a == b => Stance::Neutral,
        _ => Stance::Hostile,
    }
}

/// The party acted against this monster: a blow aimed at it, a hostile
/// spell aimed at it or catching it, whatever came of them (retail
/// `MakeTargetGroupHostile`, `ProvokeListedMonsterGroups`).
#[derive(EntityEvent, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Provocation {
    #[event_target]
    pub monster: Entity,
}

/// On a group: the party has just acted against one of its monsters. A
/// hostile group so provoked enters the fight at once; engagement takes
/// this off as it looks at the group.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Provoked;

/// A monster's group is provoked as the action against it starts, and
/// turns hostile before the blows or spells land (retail
/// `MakeTargetGroupHostile`); a dead monster, or one under Turncoat, turns
/// nobody.
pub fn take_offence(
    offence: On<Provocation>,
    monsters: Query<(Allegiances, &Vitals, &Conditions)>,
    sides: Sides,
    mut commands: Commands,
) -> Result {
    let (side, vitals, conditions) = monsters.get(offence.monster)?;
    // One of no group (a member struck by a turned friend) turns nobody.
    let Some(member) = side.member else { return Ok(()) };
    commands.entity(member.0).insert(Provoked);
    if vitals.is_dead() || conditions.has(Condition::Turncoat) {
        return Ok(());
    }
    if sides.own(&side) != Stance::Hostile {
        commands.trigger(Stand { group: member.0, stance: Some(Stance::Hostile) });
    }
    Ok(())
}

/// A death counts against the dead one's faction when a member of the
/// party or a monster friendly to it ran its health out; one summoned
/// counts for nothing (retail `RecordMonsterKill`).
pub fn answer_for(
    died: On<Add<crate::game::characters::Dead>>,
    dead: Query<(
        &crate::game::characters::Dead,
        Option<&Monster>,
        Has<crate::game::magic::pointcasts::SummonedBy>,
    )>,
    killers: Query<Allegiances>,
    content: Option<Res<Catalogs>>,
    groups: Query<&SetStance>,
    (mut factions, clock): (ResMut<Factions>, Res<GameClock>),
    mut news: MessageWriter<crate::game::factions::FactionNews>,
) -> Result {
    let (&crate::game::characters::Dead { by, .. }, monster, summoned) = dead.get(died.entity)?;
    // A summoned one's death counts for nothing.
    if summoned {
        return Ok(());
    }
    // Only a death someone brought counts, of one owing a faction.
    let (Some(killer), Some(kind)) = (by, species(content.as_deref(), monster)) else {
        return Ok(());
    };
    let answers = killers.get(killer).is_ok_and(|side| {
        side.party || own(&side, &groups, Some(&factions), content.as_deref()) == Stance::Friendly
    });
    if answers {
        news.write_batch(factions.record_offence(kind.faction, kind.offence, clock.ms));
    }
    Ok(())
}

pub fn plugin(app: &mut App) {
    app.add_observer(stand)
        .add_observer(answer_for)
        .add_observer(take_offence)
        .add_observer(forget)
        .add_observer(super::identify::first_leads)
        .add_observer(super::identify::succeed_the_dead)
        .add_observer(super::identify::succeed_the_gone);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn species_for(disposition: Disposition, faction: i32, intelligence: u8) -> Species {
        let mut species = Species { disposition, faction, ..default() };
        species.attributes.intelligence = intelligence;
        species
    }

    /// Crabs keep to themselves until the party comes within their fifteen
    /// metres; aligned species follow their faction's band.
    #[test]
    fn the_default_follows_the_record_and_the_faction_band() {
        let factions = Factions::default();
        let crab = species_for(Disposition::HostileWithin(15.0), UNALIGNED, 10);
        assert_eq!(default_stance(&crab, Some(&factions)), Stance::Neutral);
        assert_eq!(hostility_radius(&crab), Some(15.0));
        let slime = species_for(Disposition::Hostile, UNALIGNED, 10);
        assert_eq!(default_stance(&slime, Some(&factions)), Stance::Hostile);
        assert_eq!(hostility_radius(&slime), None, "only a radius promotes");
        let rapax = species_for(Disposition::Neutral, 15, 10);
        assert_eq!(default_stance(&rapax, Some(&factions)), Stance::Hostile, "common Rapax");
        let umpani = species_for(Disposition::Neutral, 4, 10);
        assert_eq!(default_stance(&umpani, Some(&factions)), Stance::Friendly);
        let allies = species_for(Disposition::Hostile, PARTY, 10);
        assert_eq!(default_stance(&allies, Some(&factions)), Stance::Friendly);
    }

    /// Turncoat swaps a monster's side, not a neutral's; monsters alike
    /// are friends, a neutral stays out, and two of one faction quarrel
    /// only when Turncoat holds one of them (retail `MonsterHostility`).
    #[test]
    fn monsters_stand_by_their_sides_and_turncoat_swaps_them() {
        assert_eq!(Stance::Hostile.turned(), Stance::Friendly);
        assert_eq!(Stance::Neutral.turned(), Stance::Neutral);
        // A member is of no faction, so a monster turned on its own side
        // quarrels with them and its former fellows alike.
        let at = |stance, loyalty| Standing { stance, loyalty };
        let foe = at(Stance::Hostile, Loyalty::None);
        let turned = at(Stance::Hostile.turned(), Loyalty::None);
        assert_eq!(between(foe, foe), Stance::Friendly);
        assert_eq!(between(foe, turned), Stance::Hostile);
        assert_eq!(between(foe, at(Stance::Neutral, Loyalty::None)), Stance::Neutral);
        let mook = |stance| at(stance, Loyalty::Faction(crate::game::factions::MOOK));
        assert_eq!(between(mook(Stance::Hostile), mook(Stance::Friendly)), Stance::Neutral);
        assert_eq!(between(mook(Stance::Hostile), turned), Stance::Hostile);
        assert_eq!(between(foe, at(Stance::Hostile, Loyalty::Bystander)), Stance::Neutral);
    }

    /// A provocation holds for Intelligence² game minutes, and a faction's
    /// band moving since releases it.
    #[test]
    fn a_set_stance_wears_off_with_its_grudge_or_when_the_faction_moves() {
        let mut factions = Factions::default();
        let crab = species_for(Disposition::HostileWithin(15.0), UNALIGNED, 10);
        let hold = 10 * 10 * crate::game::time::MINUTE_MS;
        assert!(!forgets(&crab, 1_000, 1_000 + hold, &factions));
        assert!(forgets(&crab, 1_000, 1_001 + hold, &factions));
        let mook = species_for(Disposition::Neutral, crate::game::factions::MOOK, 10);
        assert!(!forgets(&mook, 1_000, 2_000, &factions));
        assert!(factions.record_offence(crate::game::factions::MOOK, None, 1_500).is_some());
        assert!(forgets(&mook, 1_000, 2_000, &factions), "the Mook band fell after it was set");
    }
}
