//! Device remarks are presentation-only, actor-bound, and never draw gameplay RNG.
use super::{
    PresentationRng,
    voice::{pc_voice_path, pc_voice_stem},
};
use crate::game::world::level::InPlay;
use crate::{
    content::ui::TextTable,
    game::{
        characters::{Condition, Gender, Vitals},
        party::roster::PartyRoster,
        world::{interaction::LockNews, level::Destination},
    },
};
use bevy::ecs::system::SystemParam;
use bevy::{
    asset::LoadState,
    audio::{AudioPlayer, AudioSource, PlaybackSettings},
    prelude::*,
};
use rand::Rng;

#[derive(Message)]
pub struct SpokenRemark {
    pub actor: Entity,
    pub text: String,
}

#[derive(Component)]
pub(super) struct PendingRemark {
    actor: Entity,
    requested: u16,
    delay: Timer,
    audio: Option<(u16, Handle<AudioSource>)>,
    quotes: Option<Handle<TextTable>>,
    /// Asked for by the conversation, which it does not wait out.
    dialogue: bool,
}
#[derive(Component)]
pub(super) struct PlayingRemark;

/// The party members who can speak a remark, in roster order: everyone
/// awake enough to fight, recruited NPCs included.
#[derive(SystemParam)]
pub(super) struct Speakers<'w, 's> {
    roster: Single<'w, 's, &'static PartyRoster>,
    fit: Query<'w, 's, (), With<crate::game::actors::CanFight>>,
}
impl Speakers<'_, '_> {
    fn eligible(&self, excluded: Option<Entity>) -> impl Iterator<Item = Entity> + '_ {
        self.roster.iter().filter(move |&actor| excluded != Some(actor) && self.fit.contains(actor))
    }

    fn pick(
        &self,
        excluded: Option<Entity>,
        eligible: impl Fn(Entity) -> bool,
        rng: &mut PresentationRng,
    ) -> Option<Entity> {
        let options: Vec<_> = self.eligible(excluded).filter(|&actor| eligible(actor)).collect();
        (!options.is_empty()).then(|| options[rng.0.random_range(0..options.len())])
    }

    fn includes(&self, actor: Entity) -> bool {
        self.roster.contains(&actor) && self.fit.contains(actor)
    }
}

pub(super) fn queue_device_remarks(
    mut commands: Commands,
    mut news: MessageReader<LockNews>,
    speakers: Speakers,
    level: Single<Entity, With<InPlay>>,
    mut rng: ResMut<PresentationRng>,
) {
    for news in news.read() {
        let event = match news {
            LockNews::Locked | LockNews::NotInCombat => 511,
            LockNews::Trapped { remark: true } => {
                if rng.0.random_range(0..100) < 20 {
                    25
                } else {
                    512
                }
            }
            LockNews::Disarmed { .. } if rng.0.random_range(0..100) < 40 => 516,
            _ => continue,
        };
        let candidates: Vec<_> = speakers.eligible(None).collect();
        if candidates.is_empty() {
            continue;
        }
        // Retail's cyclic skip over eligible party slots, not a global Character query.
        let actor = candidates[rng.0.random_range(0..8) % candidates.len()];
        say(&mut commands, *level, actor, event, 0.6, false);
    }
}

/// A party member remarks on the conversation (retail
/// `PickRandomPartySpeaker`): someone awake other than the selected member,
/// who becomes the selected member.
pub(super) fn queue_dialogue_remarks(
    mut commands: Commands,
    mut remarks: MessageReader<crate::game::npcs::conversation::PartyRemark>,
    speakers: Speakers,
    level: Single<Entity, With<InPlay>>,
    mut selected: ResMut<super::main_screen::SelectedMember>,
    mut rng: ResMut<PresentationRng>,
) {
    for remark in remarks.read() {
        // The member named says it; otherwise someone fit other than the
        // selected member, who becomes the selected member.
        let actor = match remark.speaker {
            Some(actor) if speakers.includes(actor) => actor,
            Some(_) => continue,
            None => {
                let Some(actor) = speakers.pick(selected.0, |_| true, &mut rng) else { continue };
                selected.0 = Some(actor);
                actor
            }
        };
        say(&mut commands, *level, actor, remark.event, remark.after, true);
    }
}

/// Below this percent of their health a wounded member says they are going
/// down (retail `g_portrait_low_health_percent`), and below half they may cry
/// out (`g_flee_hp_fraction`).
const GOING_DOWN_BELOW: u32 = 20;
const CRIES_OUT_BELOW: u32 = 50;

/// What a member says: going down (3), crying out (2 or 28); another
/// reacting to a man's death (18), a woman's (19), or one of the first two
/// in the order (20); a lone survivor (22); someone after more than one
/// death (21).
const GOING_DOWN: u16 = 3;
const CRIES_OUT: [u16; 2] = [2, 28];
const MOURNS: [u16; 3] = [18, 19, 20];
const LAST_STANDING: u16 = 22;
/// What a wounded member may say after, one of three at random (retail
/// special events 7, 17 and 18 past the first remapped one).
const AFTER_A_WOUND: [u16; 3] = [507, 517, 518];
const AFTER_LOSSES: u16 = 21;

/// Members who fell since the round began.
#[derive(Resource, Default)]
pub(super) struct Fallen(u32);

fn say(
    commands: &mut Commands,
    level: Entity,
    actor: Entity,
    event: u16,
    after: f32,
    dialogue: bool,
) {
    commands.spawn((
        PendingRemark {
            actor,
            requested: event,
            delay: Timer::from_seconds(after, TimerMode::Once),
            audio: None,
            quotes: None,
            dialogue,
        },
        ChildOf(level),
    ));
}

/// What a member says of a kill worth speaking of (retail event 25).
const NOTABLE_KILL: u16 = 25;

/// A member speaks of a kill worth speaking of (retail `RecordMonsterKill`).
pub(super) fn react_to_feats(
    mut commands: Commands,
    mut news: MessageReader<crate::game::combat::CombatNews>,
    speakers: Speakers,
    level: Single<Entity, With<InPlay>>,
) {
    for news in news.read() {
        let crate::game::combat::CombatNews::Feat { member } = news else { continue };
        if speakers.includes(*member) {
            say(&mut commands, *level, *member, NOTABLE_KILL, 0.0, false);
        }
    }
}

/// The party reacts to its wounds and its dead (retail
/// `QueueDamageReactionEvents`, `QueuePartyDeathReaction`): a member still
/// standing below a fifth of their health says they are going down, below
/// half may cry out, a moment and a half later; and whatever the wound, one
/// of three remarks follows, unless the same is already waiting for them.
/// When one dies, another member reacts three seconds later, one past the
/// first two of the order if it was one of those.
pub(super) fn react_to_wounds(
    mut commands: Commands,
    mut damaged: MessageReader<crate::game::hits::Damaged>,
    speakers: Speakers,
    order: Single<&PartyRoster>,
    members: Query<(
        &crate::game::characters::Birth,
        &Vitals,
        &crate::game::characters::Conditions,
    )>,
    level: Single<Entity, With<InPlay>>,
    mut fallen: ResMut<Fallen>,
    waiting: Query<&PendingRemark>,
    camp: Option<Res<crate::game::camp::Camp>>,
    mut rng: ResMut<PresentationRng>,
) {
    for hurt in damaged.read() {
        let Some(seat) = order.get_index_of(&hurt.body) else { continue };
        let (birth, vitals, conditions) =
            members.get(hurt.body).expect("one seated in the party is a member");
        if hurt.died {
            fallen.0 += 1;
            let first_two = seat < 2;
            let event = if first_two {
                MOURNS[2]
            } else if birth.gender == Gender::Male {
                MOURNS[0]
            } else {
                MOURNS[1]
            };
            if let Some(mourner) = speakers.pick(
                Some(hurt.body),
                |other| !first_two || order.get_index_of(&other).is_some_and(|s| s >= 2),
                &mut rng,
            ) {
                say(&mut commands, *level, mourner, event, 3.0, false);
            }
            continue;
        }
        // Wounds taken in camp, which the original keeps as its "surprise",
        // are not remarked on.
        if camp.is_some() {
            continue;
        }
        let asleep = conditions.has(Condition::Asleep) || conditions.has(Condition::Unconscious);
        let percent = vitals.health.current * 100 / vitals.health.max.max(1);
        let event = if asleep || percent >= CRIES_OUT_BELOW {
            None
        } else if percent < GOING_DOWN_BELOW {
            Some(GOING_DOWN)
        } else {
            Some(CRIES_OUT[rng.0.random_range(0..2)])
        };
        let can_speak = speakers.includes(hurt.body);
        if let Some(event) = event.filter(|_| can_speak) {
            say(&mut commands, *level, hurt.body, event, 1.5, false);
        }
        let after = AFTER_A_WOUND[rng.0.random_range(0..AFTER_A_WOUND.len())];
        let already = waiting.iter().any(|w| w.actor == hurt.body && w.requested == after);
        if !already && can_speak {
            say(&mut commands, *level, hurt.body, after, 0.0, false);
        }
    }
}

/// As a round begins after members fell in the last (retail
/// `QueueLastSurvivorEvent`, `QueueTurnReactionEvent`): the last one standing
/// speaks, or, when more than one fell, someone does.
pub(super) fn react_to_losses(
    _: On<crate::game::combat::RoundBegan>,
    mut commands: Commands,
    speakers: Speakers,
    level: Single<Entity, With<InPlay>>,
    mut fallen: ResMut<Fallen>,
    mut rng: ResMut<PresentationRng>,
) {
    let fell = std::mem::take(&mut fallen.0);
    if fell == 0 {
        return;
    }
    let standing: Vec<_> = speakers.eligible(None).collect();
    match standing.len() {
        0 => {}
        1 => say(&mut commands, *level, standing[0], LAST_STANDING, 0.0, false),
        _ if fell > 1 => {
            let one = standing[rng.0.random_range(0..standing.len())];
            say(&mut commands, *level, one, AFTER_LOSSES, 0.0, false);
        }
        _ => {}
    }
}

/// What a member says as a condition becomes their worst (retail
/// `QueueConditionChangeReaction`), if anything: one of several at random
/// where the original picks.
fn on_taking(condition: Condition) -> &'static [u16] {
    use Condition::*;
    match condition {
        Slowed => &[515],
        Silenced => &[510],
        Irritated | Nauseated => &[502],
        Diseased | Poisoned | Hexed | Infatuated => &[5, 6],
        Blind => &[7],
        Webbed | Paralyzed => &[9],
        Afraid => &[501],
        Insane => &[500],
        Unconscious => &[508, 519, 520],
        Drained | Turncoat | Asleep | Missing => &[],
    }
}

/// What another member says when one goes missing.
const ONE_MISSING: u16 = 40;
/// What a member says once raised, once back or free of an infatuation,
/// and once a condition lifts with nothing left or with something left
/// (retail `QueueConditionClearedReaction`).
const RAISED: u16 = 12;
const BACK: u16 = 11;
const RECOVERED: u16 = 0x55;
const BETTER: u16 = 0x54;

/// What each member's conditions were when last looked at, and whether they
/// were alive.
#[derive(Default)]
pub(super) struct Afflictions(bevy::ecs::entity::EntityHashMap<(Vec<Condition>, bool)>);

/// The party speaks of what takes hold of it and what lifts: as a condition
/// becomes a member's worst, and as one lifts (retail
/// `QueueConditionChangeReaction`, `QueueConditionClearedReaction`).
pub(super) fn react_to_conditions(
    mut commands: Commands,
    members: Query<
        (Entity, &Vitals, Ref<crate::game::characters::Conditions>),
        (
            Or<(Changed<Vitals>, Changed<crate::game::characters::Conditions>)>,
            With<crate::game::party::roster::PartyMember>,
        ),
    >,
    speakers: Speakers,
    level: Single<Entity, With<InPlay>>,
    mut known: Local<Afflictions>,
    mut rng: ResMut<PresentationRng>,
) {
    for (member, vitals, conditions) in &members {
        let alive = !vitals.is_dead();
        let entry = known.0.entry(member);
        let bevy::platform::collections::hash_map::Entry::Occupied(mut entry) = entry else {
            entry.or_insert_with(|| (conditions.iter().map(|&(c, _)| c).collect(), alive));
            continue;
        };
        let (before, was_alive) = entry.get_mut();
        if alive == *was_alive && !conditions.is_changed() {
            continue;
        }
        let worst = conditions.worst();
        let mut said = None;
        if alive && !*was_alive {
            said = Some((member, RAISED));
        } else if let Some(worst) = worst.filter(|w| !before.contains(w)) {
            if worst == Condition::Missing {
                said =
                    speakers.pick(Some(member), |_| true, &mut rng).map(|one| (one, ONE_MISSING));
            } else {
                let lines = on_taking(worst);
                if !lines.is_empty() {
                    said = Some((member, lines[rng.0.random_range(0..lines.len())]));
                }
            }
        } else if let Some(&lifted) = before.iter().find(|&&c| !conditions.has(c)) {
            let line = match lifted {
                Condition::Infatuated | Condition::Missing => Some(BACK),
                Condition::Drained | Condition::Turncoat | Condition::Asleep => None,
                _ if worst.is_none() => Some(RECOVERED),
                _ => Some(BETTER),
            };
            said = line.map(|line| (member, line));
        }
        if conditions.is_changed() {
            before.clear();
            before.extend(conditions.iter().map(|&(c, _)| c));
        }
        *was_alive = alive;
        if let Some((speaker, event)) = said
            && speakers.includes(speaker)
        {
            say(&mut commands, *level, speaker, event, 0.0, false);
        }
    }
}

/// Drop interrupted/obsolete remarks instead of building a stale voice backlog.
/// Gameplay never waits for the sound or quote assets.
pub(super) fn play_device_remarks(
    mut commands: Commands,
    time: Res<Time<Real>>,
    assets: Res<AssetServer>,
    audio: Res<Assets<AudioSource>>,
    tables: Res<Assets<TextTable>>,
    scripts: crate::game::npcs::access::Scripts,
    mut pending: Query<(Entity, &mut PendingRemark)>,
    roster: Option<Single<&PartyRoster>>,
    members: Query<
        (
            &crate::game::characters::Conditions,
            &crate::game::characters::Identity,
            &crate::game::characters::Birth,
        ),
        With<crate::game::actors::CanFight>,
    >,
    people: crate::game::npcs::People,
    catalogs: Res<crate::game::data::Catalogs>,
    speaking: Query<(), With<PlayingRemark>>,
    #[cfg(feature = "dev")] clips: Query<(), With<crate::dev::TestSpeech>>,
    conversations: Query<
        (),
        (
            With<crate::game::npcs::conversation::Conversation>,
            Without<crate::game::npcs::conversation::Closing>,
        ),
    >,
    entering: Query<(), With<Destination>>,
    mut text: MessageWriter<SpokenRemark>,
) {
    let mut busy = !speaking.is_empty();
    #[cfg(feature = "dev")]
    {
        busy |= !clips.is_empty();
    }
    let talking = !conversations.is_empty();
    let traveling = !entering.is_empty();
    let delta = time.delta();
    for (entity, mut remark) in &mut pending {
        let actor = remark.actor;
        let member = members
            .get(actor)
            .ok()
            .filter(|_| !traveling && roster.as_ref().is_some_and(|r| r.contains(&actor)));
        let Some((conditions, identity, birth)) = member else {
            commands.entity(entity).despawn();
            continue;
        };
        if !remark.delay.tick(delta).is_finished() {
            continue;
        }
        if busy || (talking && !remark.dialogue) {
            commands.entity(entity).despawn();
            continue;
        }
        let event = if conditions.has(Condition::Silenced) {
            510
        } else if conditions.has(Condition::Insane) {
            500
        } else {
            remark.requested
        };
        if remark.audio.as_ref().is_none_or(|(loaded, _)| *loaded != event) {
            let npc = people.id(actor);
            let stem = npc.map_or_else(
                || pc_voice_stem(birth.gender, identity.personality, identity.voice),
                |id| catalogs.npcs[id].party_voice_stem(),
            );
            remark.audio = Some((event, assets.load(pc_voice_path(&stem, event))));
            remark.quotes = (npc.is_none() && event == NOTABLE_KILL)
                .then(|| assets.load(format!("retail://data/quotes/pcs/{stem}.msg")));
        }
        let sound = &remark.audio.as_ref().unwrap().1;
        if matches!(assets.get_load_state(sound.id()), Some(LoadState::Failed(_))) {
            commands.entity(entity).despawn();
            continue;
        }
        if !audio.contains(sound) {
            continue;
        }
        let quote = if let Some(person) = people.person(actor) {
            scripts
                .get(person)
                .and_then(|script| script.quotes.get(event as usize))
                .and_then(|quote| quote.text.first().map(AsRef::as_ref))
        } else if let Some(quotes) = &remark.quotes {
            let table = tables.get(quotes);
            if table.is_none()
                && !matches!(assets.get_load_state(quotes), Some(LoadState::Failed(_)))
            {
                continue;
            }
            table.and_then(|table| table.get(NOTABLE_KILL as usize))
        } else {
            None
        };
        if let Some(line) = quote.map(str::trim).filter(|line| !line.is_empty()) {
            text.write(SpokenRemark { actor, text: line.to_owned() });
        }
        commands.entity(entity).remove::<PendingRemark>().insert((
            PlayingRemark,
            AudioPlayer::new(sound.clone()),
            PlaybackSettings::DESPAWN,
        ));
        busy = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::npcs::NpcId;
    use crate::game::characters::{Gender, Profession, Race};
    use bevy::ecs::system::RunSystemOnce;

    fn member(world: &mut World, name: &str) -> Entity {
        world
            .spawn(crate::game::characters::born(
                name,
                Race::Human,
                Gender::Male,
                Profession::Fighter,
            ))
            .id()
    }

    /// Retail `PickRandomPartySpeaker` picks over every party place, the
    /// NPC places included; a recruited NPC speaks with its own sound set.
    #[test]
    fn a_recruited_npc_is_an_eligible_speaker() {
        let mut world = World::new();
        let pc = member(&mut world, "Made");
        let recruit = member(&mut world, "Drazic");
        let person = world.spawn(crate::game::npcs::ActorId(NpcId(0))).id();
        world.entity_mut(recruit).insert(crate::game::npcs::CompanionOf(person));
        crate::game::party::roster::test_party(&mut world, &[pc, recruit]);
        let eligible =
            world.run_system_once(|s: Speakers| s.eligible(None).collect::<Vec<_>>()).unwrap();
        assert_eq!(eligible, [pc, recruit]);
        let others = world
            .run_system_once(move |s: Speakers| s.eligible(Some(pc)).collect::<Vec<_>>())
            .unwrap();
        assert_eq!(others, [recruit], "the excluded member does not answer itself");
    }
}
