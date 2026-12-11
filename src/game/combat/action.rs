//! Resolve what an actor attempts at its moment, including interrupts.

use bevy::prelude::*;

use super::effort::{Effort, Exerted};
use super::monster::close;
use super::monster::conduct::Conduct;
use super::swings::Strike;
use super::turn::{
    Berserk, Done, Fleeing, Guarding, Interceptions, MadeSpecial, Moved, Ordered, Shown,
    SpecialCooldown, Waited,
};
use super::{Battle, CombatNews, Combatants, Round, summon};
use crate::content::characters::Attribute;
use crate::content::species::SpecialAttackKind;
use crate::content::spells::SpellId;
use crate::game::actors::arm::Tempo;
use crate::game::actors::{ActsThoughBlind, Attributes, Nature, Places};
use crate::game::characters::{Condition, Conditions, Vitals};
use crate::game::data::Catalogs;
use crate::game::hits::definitions::Rows;
use crate::game::hits::{Deed, Landed, effects};
use crate::game::inventory::WeaponSlot;
use crate::game::magic::Strength;
use crate::game::magic::casting::{Cast, MagicChoice, Refused, reaches as spell_reaches};
use crate::game::magic::pointcasts::{Lure, LureInfluence};
use crate::game::magic::reach::in_cone;
use crate::game::magic::workings::Response;
use crate::game::party::roster::{Party, PartyMember};
use crate::game::rng::GameRng;
use crate::game::world::hostility::Stance;
use crate::game::world::navigation::Walker;
use crate::game::world::obstacles::WorldObstacles;
use crate::game::world::population::Temper;

#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Acts {
    #[event_target]
    pub actor: Entity,
    pub action: Attempt,
}

#[derive(Clone, Copy, Debug)]
pub enum Attempt {
    Strike(Fights),
    Retreat(Conduct),
    Hold,
    Guard(Entity),
    Breathe(Breathes),
    Cast { choice: MagicChoice, at_foes: bool },
}

#[derive(Clone, Copy, Debug)]
pub struct Fights {
    pub waits: bool,
    pub berserk: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Breathes {
    pub special: Option<SpecialAttackKind>,
    pub summons: Option<u32>,
    pub strength: Strength,
    pub toward: Vec3,
    pub cost: u32,
    pub cooldown: u8,
}

/// What an actor's conditions did to its action as it began; its number is
/// retail's, which numbers its notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interrupt {
    /// A web held it.
    Webbed,
    /// Fear froze it.
    Afraid,
    Blinded,
    Nauseated,
    /// Insanity took it, in one of three fits.
    Insane {
        fit: u8,
    },
    /// It broke out of its web.
    Freed,
    /// Insanity turned it on its friends; it attacks them.
    Berserk,
    /// Turncoat holds it; its action against its new foes stands.
    Turncoat,
    /// Turncoat holds a member who can strike nobody: the action is lost.
    CannotStrike,
    /// A lure holds it: it walks toward the lure.
    Lured,
}

impl Interrupt {
    /// Retail's interrupt number, which numbers its notice.
    pub fn number(self) -> u8 {
        match self {
            Interrupt::Webbed => 0,
            Interrupt::Afraid => 1,
            Interrupt::Blinded => 2,
            Interrupt::Nauseated => 3,
            Interrupt::Insane { fit } => 4 + fit,
            Interrupt::Freed => 7,
            Interrupt::Berserk => 8,
            Interrupt::Turncoat => 9,
            Interrupt::CannotStrike => 10,
            Interrupt::Lured => 11,
        }
    }
}

/// A lure draws the actor instead of their attempted action.
#[derive(EntityEvent, Clone, Copy, Debug)]
struct Lured {
    #[event_target]
    actor: Entity,
}

#[derive(EntityEvent, Clone, Copy, Debug)]
struct TurnsOnFriends {
    #[event_target]
    actor: Entity,
}

#[derive(EntityEvent, Clone, Copy, Debug)]
struct Breath {
    #[event_target]
    actor: Entity,
    attack: Breathes,
}

/// Ailments can replace or cancel an action before its effects begin.
/// Each roll is made only if the corresponding condition applies.
#[allow(clippy::type_complexity)]
fn interrupt(
    acts: On<Acts>,
    mut commands: Commands,
    mut actors: Query<(
        &mut Conditions,
        &Attributes,
        Has<ActsThoughBlind>,
        Has<Berserk>,
        Has<Temper>,
        Has<PartyMember>,
        Option<&LureInfluence>,
    )>,
    tempo: Query<&Tempo>,
    mut rng: ResMut<GameRng>,
    mut news: MessageWriter<CombatNews>,
) -> Result {
    let Acts { actor, action } = *acts;
    let (mut conditions, attributes, fights_blind, berserk, monster, member, lure) =
        actors.get_mut(actor)?;
    let mut tell = |interrupt| {
        news.write(CombatNews::Interrupted { actor, interrupt });
    };
    let stopped = if conditions.has(Condition::Nauseated) && rng.below(100) < 25 {
        Interrupt::Nauseated
    } else if conditions.has(Condition::Webbed) {
        if rng.below(100) < attributes[Attribute::Strength] / 3 {
            conditions.lift(Condition::Webbed);
            Interrupt::Freed
        } else {
            Interrupt::Webbed
        }
    } else if conditions.has(Condition::Blind) && !fights_blind && rng.below(100) < 20 {
        Interrupt::Blinded
    } else if conditions.has(Condition::Insane) && rng.below(100) < 80 {
        if !berserk && rng.below(100) < 40 {
            commands.trigger(TurnsOnFriends { actor });
            return Ok(());
        }
        Interrupt::Insane { fit: rng.below(3) as u8 }
    } else if conditions.has(Condition::Afraid)
        && !matches!(action, Attempt::Retreat(Conduct::Flee))
        && rng.below(100) < 25
    {
        Interrupt::Afraid
    } else {
        if monster && conditions.has(Condition::Afraid) && rng.below(100) < 40 {
            commands.entity(actor).insert(Fleeing);
            commands.trigger(Retreat { actor, conduct: Conduct::Flee, quiet: true });
        } else if lure.is_some_and(|hold| hold.response == Response::Controlled) {
            tell(Interrupt::Lured);
            commands.trigger(Lured { actor });
        } else if conditions.has(Condition::Turncoat) && member {
            commands.trigger(Strike { actor, fights: Fights { waits: false, berserk: false } });
        } else {
            let at_foes = matches!(
                action,
                Attempt::Strike(_) | Attempt::Breathe(_) | Attempt::Cast { at_foes: true, .. }
            );
            if conditions.has(Condition::Turncoat) && at_foes {
                tell(Interrupt::Turncoat);
            }
            match action {
                Attempt::Strike(fights) => commands.trigger(Strike { actor, fights }),
                Attempt::Retreat(conduct) => {
                    commands.trigger(Retreat { actor, conduct, quiet: false });
                }
                Attempt::Hold => {
                    commands.entity(actor).insert(Waited);
                    commands.trigger(Done { actor });
                    commands.trigger(Exerted { actor, effort: Effort::Wait });
                }
                Attempt::Guard(ward) => {
                    let allowed = tempo.get(actor)?.attacks[WeaponSlot::Primary];
                    commands.trigger(Done { actor });
                    commands.trigger(Shown { actor });
                    commands.entity(actor).insert((
                        Guarding(ward),
                        Interceptions { taken: 0, allowed },
                    ));
                }
                Attempt::Breathe(attack) => commands.trigger(Breath { actor, attack }),
                Attempt::Cast { choice, .. } => {
                    commands.trigger(Done { actor });
                    commands.trigger(Shown { actor });
                    commands.trigger(Cast { caster: actor, choice, again: false });
                }
            }
        }
        return Ok(());
    };
    tell(stopped);
    if berserk && monster {
        commands.trigger(Strike { actor, fights: Fights { waits: false, berserk: false } });
    } else {
        commands.trigger(Done { actor });
        commands.trigger(Shown { actor });
    }
    Ok(())
}

/// Insanity would turn it on its friends: it looks for a friend to strike,
/// its fellow members only for a member (retail's check in its friendly
/// band, `Combat Range.cpp:77`, `:533`). Finding one, it is berserk for the
/// rest of the round, told, and strikes; finding nobody it loses the action
/// in a fit, or, its eye missing one it could have struck, berserk all the
/// same with nobody to strike.
#[allow(clippy::type_complexity)]
fn turn_on_friends(
    turns: On<TurnsOnFriends>,
    mut commands: Commands,
    actors: Query<(Has<PartyMember>, Has<super::turn::AttacksLeft>)>,
) -> Result {
    let actor = turns.actor;
    let (member, has_attacks) = actors.get(actor)?;
    // One that took up no attacks takes them up now (retail
    // `PrepareCharacterAttacks`, `Combat.cpp:2224`).
    if !has_attacks {
        commands.trigger(super::turn::TakesUpAttacks { actor });
    }
    let fights = Fights { waits: false, berserk: false };
    let attack = super::swings::begin(&mut commands, actor, fights, Stance::Friendly);
    let mut made = commands.entity(attack);
    if member {
        made.insert(super::swings::AmongFellows);
    }
    made.observe(turned_berserk).observe(fit_instead);
    commands.trigger(super::swings::Seeks { attack });
    Ok(())
}

/// It found a friend to strike: berserk for the rest of the round, and told.
fn turned_berserk(
    found: On<super::swings::Found>,
    mut commands: Commands,
    attacks: Query<&super::swings::AttackBy>,
    mut news: MessageWriter<CombatNews>,
) -> Result {
    let &super::swings::AttackBy(actor) = attacks.get(found.attack)?;
    commands.entity(actor).insert(Berserk);
    news.write(CombatNews::Interrupted { actor, interrupt: Interrupt::Berserk });
    Ok(())
}

/// It found no friend to strike: a fit takes the action, or berserk with
/// nobody to strike when its eye missed one.
fn fit_instead(
    nobody: On<super::swings::Nobody>,
    mut commands: Commands,
    attacks: Query<&super::swings::AttackBy>,
    mut news: MessageWriter<CombatNews>,
    mut rng: ResMut<GameRng>,
) -> Result {
    let attack = nobody.attack;
    let &super::swings::AttackBy(actor) = attacks.get(attack)?;
    commands.entity(attack).despawn();
    let interrupt = if nobody.evaded {
        commands.entity(actor).insert(Berserk);
        Interrupt::Berserk
    } else {
        Interrupt::Insane { fit: rng.below(3) as u8 }
    };
    news.write(CombatNews::Interrupted { actor, interrupt });
    commands.trigger(Done { actor });
    Ok(())
}

/// A lure draws it, at half its stride whatever hastes or slows it (retail's
/// controlled move, `SetUpMonsterTurn`), unless it has moved this round;
/// its moment ends.
fn follow_lure(
    lured: On<Lured>,
    mut commands: Commands,
    actors: Query<(&LureInfluence, &Nature, Has<Moved>)>,
    lures: Query<&Transform, With<Lure>>,
) -> Result {
    let actor = lured.actor;
    let (hold, nature, moved) = actors.get(actor)?;
    if let Ok(lure) = lures.get(hold.lure)
        && !moved
    {
        commands.entity(actor).insert((
            Moved,
            super::approach::CombatMove {
                budget: nature.stride.unwrap_or(0.0) * 0.5,
                moved: 0.0,
                goal: super::approach::MoveGoal::Retreat(lure.translation),
            },
        ));
    }
    commands.trigger(Exerted { actor, effort: Effort::Wait });
    commands.trigger(Done { actor });
    commands.trigger(Shown { actor });
    Ok(())
}

/// An actor runs or withdraws ([`retreat`]): as it decided, or as panic
/// sends it.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Retreat {
    #[event_target]
    pub actor: Entity,
    pub conduct: Conduct,
    pub quiet: bool,
}

/// Run or withdraw, the action holding the fight for its pause: a monster
/// that cannot walk, or has moved this round, waits instead (retail falls
/// back on `WAIT` when the move fails).
pub(super) fn retreat(
    retreat: On<Retreat>,
    mut commands: Commands,
    actors: Query<(Option<&Walker>, Option<&close::Move>, Has<Moved>)>,
    places: Places,
    party: Single<Entity, With<Party>>,
    mut news: MessageWriter<CombatNews>,
) -> Result {
    let Retreat { actor, conduct, quiet } = *retreat;
    let (walker, moves, moved) = actors.get(actor)?;
    commands.trigger(Done { actor });
    commands.trigger(Shown { actor });
    if !walker.is_some_and(|w| w.speed > 0.0) || moved {
        commands.entity(actor).insert(Waited);
        commands.trigger(Exerted { actor, effort: Effort::Wait });
        return Ok(());
    }
    let effort = if conduct == Conduct::Flee { Effort::Run } else { Effort::Return };
    commands.trigger(Exerted { actor, effort });
    // A flight never charges.
    let metres = moves.map_or(0.0, |moves| moves.walking);
    let feet = places.of(actor).feet;
    let away = close::withdraws_to(feet, places.of(*party).eye, metres);
    commands.entity(actor).insert((
        Moved,
        super::approach::CombatMove {
            budget: metres,
            moved: 0.0,
            goal: super::approach::MoveGoal::Retreat(away),
        },
    ));
    if !quiet {
        news.write(match conduct {
            Conduct::Flee => CombatNews::Flees { monster: actor },
            _ => CombatNews::Withdraws { monster: actor },
        });
    }
    Ok(())
}

/// Make the special attack or breath (retail `ExecuteMonsterSpecialAttack`,
/// special-attack entry 30): a deed reaching whoever stands in its cone,
/// whatever their side, or a summoning calling its group up; it costs its
/// stamina, and a monster's cooldown starts.
#[allow(clippy::type_complexity)]
fn breathe(
    breath: On<Breath>,
    mut commands: Commands,
    mut vitals: Query<&mut Vitals>,
    fight: Single<(&mut Round, Option<&Combatants>), With<Battle>>,
    places: Places,
    obstacles: WorldObstacles,
    content: Res<Catalogs>,
    mut news: MessageWriter<CombatNews>,
) -> Result {
    let Breath { actor, attack: breathes } = *breath;
    let (mut round, combatants) = fight.into_inner();
    let combatants = combatants.map_or(&[][..], Combatants::entities);
    commands.trigger(Done { actor });
    commands.trigger(Shown { actor });
    commands.entity(actor).insert(MadeSpecial);
    round.attacked(true);
    news.write(match breathes.special {
        Some(kind) => CombatNews::Special { monster: actor, kind },
        None => CombatNews::Breathed { actor },
    });
    vitals.get_mut(actor)?.tire(breathes.cost);
    if breathes.special.is_some() {
        commands.entity(actor).insert(SpecialCooldown(breathes.cooldown));
    }
    let from = places.of(actor);
    if let Some(species) = breathes.summons {
        commands.trigger(summon::Summon { summoner: actor, species });
        return Ok(());
    }
    let rows = Rows::Special(breathes.special.unwrap_or(crate::game::hits::specials::BREATH));
    let cone = content.spells[SpellId::SPECIAL_ATTACK_CONE].reach.metres();
    let toward = breathes.toward - from.eye;
    let mut victims = Vec::new();
    for &other in combatants.iter().filter(|&&other| other != actor) {
        let there = places.of(other);
        if !vitals.get(other)?.is_dead()
            && spell_reaches(&from, &there, cone, &obstacles)
            && in_cone(toward, there.feet - from.eye)
        {
            victims.push(other);
        }
    }
    let strike = effects::Strike::new(rows, breathes.strength, Some(actor), &content);
    // Watched before it lands, which it does as it is made.
    commands.spawn_empty().observe(tell_breath).insert(Deed::at(strike, victims));
    Ok(())
}

/// What a breath did is told as the fight's news: its deed's own observer.
fn tell_breath(landed: On<Landed>, mut news: MessageWriter<CombatNews>) {
    if !landed.effects.is_empty() {
        news.write(CombatNews::Effects(landed.effects.clone()));
    }
}

/// A member whose cast was refused, whoever refused it, defends instead
/// (retail `ExecuteCharacterAction`), the turn spent. A monster's cast has
/// no order to change.
pub(super) fn defend_instead(
    refused: On<Refused>,
    mut orders: Query<Option<&mut Ordered>>,
) -> Result {
    if let Some(mut ordered) = orders.get_mut(refused.caster)?
        && matches!(ordered.0, super::turn::Action::Magic(_))
    {
        ordered.0 = super::turn::Action::Defend;
    }
    Ok(())
}

pub(super) fn plugin(app: &mut App) {
    app.add_observer(interrupt)
        .add_observer(turn_on_friends)
        .add_observer(follow_lure)
        .add_observer(breathe)
        .add_observer(retreat)
        .add_observer(defend_instead);
}
