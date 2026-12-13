//! Whose side everyone is on (`docs/rules/actors.md`, "Side").
//!
//! A living actor is on its group's side or follows its faction and species.
//! A corpse keeps its side at death; Turncoat only changes the live reading.

use bevy::prelude::*;

use super::identify::{GroupMember, GroupMembers};
use crate::content::species::{Disposition, Species};
use crate::game::actors::time::Elapsed;
use crate::game::characters::{Condition, Conditions, Vitals};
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

/// The side a corpse was on when it died.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastSide(pub Stance);

#[derive(bevy::ecs::query::QueryData)]
pub struct Allegiances {
    member: Option<&'static GroupMember>,
    last: Option<&'static LastSide>,
    allegiance: Option<&'static Allegiance>,
    monster: Option<&'static super::population::Monster>,
    party: Has<crate::game::party::roster::PartyMember>,
}

#[derive(bevy::ecs::query::QueryData)]
pub struct StandingBody {
    side: Allegiances,
    conditions: &'static Conditions,
}

impl StandingBodyItem<'_, '_> {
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
}

impl Sides<'_, '_> {
    pub fn own(&self, actor: &AllegiancesItem) -> Stance {
        own(actor, &self.groups, self.factions.as_deref())
    }

    pub fn stance(&self, actor: &AllegiancesItem, conditions: &Conditions) -> Stance {
        let own = self.own(actor);
        if actor.last.is_none() && conditions.has(Condition::Turncoat) { own.turned() } else { own }
    }

    pub fn standing(&self, actor: &AllegiancesItem, conditions: &Conditions) -> Standing {
        let loyalty = match (actor.monster, actor.allegiance) {
            (Some(monster), _) if monster.species == BYSTANDER_SPECIES => Loyalty::Bystander,
            (_, Some(own)) if own.faction != UNALIGNED && !conditions.has(Condition::Turncoat) => {
                Loyalty::Faction(own.faction)
            }
            _ => Loyalty::None,
        };
        Standing { stance: self.stance(actor, conditions), loyalty }
    }
}

pub(crate) fn own(
    actor: &AllegiancesItem,
    groups: &Query<&SetStance>,
    factions: Option<&Factions>,
) -> Stance {
    if let Some(last) = actor.last {
        return last.0;
    }
    if actor.party {
        return Stance::Friendly;
    }
    actor
        .member
        .and_then(|m| groups.get(m.0).ok())
        .map(|set| set.stance)
        .or_else(|| actor.allegiance.map(|a| a.default_stance(factions)))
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

/// What a monster's side comes from when nothing has set one, written from
/// its species as it is made.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct Allegiance {
    pub faction: i32,
    pub disposition: Disposition,
    /// NPCs keep to their dialogue and start neutral (retail reads their
    /// disposition band; NPCs do not fight yet).
    pub npc: bool,
    /// How long it holds a stance set on its group outside a fight: its
    /// Intelligence squared, in game minutes (retail
    /// `RefreshMonsterGroupHostility`).
    pub grudge: u64,
    /// What its death costs its killers with its faction, where that is not
    /// by how often they have offended.
    pub offence: Option<i32>,
}

impl Allegiance {
    pub fn of(species: &Species) -> Self {
        let intelligence = u64::from(species.attributes.intelligence);
        Allegiance {
            faction: species.faction,
            disposition: species.disposition,
            npc: species.npc.is_some(),
            grudge: intelligence * intelligence * crate::game::time::MINUTE_MS,
            offence: species.offence,
        }
    }

    /// Its side before anything sets one (retail
    /// `MonsterGroupCalcDefaultDisposition`): the unaligned by their
    /// authored disposition, which a hostility radius leaves neutral until
    /// the party comes close; the party's own faction friendly; any other
    /// faction by its band.
    fn default_stance(&self, factions: Option<&Factions>) -> Stance {
        match (self.npc, self.faction, self.disposition) {
            (true, ..) => Stance::Neutral,
            (_, UNALIGNED, Disposition::Hostile) => Stance::Hostile,
            (_, UNALIGNED, _) => Stance::Neutral,
            (_, PARTY, _) => Stance::Friendly,
            (_, faction, _) => factions.map_or(Stance::Neutral, |factions| factions.band(faction)),
        }
    }

    /// How near the party must come to turn an unaligned kind's group
    /// hostile (retail `RefreshMonsterGroupHostility`,
    /// `CheckMonsterGroupsEnterCombat`); a kind with no such radius has none.
    pub fn hostility_radius(&self) -> Option<f32> {
        match self.disposition {
            Disposition::HostileWithin(radius) if !self.npc && self.faction == UNALIGNED => {
                Some(radius)
            }
            _ => None,
        }
    }

    /// Whether a stance set at `at` has worn off by `now`: its grudge has
    /// run out, or its faction's band has moved since.
    fn forgets(&self, at: u64, now: u64, factions: &Factions) -> bool {
        now - at > self.grudge
            || (self.faction != UNALIGNED && at < factions.band_changed_at(self.faction))
    }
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

pub(super) fn raised(raised: On<Remove<crate::game::characters::Dead>>, mut commands: Commands) {
    commands.entity(raised.entity).try_remove::<LastSide>();
}

/// As time passes ([`Elapsed`]), a stance set on a group wears off: once its leader's
/// grudge has run out, or its faction's band has moved since. Never while
/// the group fights (retail `RefreshMonsterGroupHostility`, which runs only
/// outside a fight).
fn forget(
    _: On<Elapsed>,
    groups: Query<(Entity, &SetStance, &GroupMembers)>,
    monsters: Query<(&Allegiance, Has<crate::game::combat::Combatant>)>,
    leaders: Query<&Allegiance, With<super::identify::Leads>>,
    (factions, clock): (Res<Factions>, Res<GameClock>),
    mut commands: Commands,
) {
    for (group, set, members) in &groups {
        let fighting = monsters.iter_many(members.iter()).matched().any(|(_, fighting)| fighting);
        let forgets = leaders
            .iter_many(members.iter())
            .matched()
            .any(|leader| leader.forgets(set.at, clock.ms, &factions));
        if !fighting && forgets {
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
    monsters: Query<(Allegiances, &Vitals, &Conditions, Option<&GroupMember>)>,
    sides: Sides,
    mut commands: Commands,
) -> Result {
    let (side, vitals, conditions, member) = monsters.get(offence.monster)?;
    // One of no group (a member struck by a turned friend) turns nobody.
    let Some(member) = member else { return Ok(()) };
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
        Option<&Allegiance>,
        Has<crate::game::magic::pointcasts::SummonedBy>,
    )>,
    killers: Query<Allegiances>,
    groups: Query<&SetStance>,
    (mut factions, clock): (ResMut<Factions>, Res<GameClock>),
    mut news: MessageWriter<crate::game::factions::FactionNews>,
) -> Result {
    let (&crate::game::characters::Dead { by }, allegiance, summoned) = dead.get(died.entity)?;
    // A summoned one's death counts for nothing.
    if summoned {
        return Ok(());
    }
    // Only a death someone brought counts, of one owing a faction.
    let (Some(killer), Some(allegiance)) = (by, allegiance) else { return Ok(()) };
    let answers = killers
        .get(killer)
        .is_ok_and(|side| side.party || own(&side, &groups, Some(&factions)) == Stance::Friendly);
    if answers {
        news.write_batch(factions.record_offence(allegiance.faction, allegiance.offence, clock.ms));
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
        .add_observer(super::identify::succeed_the_gone)
        .add_observer(raised);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allegiance(disposition: Disposition, faction: i32, intelligence: u8) -> Allegiance {
        let mut species = Species { disposition, faction, ..default() };
        species.attributes.intelligence = intelligence;
        Allegiance::of(&species)
    }

    /// Crabs keep to themselves until the party comes within their fifteen
    /// metres; aligned species follow their faction's band.
    #[test]
    fn the_default_follows_the_record_and_the_faction_band() {
        let factions = Factions::default();
        let crab = allegiance(Disposition::HostileWithin(15.0), UNALIGNED, 10);
        assert_eq!(crab.default_stance(Some(&factions)), Stance::Neutral);
        assert_eq!(crab.hostility_radius(), Some(15.0));
        let slime = allegiance(Disposition::Hostile, UNALIGNED, 10);
        assert_eq!(slime.default_stance(Some(&factions)), Stance::Hostile);
        assert_eq!(slime.hostility_radius(), None, "only a radius promotes");
        let rapax = allegiance(Disposition::Neutral, 15, 10);
        assert_eq!(rapax.default_stance(Some(&factions)), Stance::Hostile, "common Rapax");
        let umpani = allegiance(Disposition::Neutral, 4, 10);
        assert_eq!(umpani.default_stance(Some(&factions)), Stance::Friendly);
        let allies = allegiance(Disposition::Hostile, PARTY, 10);
        assert_eq!(allies.default_stance(Some(&factions)), Stance::Friendly);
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
        let crab = allegiance(Disposition::HostileWithin(15.0), UNALIGNED, 10);
        let hold = 10 * 10 * crate::game::time::MINUTE_MS;
        assert!(!crab.forgets(1_000, 1_000 + hold, &factions));
        assert!(crab.forgets(1_000, 1_001 + hold, &factions));
        let mook = allegiance(Disposition::Neutral, crate::game::factions::MOOK, 10);
        assert!(!mook.forgets(1_000, 2_000, &factions));
        assert!(factions.record_offence(crate::game::factions::MOOK, None, 1_500).is_some());
        assert!(mook.forgets(1_000, 2_000, &factions), "the Mook band fell after it was set");
    }
}
