//! Headless transition tests using the production plugins and settlement schedule.
use super::*;
use crate::content::characters::Realm;
use crate::content::items::{AttackMode, Dice};
use crate::content::level::LevelDefinition;
use crate::content::monster::MonsterBody;
use crate::content::species::{
    Disposition, MonsterAttack, MonsterCatalog, MonsterWeapon, Reach, Species,
};
use crate::content::spells::{SpellCatalog, SpellDefinition, SpellId};
use crate::game::actors::{Enchantment, Laid, Laying};
use crate::game::characters::{Gender, Profession, Race};
use crate::game::data::Catalogs;
use crate::game::hits;
use crate::game::magic;
use crate::game::magic::castable::{Learned, test_learn};
use crate::game::magic::casting::{Cast, MagicChoice, MagicNews, Source};
use crate::game::magic::may::Refusal;
use crate::game::magic::reach::Aim;
use crate::game::party::body::{PartyBody, PartyMovement};
use crate::game::party::roster;
use crate::game::time::GameClock;
use crate::game::world::hostility::Stance;
use crate::game::world::identify::{GroupMember, Identified, MonsterGroup};
use crate::game::world::level::Level;
use crate::game::world::navigation::{Walker, WalkerMotionConfig};
use crate::game::world::population::ScaledBody;
use avian3d::prelude::Position;

fn app() -> (App, Entity, Entity) {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_resource::<GameRng>()
        .init_resource::<GameClock>()
        .init_resource::<crate::game::factions::Factions>()
        .init_resource::<crate::game::difficulty::Difficulty>()
        .init_resource::<crate::game::world::search::Search>()
        .init_resource::<avian3d::collider_tree::ColliderTrees>()
        .init_resource::<Assets<LevelDefinition>>()
        .init_resource::<Assets<MonsterBody>>()
        .init_resource::<Assets<WalkerMotionConfig>>()
        .add_message::<crate::game::factions::FactionNews>()
        .add_message::<Identified>()
        .add_message::<crate::game::items::ItemNews>()
        .add_plugins((
            CombatPlugin,
            magic::MagicPlugin,
            hits::HitsPlugin,
            crate::game::actors::plugin,
        ));
    let mut spells: Vec<_> = (0..=255)
        .map(|id| SpellDefinition { id: SpellId(id), realm: Some(Realm::Divine), ..default() })
        .collect();
    spells[SpellId::HEAL_WOUNDS.0 as usize] = magic::tests::heal_wounds();
    spells[SpellId::FIRESTORM.0 as usize].dice = Some(Dice { count: 0, sides: 1, base: 100 });
    let kind = Species {
        disposition: Disposition::Hostile,
        faction: crate::game::factions::UNALIGNED,
        experience: 120,
        attacks_per_round: 1,
        swings_per_round: 1,
        combat_move_range: 2.0,
        attacks: vec![MonsterAttack {
            word: AttackWord::Claw,
            weapon: MonsterWeapon::Unarmed,
            reach: Reach::Touch,
            score: 50,
            modes: AttackMode::Swing.into(),
            damage: Dice { count: 1, sides: 1, base: 0 },
            effects: default(),
            sound_class: None,
        }],
        ..default()
    };
    app.insert_resource(Catalogs {
        spells: SpellCatalog::new(spells),
        species: MonsterCatalog(vec![kind]),
        ..default()
    });
    let world = app.world_mut();
    let profile =
        crate::game::characters::born("Priest", Race::Human, Gender::Male, Profession::Priest);
    let member = world.spawn(profile).id();
    test_learn(world, member, &[SpellId::HEAL_WOUNDS]);
    let party = roster::test_party(world, &[member]);
    world.entity_mut(party).insert((
        PartyBody::default(),
        PartyMovement::default(),
        Position::default(),
    ));
    let definition =
        world.resource_mut::<Assets<LevelDefinition>>().add(LevelDefinition::default());
    world.spawn(Level::test(definition));
    world.flush();
    (app, party, member)
}

fn own_side(world: &mut World, actor: Entity) -> Stance {
    use crate::game::world::hostility::{Allegiances, Sides};
    use bevy::ecs::system::RunSystemOnce;
    world
        .run_system_once(move |actors: Query<Allegiances>, sides: Sides| {
            sides.own(&actors.get(actor).unwrap())
        })
        .unwrap()
}

fn monster(world: &mut World, battle: Entity, distance: f32) -> Entity {
    let group = world.spawn(MonsterGroup::default()).id();
    monster_in(world, battle, distance, group)
}

fn monster_in(world: &mut World, battle: Entity, distance: f32, group: Entity) -> Entity {
    let made = crate::game::world::population::made_of(&world.resource::<Catalogs>().species.0[0]);
    let monster = world
        .spawn((
            made,
            Monster {
                placement: None,
                species: 0,
                body: ScaledBody { scale: 1.0, radius: 0.5, eye_height: 1.0 },
            },
            Vitals::full(20, 100),
            crate::game::actors::Frame { health: 20, stamina: 100 },
            Transform::from_xyz(0.0, Walker { speed: 1.0 }.float_height(), distance),
            Walker { speed: 1.0 },
            Combatant(battle),
            GroupMember(group),
        ))
        .id();
    // An actor of the level being played, as every monster is.
    if let Ok(level) = world.query_filtered::<Entity, With<Level>>().single(world) {
        world.entity_mut(monster).insert(crate::game::world::level::LevelOwned(level));
    }
    monster
}

/// Lay a spell of power one on a bearer, for `turns`, absorbing `absorbs`.
fn lay(world: &mut World, bearer: Entity, spell: SpellId, turns: u32, absorbs: Option<u32>) {
    use bevy::ecs::system::RunSystemOnce;
    let laid = Enchantment { spell, power: 1, boost: 0 };
    world
        .run_system_once(move |mut laying: Laying| laying.lay(bearer, laid, turns, absorbs))
        .unwrap();
    world.flush();
}

fn is_laid(world: &mut World, bearer: Entity, spell: SpellId) -> bool {
    use bevy::ecs::system::RunSystemOnce;
    world.run_system_once(move |laid: Laid| laid.has(bearer, spell)).unwrap()
}

/// Who comes into a fight is looked at, as the frame's engagement does:
/// what monsters make out, then each rule, then actual battle admission.
fn engage(world: &mut World) {
    use crate::game::combat::monster::sight;
    world.run_system_cached(sight::look).unwrap();
    engage::engage(world).unwrap();
}

fn refresh(world: &mut World) {
    world.flush();
    world.run_schedule(crate::game::actors::Settle);
}

/// The fight's round is being played, at this moment.
fn play(world: &mut World, fight: Entity, moment: u32) {
    let mut round = world.get_mut::<Round>(fight).unwrap();
    round.moment = Some(moment);
}

#[test]
fn finishing_a_run_stops_movement_but_keeps_its_combat_effect_for_the_round() {
    let (mut app, _, _) = app();
    let world = app.world_mut();
    let fight = world.spawn(Battle { party_pace: Some(PartyPace::Run), ..default() }).id();
    let (): () = world.run_system_cached(turn::accept).unwrap();
    let round = world.get::<Round>(fight).unwrap();
    assert!(!round.party_moving());
    assert!(round.party_runs_this_round());

    world.run_system_cached(next_moment).unwrap();
    assert!(world.get::<Round>(fight).unwrap().party_running());
    world.trigger(PartyMoveEnds);
    let round = world.get::<Round>(fight).unwrap();
    assert!(!round.party_moving());
    assert!(round.party_runs_this_round());
}

#[test]
fn an_ordered_melee_attack_lands_and_costs_stamina() {
    use crate::game::actors::arm::Arms;
    use crate::game::inventory::WeaponSlot;

    let (mut app, _, member) = app();
    let world = app.world_mut();
    let fight = world.spawn(Battle::default()).id();
    let foe = monster(world, fight, 0.3);
    refresh(world);
    play(world, fight, 10);
    world.entity_mut(member).insert((
        Ordered { action: crate::game::party::Order::Attack, spotting: 0 },
        Combatant(fight),
    ));
    let mut arms = world.get_mut::<Arms>(member).unwrap();
    let Arms::Hands(hands) = &mut *arms else { panic!("the member has hands") };
    let fist = &mut hands[WeaponSlot::Primary as usize];
    fist.rating = 1_000;
    fist.swings.most = 1;
    fist.rolls.unarmed = Some((Dice { count: 0, sides: 1, base: 6 }, Dice::default()));
    let stamina = world.get::<Vitals>(member).unwrap().stamina.current;
    let () = world.run_system_cached_with(turn::take_turn, member).unwrap();
    world.flush();
    assert!(world.get::<Vitals>(foe).unwrap().health.current < 20);
    assert!(world.get::<Vitals>(member).unwrap().stamina.current < stamina);
    assert!(world.resource_mut::<Messages<CombatNews>>().drain().any(|news| {
        matches!(news, CombatNews::Result { attacker, target, hits: 1, damage } if attacker == member && target == foe && damage > 0)
    }));
}

#[test]
fn a_poisoned_blow_damages_then_poisons_only_a_surviving_target() {
    use crate::content::items::{AttackEffect, AttackEffects};
    use crate::game::characters::{Condition, Conditions};
    use crate::game::hits::{
        Effect,
        definitions::{Blow, Rows},
        effects::Strike,
    };
    use crate::game::magic::Strength;

    let (mut app, _, _) = app();
    let world = app.world_mut();
    let fight = world.spawn(Battle::default()).id();
    let survivor = monster(world, fight, 1.0);
    let killed = monster(world, fight, 1.0);
    let mut effects = AttackEffects { strength: 8, ..default() };
    effects.chances[AttackEffect::Poison] = 100;
    let hit = |world: &mut World, victim, damage| {
        let strike = Strike::new(
            Rows::Blow(Blow { damage, effects, by_monster: false }),
            Strength { against: 100, ..default() },
            None,
        );
        hits::strike_now(world, strike, victim).unwrap()
    };

    world.insert_resource(GameRng::seeded(5));
    assert_eq!(
        hit(world, survivor, 5),
        [
            Effect::Damaged { victim: survivor, amount: 5 },
            Effect::Inflicted { victim: survivor, condition: Condition::Poisoned },
        ],
    );
    assert_eq!(world.get::<Conditions>(survivor).unwrap().poison, 8);
    assert_eq!(hit(world, killed, 20), [Effect::Damaged { victim: killed, amount: 20 }]);
    assert!(!world.get::<Conditions>(killed).unwrap().has(Condition::Poisoned));
}

#[test]
fn fallback_swaps_to_the_other_weapons_and_strikes_in_one_step() {
    use crate::content::items::{EquipClass, ItemDefinition, ItemId};
    use crate::game::inventory::EquipSlot;
    use crate::game::items::{CarriedAt, CarriedBy, Item};

    let (mut app, _, member) = app();
    app.add_plugins((crate::game::items::plugin, crate::game::inventory::weapon_sets::plugin));
    let world = app.world_mut();
    let fight = world.spawn(Battle::default()).id();
    let foe = monster(world, fight, 3.6);
    world.resource_mut::<CombatSettings>().autoswap_weapons = true;
    world.resource_mut::<Catalogs>().items.0.push(ItemDefinition {
        id: ItemId(0),
        class: EquipClass::ExtendedWeapon,
        weapon_skill: Some(crate::content::characters::Skill::Polearm),
        reach: Reach::Long,
        attack_modes: AttackMode::Thrust.into(),
        professions: enumset::EnumSet::all(),
        races: enumset::EnumSet::all(),
        genders: enumset::EnumSet::all(),
        ..default()
    });
    let weapon = world
        .spawn((
            Item(ItemId(0)),
            CarriedBy { member, at: CarriedAt::Worn(EquipSlot::AlternatePrimary) },
        ))
        .id();
    refresh(world);
    play(world, fight, 10);
    world.entity_mut(member).insert((
        Ordered { action: crate::game::party::Order::Attack, spotting: 0 },
        Combatant(fight),
    ));
    let () = world.run_system_cached_with(turn::take_turn, member).unwrap();
    world.flush();
    assert_eq!(world.get::<CarriedBy>(weapon).unwrap().at, CarriedAt::Worn(EquipSlot::Primary));
    assert!(world.resource_mut::<Messages<CombatNews>>().drain().any(|news| {
        matches!(news, CombatNews::Attack { attacker, target, .. } if attacker == member && target == foe)
    }));
}

#[test]
fn final_cloud_pulse_settles_and_credits_the_kill_before_victory() {
    let (mut app, _, member) = app();
    let world = app.world_mut();
    let fight = world.spawn(Battle::default()).id();
    play(world, fight, 101);
    world.get_mut::<Round>(fight).unwrap().attacked = true;
    let actor = monster(world, fight, 3.0);
    lay(world, actor, SpellId::FIRESTORM, 1, None);
    let before = world.get::<crate::game::characters::Experience>(member).unwrap().earned;
    world.run_schedule(FixedUpdate);
    assert!(world.get::<Vitals>(actor).unwrap().is_dead());
    assert_eq!(
        world.get::<crate::game::characters::Experience>(member).unwrap().earned,
        before + 120
    );
    let news: Vec<_> = world.resource_mut::<Messages<CombatNews>>().drain().collect();
    assert_eq!(
        news.iter()
            .filter(|n| matches!(n, CombatNews::Killed { actor: killed } if *killed == actor))
            .count(),
        1
    );
    assert!(news.iter().any(|n| matches!(n, CombatNews::Won { kills: 1, experience_each: 120 })));
    world.run_schedule(FixedUpdate);
    assert_eq!(
        world.get::<crate::game::characters::Experience>(member).unwrap().earned,
        before + 120
    );
}

#[test]
fn a_clouds_last_pulse_still_sees_the_targets_protection() {
    let (mut app, _, _) = app();
    let world = app.world_mut();
    let fight = world.spawn(Battle::default()).id();
    play(world, fight, 101);
    let actor = monster(world, fight, 3.0);
    lay(world, actor, SpellId::FIRESTORM, 1, None);
    lay(world, actor, SpellId::GUARDIAN_ANGEL, 1, Some(100));
    world.run_schedule(FixedUpdate);
    assert_eq!(world.get::<Vitals>(actor).unwrap().health.current, 20);
    world.flush();
    assert!(!is_laid(world, actor, SpellId::GUARDIAN_ANGEL));
}

#[test]
fn killing_a_turned_ally_awards_nothing_but_an_enemy_counts() {
    use crate::game::characters::{Condition, Lasting};
    let (mut app, _, _) = app();
    let world = app.world_mut();
    let battle = world.spawn(Battle::default()).id();
    let actor = monster(world, battle, 3.0);
    refresh(world);
    world
        .get_mut::<crate::game::characters::Conditions>(actor)
        .unwrap()
        .afflict(Condition::Turncoat, Lasting::Rounds(5));
    refresh(world);
    let kill = |world: &mut World, body: Entity| {
        world.get_mut::<Vitals>(body).unwrap().slay(None);
        world.trigger(crate::game::characters::Fell { body });
        world.flush();
    };
    kill(world, actor);
    assert_eq!(world.get::<Spoils>(battle).unwrap().experience, 0);
    // An enemy never turned counts.
    let enemy = monster(world, battle, 3.0);
    refresh(world);
    kill(world, enemy);
    assert_eq!(world.get::<Spoils>(battle).unwrap().kills, 1);
    assert_eq!(world.get::<Spoils>(battle).unwrap().experience, 120);
}

/// A member's cast in a fight, resolved in one pass: it provokes the foe it
/// is aimed at, pays its points whatever the roll, and a missile that went
/// off is reported as it leaves, then lands on arrival.
#[test]
fn a_members_blast_provokes_its_foe_pays_its_points_and_flies_to_it() {
    use crate::content::characters::Skill;
    use crate::content::spells::{Reach, Spellbook, Targeting, Usable};
    use crate::game::magic::{Outcome, SpellPoints};
    use crate::game::world::hostility::Provoked;
    let (mut app, _, member) = app();
    let world = app.world_mut();
    world.resource_mut::<Catalogs>().spells.0[SpellId::ENERGY_BLAST.0 as usize] = SpellDefinition {
        id: SpellId::ENERGY_BLAST,
        realm: Some(Realm::Fire),
        level: 1,
        cost: 1,
        books: Spellbook::Divinity.into(),
        targeting: Targeting::Enemy,
        reach: Reach::Long,
        usable: Usable::Always,
        missile: Some(1),
        dice: Some(Dice { base: 5, count: 0, sides: 1 }),
        ..default()
    };
    let mut character = world.get_mut::<crate::game::characters::Training>(member).unwrap();
    character.0[Skill::Divinity] = 100;
    character.0[Skill::FireMagic] = 100;
    test_learn(world, member, &[SpellId::ENERGY_BLAST]);
    world.entity_mut(member).insert(SpellPoints::default());
    let fight = world.spawn(Battle::default()).id();
    play(world, fight, 1);
    let foe = monster(world, fight, 3.0);
    refresh(world);
    let points = magic::test_points(world, member, Realm::Fire);
    assert!(points >= 1);
    let castable = Source::Learned(SpellId::ENERGY_BLAST);
    let choice = MagicChoice { castable, power: 1, aim: Aim::Body(foe) };
    world.trigger(Cast { caster: member, choice, again: false });
    world.flush();
    assert_eq!(magic::test_points(world, member, Realm::Fire), points - 1);
    let group = world.get::<GroupMember>(foe).unwrap().0;
    assert!(world.get::<Provoked>(group).is_some(), "its group is provoked");
    let news: Vec<_> = world.resource_mut::<Messages<MagicNews>>().drain().collect();
    assert!(
        matches!(news.as_slice(), [MagicNews::Done(report)] if report.outcome == Outcome::Cast),
        "{news:?}"
    );
    assert_eq!(
        world.query::<&hits::Deed>().iter(world).count(),
        1,
        "a missile flies to its victim"
    );
    assert!(world.get::<Round>(fight).unwrap().attacked);
    // Three metres at fifteen a second: it lands within the next step.
    world.resource_mut::<Time>().advance_by(std::time::Duration::from_millis(500));
    world.run_schedule(FixedUpdate);
    world.run_schedule(FixedUpdate);
    let news: Vec<_> = world.resource_mut::<Messages<MagicNews>>().drain().collect();
    assert!(
        matches!(news.as_slice(), [MagicNews::Landed { effects }] if !effects.is_empty()),
        "{news:?}"
    );
}

#[test]
fn a_target_leaving_play_does_not_cancel_other_arrivals() {
    use crate::game::hits::{
        definitions::{Blow, Rows},
        effects::Strike,
    };
    use bevy::ecs::{entity_disabling::Disabled, system::RunSystemOnce};

    let (mut app, _, _) = app();
    let world = app.world_mut();
    let fight = world.spawn(Battle::default()).id();
    let gone = monster(world, fight, 3.0);
    let remaining = monster(world, fight, 4.0);
    let strike = Strike::new(
        Rows::Blow(Blow { damage: 5, effects: default(), by_monster: false }),
        default(),
        None,
    );
    world.spawn(hits::Deed::flying(strike, [(gone, Some(0.1)), (remaining, Some(0.1))]));
    world.flush();
    world.entity_mut(gone).insert(Disabled);
    world.resource_mut::<Time>().advance_by(std::time::Duration::from_millis(200));
    world.run_system_once(hits::fly).unwrap();

    assert_eq!(world.get::<Vitals>(gone).unwrap().health.current, 20);
    assert_eq!(world.get::<Vitals>(remaining).unwrap().health.current, 15);
}

/// A provoked neutral group stands hostile as the action starts, before what
/// provoked it lands; a dead monster or one under Turncoat provokes nobody.
/// Engagement is told, and the hostile group enters the fight at once.
#[test]
fn a_provoked_neutral_group_stands_hostile_and_enters_the_fight() {
    use crate::game::characters::{Condition, Lasting};
    use crate::game::world::hostility::{Provocation, Stand};
    use crate::game::world::level::LevelOwned;
    let (mut app, ..) = app();
    let world = app.world_mut();
    let level = world.query_filtered::<Entity, With<Level>>().single(world).unwrap();
    let fight = world.spawn(Battle::default()).id();
    play(world, fight, 1);
    let neutral = |world: &mut World| {
        let foe = monster(world, fight, 500.0);
        let group = world.get::<GroupMember>(foe).unwrap().0;
        world.entity_mut(group).insert(LevelOwned(level));
        world.entity_mut(foe).remove::<Combatant>();
        world.trigger(Stand { group, stance: Some(Stance::Neutral) });
        world.flush();
        assert_eq!(own_side(world, foe), Stance::Neutral);
        (foe, group)
    };
    // Under Turncoat, or dead, it provokes nobody.
    let (turned, _) = neutral(world);
    world
        .get_mut::<crate::game::characters::Conditions>(turned)
        .unwrap()
        .afflict(Condition::Turncoat, Lasting::Rounds(5));
    world.trigger(Provocation { monster: turned });
    world.flush();
    assert_eq!(own_side(world, turned), Stance::Neutral);
    engage(world);
    assert!(world.get::<Combatant>(turned).is_none());
    let (foe, _) = neutral(world);
    world.trigger(Provocation { monster: foe });
    world.flush();
    assert_eq!(own_side(world, foe), Stance::Hostile);
    // Engagement looks at it the same step: the provoked hostile group
    // enters, far off as it is, which nothing else brings it to do.
    engage(world);
    assert_eq!(world.get::<Combatant>(foe), Some(&Combatant(fight)));
}

/// A spell for the member to cast: aimed as `targeting`, of this level,
/// costing one point, and doing `dice`.
fn spell_for(
    world: &mut World,
    id: SpellId,
    targeting: crate::content::spells::Targeting,
    level: u32,
    dice: Dice,
) {
    use crate::content::spells::{Reach, Spellbook, Usable};
    let mut spells = std::mem::take(&mut world.resource_mut::<Catalogs>().spells.0);
    spells[id.0 as usize] = SpellDefinition {
        id,
        realm: Some(Realm::Divine),
        level,
        cost: 1,
        books: Spellbook::Divinity.into(),
        targeting,
        reach: Reach::Long,
        usable: Usable::Always,
        dice: Some(dice),
        ..default()
    };
    // With the facts the table gives it (whether it can backfire).
    world.resource_mut::<Catalogs>().spells = SpellCatalog::new(spells);
}

/// The member knows these spells, has this skill in Divinity and Divine
/// magic and a hundred points to cast them with.
fn teach(world: &mut World, member: Entity, skill: u32, spells: &[SpellId]) {
    use crate::content::characters::Skill;
    let mut character = world.get_mut::<crate::game::characters::Training>(member).unwrap();
    character.0 = default();
    character.0[Skill::Divinity] = skill;
    character.0[Realm::Divine.skill()] = skill;
    world.get_mut::<Learned>(member).unwrap().0.clear();
    test_learn(world, member, spells);
    world.entity_mut(member).insert(magic::SpellPoints::default());
    magic::test_set_points(world, member, Realm::Divine, 100);
    refresh(world);
}

/// A cast, resolved in one pass; what it reported.
fn cast_in(world: &mut World, member: Entity, choice: MagicChoice) -> Vec<MagicNews> {
    world.trigger(Cast { caster: member, choice, again: false });
    world.flush();
    world.resource_mut::<Messages<MagicNews>>().drain().collect()
}

fn spell_choice((spell, power, aim): (SpellId, u32, Aim)) -> MagicChoice {
    let castable = Source::Learned(spell);
    MagicChoice { castable, power, aim }
}

/// A failure chance is raised for a cast late in a round, and is not held to
/// a hundred. An untrained priest casting a level 7 spell at power 7 fails
/// 70 + 7 * (18 - 1 - 1 + 7) = 231 in a hundred; on Expert (pace 40) at the
/// round's last moment that is (100 + 50 - 40) * 231 * 2 / 100 = 508, a third
/// of it, 169, the chance to backfire: every cast backfires. A Stamina cast
/// that does tires its caster by the spell's level and power, 7 + 7 = 14, and
/// then by its dice, 7d1 = 7, instead of restoring (`Magic Effects.cpp:3246`).
#[test]
fn a_late_cast_backfires_and_a_backfired_stamina_tires() {
    use crate::content::spells::Targeting;
    use crate::game::difficulty::Difficulty;
    let (mut app, _, member) = app();
    let world = app.world_mut();
    world.insert_resource(Difficulty::Expert);
    spell_for(world, SpellId::STAMINA, Targeting::Ally, 7, Dice { base: 0, count: 1, sides: 1 });
    teach(world, member, 0, &[SpellId::STAMINA]);
    let fight = world.spawn(Battle::default()).id();
    play(world, fight, 100);
    for _ in 0..10 {
        world.get_mut::<Vitals>(member).unwrap().stamina = crate::game::characters::Pool::full(100);
        magic::test_set_points(world, member, Realm::Divine, 100);
        let choice = spell_choice((SpellId::STAMINA, 7, Aim::Body(member)));
        let news = cast_in(world, member, choice);
        assert!(
            matches!(news.first(), Some(MagicNews::Done(report)) if report.outcome == magic::Outcome::Backfired),
            "{news:?}"
        );
        assert_eq!(world.get::<Vitals>(member).unwrap().stamina.current, 100 - 14 - 7);
    }
}

/// A silenced member can still cast an Alchemy spell if they have the skill
/// (`Magic.cpp:138-146`); any other spell, or an Alchemy one without it, is
/// refused.
#[test]
fn silence_stops_all_but_alchemy_in_the_hands_of_an_alchemist() {
    use crate::content::characters::Skill;
    use crate::content::spells::Targeting;
    use crate::game::characters::{Condition, Lasting};
    let (mut app, _, member) = app();
    let world = app.world_mut();
    // Heal Wounds is in the Alchemy book too; this one is Divinity's alone.
    spell_for(
        world,
        SpellId::ENERGY_BLAST,
        Targeting::Ally,
        1,
        Dice { base: 0, count: 0, sides: 1 },
    );
    teach(world, member, 100, &[SpellId::HEAL_WOUNDS, SpellId::ENERGY_BLAST]);
    world
        .get_mut::<crate::game::characters::Conditions>(member)
        .unwrap()
        .afflict(Condition::Silenced, Lasting::Rounds(9));
    refresh(world);
    let casts = |world: &mut World, spell| {
        let choice = spell_choice((spell, 1, Aim::Body(member)));
        let news = cast_in(world, member, choice);
        matches!(news.as_slice(), [MagicNews::Refused { refusal: Refusal::Silenced, .. }])
    };
    assert!(casts(world, SpellId::HEAL_WOUNDS), "no Alchemy, no voice");
    world.get_mut::<crate::game::characters::Training>(member).unwrap().0[Skill::Alchemy] = 5;
    refresh(world);
    assert!(!casts(world, SpellId::HEAL_WOUNDS), "an alchemist is not silenced for Alchemy");
    assert!(casts(world, SpellId::ENERGY_BLAST), "but is for the rest");
}

/// In a fight only what a member carries is within reach, not the party's
/// pool (`Magic.cpp:1317-1319`).
#[test]
fn a_pooled_item_cannot_be_used_in_a_fight() {
    let (mut app, party, member) = app();
    let world = app.world_mut();
    use crate::content::items::{ItemDefinition, ItemId, UseType};
    use crate::content::spells::ItemSpell;
    use crate::game::items::{Item, Pooled};
    let mut definition = ItemDefinition { id: ItemId(0), use_type: UseType::Potion, ..default() };
    definition.spell = Some(ItemSpell { spell: SpellId::HEAL_WOUNDS, power: 1 });
    world.resource_mut::<Catalogs>().items.0 = vec![definition];
    let item = world.spawn((Pooled(party), Item(ItemId(0)))).id();
    let choice = MagicChoice { castable: Source::Item(item), power: 1, aim: Aim::Body(member) };
    refresh(world);
    world.spawn(Battle::default());
    let news = cast_in(world, member, choice);
    assert!(matches!(news.as_slice(), [MagicNews::Refused { refusal: Refusal::CannotUse, .. }]));
    world.remove_resource::<Battle>();
    let news = cast_in(world, member, choice);
    assert!(!matches!(news.as_slice(), [MagicNews::Refused { refusal: Refusal::CannotUse, .. }]));
}

/// A spell at an enemy group takes the whole group of the foe aimed at, near
/// or far (`Magic.cpp:3714-3733`).
#[test]
fn a_group_spell_reaches_the_whole_group_however_far() {
    use crate::content::spells::Targeting;
    let (mut app, _, member) = app();
    let world = app.world_mut();
    spell_for(
        world,
        SpellId::ENERGY_BLAST,
        Targeting::EnemyGroup,
        1,
        Dice { base: 5, count: 0, sides: 1 },
    );
    teach(world, member, 100, &[SpellId::ENERGY_BLAST]);
    let fight = world.spawn(Battle::default()).id();
    let group = world.spawn(MonsterGroup::default()).id();
    let near = monster_in(world, fight, 3.0, group);
    let far = monster_in(world, fight, 40.0, group);
    refresh(world);
    let choice = spell_choice((SpellId::ENERGY_BLAST, 1, Aim::Body(near)));
    cast_in(world, member, choice);
    assert_eq!(world.get::<Vitals>(near).unwrap().health.current, 15);
    assert_eq!(world.get::<Vitals>(far).unwrap().health.current, 15, "forty metres away");
}

/// What a leeching spell drained is the magnitude cut to the victim's
/// health, whether or not a Guardian Angel took the blow (`Magic Effects.cpp:1626-1650`):
/// a Lifesteal of 10 on a foe the angel guards still heals 70%, 7.
#[test]
fn a_drain_gives_back_what_a_guardian_angel_took() {
    use crate::content::spells::Targeting;
    let (mut app, _, member) = app();
    let world = app.world_mut();
    spell_for(
        world,
        SpellId::LIFESTEAL,
        Targeting::Enemy,
        1,
        Dice { base: 10, count: 0, sides: 1 },
    );
    teach(world, member, 100, &[SpellId::LIFESTEAL]);
    let fight = world.spawn(Battle::default()).id();
    let foe = monster(world, fight, 3.0);
    refresh(world);
    lay(world, foe, SpellId::GUARDIAN_ANGEL, 10, Some(100));
    world.get_mut::<Vitals>(member).unwrap().health.current = 1;
    let choice = spell_choice((SpellId::LIFESTEAL, 1, Aim::Body(foe)));
    cast_in(world, member, choice);
    assert_eq!(world.get::<Vitals>(foe).unwrap().health.current, 20, "the angel took it");
    assert_eq!(world.get::<Vitals>(member).unwrap().health.current, 1 + 7);
}

/// An instrument's toll, its spell's level times 8 plus 20, tires like any
/// other fatigue: a Slowed player pays a quarter less (`Combat.cpp:2347-2354`,
/// `PC Item.cpp:1217`). Level 1 asks 28; slowed that is 28 - 25 * 28 / 100 =
/// 21. Played well or badly, the toll is the same.
#[test]
fn an_instruments_toll_is_scaled_like_other_fatigue() {
    use crate::content::characters::Skill;
    use crate::content::items::{EquipClass, ItemCatalog, ItemDefinition, ItemId, UseType};
    use crate::content::spells::ItemSpell;
    use crate::game::characters::{Condition, Lasting, Pool};
    use crate::game::items::{Place, Put, make};
    use bevy::ecs::system::RunSystemOnce;
    let (mut app, _, member) = app();
    app.add_plugins(crate::game::items::plugin);
    let world = app.world_mut();
    let lute = ItemDefinition {
        id: ItemId(0),
        name: "Lute".into(),
        class: EquipClass::Instrument,
        use_type: UseType::Instrument,
        professions: enumset::EnumSet::all(),
        races: enumset::EnumSet::all(),
        genders: enumset::EnumSet::all(),
        spell: Some(ItemSpell { spell: SpellId::HEAL_WOUNDS, power: 0 }),
        ..default()
    };
    world.resource_mut::<Catalogs>().items = ItemCatalog(vec![lute]);
    let item = world
        .run_system_once(|mut commands: Commands, content: Res<Catalogs>| {
            make(&mut commands, &content.items[ItemId(0)], 1, true)
        })
        .unwrap();
    world.flush();
    world.trigger(Put { item, at: Place::packed(member, 0) });
    world.flush();
    world
        .get_mut::<crate::game::characters::Conditions>(member)
        .unwrap()
        .afflict(Condition::Slowed, Lasting::Rounds(9));
    let choice = MagicChoice { castable: Source::Item(item), power: 1, aim: Aim::Body(member) };
    // A virtuoso plays it, a beginner (with no skill) cannot.
    for (music, played) in [(125, true), (0, false)] {
        world.get_mut::<crate::game::characters::Training>(member).unwrap().0[Skill::Music] = music;
        refresh(world);
        world.get_mut::<Vitals>(member).unwrap().stamina = Pool::full(100);
        let news = cast_in(world, member, choice);
        let badly =
            matches!(news.as_slice(), [MagicNews::Refused { refusal: Refusal::PlayedBadly, .. }]);
        assert_eq!(badly, !played, "{news:?}");
        assert_eq!(world.get::<Vitals>(member).unwrap().stamina.current, 100 - 21, "{news:?}");
    }
}

/// A monster that casts, with its spells in its slots and a budget, of a
/// kind that neither runs nor breathes.
fn caster(world: &mut World, monster: Entity, spells: &[SpellId]) {
    use crate::game::world::population::SpellBudget;
    let mut content = world.resource_mut::<Catalogs>();
    let mut kind = content.species.0[0].clone();
    kind.magic.chance = 100;
    for (slot, &spell) in kind.magic.spells.iter_mut().zip(spells) {
        content.spells.0[spell.0 as usize].monsters_cast = true;
        *slot = Some(spell);
    }
    let species = content.species.0.len() as u32;
    content.species.0.push(kind);
    world.get_mut::<Monster>(monster).unwrap().species = species;
    world.entity_mut(monster).insert(SpellBudget(100));
}

/// A group out of a fight, whose only way to reach the party is a spell,
/// opens a fight by it; without the spell it does not.
#[test]
fn a_group_whose_spell_reaches_the_party_opens_a_fight() {
    use crate::content::spells::Targeting;
    use crate::game::world::level::LevelOwned;
    let (mut app, ..) = app();
    let world = app.world_mut();
    spell_for(
        world,
        SpellId::ENERGY_BLAST,
        Targeting::Enemy,
        1,
        Dice { base: 5, count: 0, sides: 1 },
    );
    let level = world.query_filtered::<Entity, With<Level>>().single(world).unwrap();
    let standing_still = |world: &mut World, spells: &[SpellId]| {
        let fight = world.spawn_empty().id();
        let foe = monster(world, fight, 15.0);
        let group = world.get::<GroupMember>(foe).unwrap().0;
        world.entity_mut(group).insert(LevelOwned(level));
        world
            .entity_mut(foe)
            .remove::<Combatant>()
            .insert((Walker { speed: 0.0 }, Transform::from_xyz(0.0, 0.0, 15.0)));
        caster(world, foe, spells);
        world.despawn(fight);
        refresh(world);
        foe
    };
    let idle = standing_still(world, &[]);
    engage(world);
    assert!(world.get::<Combatant>(idle).is_none(), "no way to reach the party");
    world.despawn(idle);
    let blaster = standing_still(world, &[SpellId::ENERGY_BLAST]);
    engage(world);
    assert!(world.get::<Combatant>(blaster).is_some(), "its spell reaches the party");
}

/// Boiling Blood: a foe it kills bursts where it fell (its row's
/// `bursts_into`), and the burst harms another foe standing within its
/// radius of the fallen's feet.
#[test]
fn a_foe_boiling_blood_kills_bursts_and_harms_the_foe_beside_it() {
    use crate::content::spells::Targeting;
    let (mut app, _, member) = app();
    let world = app.world_mut();
    let kills = Dice { base: 100, count: 0, sides: 1 };
    spell_for(world, SpellId::BOILING_BLOOD, Targeting::Enemy, 1, kills);
    spell_for(
        world,
        SpellId::BOILING_BLOOD_EXPLOSION,
        Targeting::Radius,
        1,
        Dice { base: 5, count: 0, sides: 1 },
    );
    world.resource_mut::<Catalogs>().spells.0[SpellId::BOILING_BLOOD_EXPLOSION.0 as usize].radius =
        3.0;
    teach(world, member, 100, &[SpellId::BOILING_BLOOD]);
    let fight = world.spawn(Battle::default()).id();
    let boiled = monster(world, fight, 3.0);
    let beside = monster(world, fight, 4.0);
    let far = monster(world, fight, 30.0);
    refresh(world);
    cast_in(world, member, spell_choice((SpellId::BOILING_BLOOD, 1, Aim::Body(boiled))));
    assert!(world.get::<Vitals>(boiled).unwrap().is_dead());
    assert_eq!(world.get::<Vitals>(beside).unwrap().health.current, 15, "the burst");
    assert_eq!(world.get::<Vitals>(far).unwrap().health.current, 20, "out of its radius");
}

/// Eye for an Eye: a monster's spell at a member who has it laid comes back
/// on the monster, the charge is spent (power one, so it lifts), and the
/// news says it was reflected.
#[test]
fn eye_for_an_eye_turns_a_monsters_spell_back_on_it() {
    use crate::content::spells::Targeting;
    use crate::game::hits::Effect;
    let (mut app, _, member) = app();
    let world = app.world_mut();
    spell_for(
        world,
        SpellId::ENERGY_BLAST,
        Targeting::Enemy,
        1,
        Dice { base: 5, count: 0, sides: 1 },
    );
    let fight = world.spawn(Battle::default()).id();
    let caster = monster(world, fight, 3.0);
    refresh(world);
    lay(world, member, SpellId::EYE_FOR_AN_EYE, 10, None);
    assert!(is_laid(world, member, SpellId::EYE_FOR_AN_EYE));
    self::caster(world, caster, &[SpellId::ENERGY_BLAST]);
    let castable = Source::Monster(SpellId::ENERGY_BLAST);
    let choice = MagicChoice { castable, power: 1, aim: Aim::Body(member) };
    let news = cast_in(world, caster, choice);
    assert_eq!(world.get::<Vitals>(caster).unwrap().health.current, 15, "it came back");
    assert!(!is_laid(world, member, SpellId::EYE_FOR_AN_EYE), "its one charge is spent");
    let reflected = news.iter().any(|news| {
        matches!(news, MagicNews::Landed { effects }
            if effects.contains(&Effect::Reflected { victim: member }))
    });
    assert!(reflected, "{news:?}");
}

/// The priest knows a first-level Divine spell cast at a spot, and casts it
/// surely.
fn knows_spot_spell(world: &mut World, member: Entity, id: SpellId) {
    use crate::content::characters::Skill;
    use crate::content::spells::{Reach, Spellbook, Targeting, Usable};
    let mut catalogs = world.resource_mut::<Catalogs>();
    // Kept as the catalogue made it, with what it is for.
    let spell = &mut catalogs.spells.0[id.0 as usize];
    (spell.level, spell.cost, spell.books) = (1, 1, Spellbook::Divinity.into());
    (spell.targeting, spell.reach, spell.usable) = (Targeting::Point, Reach::Long, Usable::Always);
    spell.duration_base = 10;
    let mut training = world.get_mut::<crate::game::characters::Training>(member).unwrap();
    training.0[Skill::Divinity] = 100;
    training.0[Skill::DivineMagic] = 100;
    test_learn(world, member, &[id]);
    world.entity_mut(member).insert(magic::SpellPoints::default());
}

/// Cast a spell of the member's at a spot, at power 1.
fn cast_at_spot(world: &mut World, member: Entity, spell: SpellId, at: Vec3) -> Vec<MagicNews> {
    let castable = Source::Learned(spell);
    let choice = MagicChoice { castable, power: 1, aim: Aim::Point(at) };
    world.trigger(Cast { caster: member, choice, again: false });
    world.flush();
    world.resource_mut::<Messages<MagicNews>>().drain().collect()
}

/// Hypnotic Lure, cast at a spot a hostile monster sees within the far clip:
/// the monster, failing its save, is held by the lure, and outside a fight so
/// is its group, even one of it too far off to be tested itself.
#[test]
fn a_lure_holds_a_monster_failing_its_save_and_outside_a_fight_its_group() {
    use crate::game::magic::pointcasts::{Lure, LureInfluence};
    use crate::game::magic::workings::Response;
    let (mut app, _, member) = app();
    let world = app.world_mut();
    // A seed under which the monster's 5% save fails.
    world.insert_resource(GameRng::seeded(1));
    knows_spot_spell(world, member, SpellId::HYPNOTIC_LURE);
    let nobody = world.spawn_empty().id();
    let group = world.spawn(MonsterGroup::default()).id();
    let tested = monster_in(world, nobody, 4.0, group);
    // Past the far clip of 150 metres.
    let follower = monster_in(world, nobody, 400.0, group);
    for monster in [tested, follower] {
        world.entity_mut(monster).remove::<Combatant>();
    }
    refresh(world);
    let news = cast_at_spot(world, member, SpellId::HYPNOTIC_LURE, Vec3::new(0.0, 0.0, 2.0));
    assert!(
        matches!(news.as_slice(), [MagicNews::Done(report)] if report.outcome == magic::Outcome::Cast),
        "{news:?}"
    );
    let lure = world.query_filtered::<Entity, With<Lure>>().single(world).unwrap();
    for monster in [tested, follower] {
        let held = world.get::<LureInfluence>(monster).map(|held| (held.lure, held.response));
        assert_eq!(held, Some((lure, Response::Controlled)), "{monster}");
    }
}

/// Summon Elemental, in a fight, at a spot in sight: an elemental of the
/// summoner's side joins the fight as theirs; a second summoning while it
/// stands is refused.
#[test]
fn an_elemental_answers_in_a_fight_and_a_second_is_refused_while_it_stands() {
    use crate::game::magic::pointcasts::SummonedBy;
    use crate::game::world::hostility::{Sides, StandingBody};
    use crate::game::world::population::MonsterBodies;
    let (mut app, _, member) = app();
    let world = app.world_mut();
    knows_spot_spell(world, member, SpellId::SUMMON_ELEMENTAL);
    // The elementals of the first tier, of every element, have their kinds
    // and bodies, so that whichever answers can be made.
    let body = world
        .resource_mut::<Assets<MonsterBody>>()
        .add(MonsterBody { movement_rate: 0.0, ..default() });
    let elementals = magic::workings::ELEMENTALS;
    world.resource_mut::<Catalogs>().species.0.resize(*elementals.end() as usize + 1, default());
    let bodies = MonsterBodies(elementals.map(|species| (species, body.clone())).collect());
    let level = world.query_filtered::<Entity, With<Level>>().single(world).unwrap();
    world.entity_mut(level).insert((
        bodies,
        crate::game::world::triggers::LevelState::default(),
        crate::game::world::navigation::LevelNavigation::default(),
    ));
    let fight = world.spawn(Battle::default()).id();
    play(world, fight, 1);
    refresh(world);
    let at = Vec3::new(0.0, 0.0, 3.0);
    let news = cast_at_spot(world, member, SpellId::SUMMON_ELEMENTAL, at);
    assert!(
        matches!(news.as_slice(), [MagicNews::Done(report)] if report.outcome == magic::Outcome::Cast),
        "{news:?}"
    );
    refresh(world);
    use bevy::ecs::system::RunSystemOnce;
    let answered = world
        .run_system_once(
            |summoned: Query<(Entity, &SummonedBy, &Combatant, StandingBody)>, sides: Sides| {
                summoned
                    .iter()
                    .map(|(elemental, by, fighting, standing)| {
                        (elemental, by.0, fighting.0, standing.stance(&sides))
                    })
                    .collect::<Vec<_>>()
            },
        )
        .unwrap();
    let [(_, by, fighting, stance)] = answered.as_slice() else { panic!("{answered:?}") };
    assert_eq!((*by, *fighting, *stance), (member, fight, Stance::Friendly));
    let news = cast_at_spot(world, member, SpellId::SUMMON_ELEMENTAL, at);
    assert!(
        matches!(news.as_slice(), [MagicNews::Refused { refusal: Refusal::NoTarget, .. }]),
        "{news:?}"
    );
}
