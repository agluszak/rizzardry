//! A character being made, or what a member is to become
//! (`docs/rules/characters.md`, "How this is built"). A draft is an actor:
//! the sources a member has, its figures written as any actor's are, and
//! what may be spent on it as components of its own. Spending is an event;
//! accepting writes what it became onto its member.

use bevy::prelude::*;
use enum_map::EnumMap;
use enumset::EnumSet;

use super::progression::SpellPicks;
use super::{Birth, Calling, Experience, Identity, Profession, Training, Vitals};
use crate::content::characters::{Attribute, Skill};
use crate::content::spells::SpellId;
use crate::game::actors::{Abilities, Skills, UsableSkills};
use crate::game::data::Catalogs;
use crate::game::magic;
use crate::game::magic::castable::Learned;

/// One being made, or what a member is to become: no one yet, and taken in
/// by nothing of play.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct Drafted;

/// The member a level-up draft is to become; it goes with them.
#[derive(Component, Clone, Copy, Debug)]
#[relationship(relationship_target = Becoming)]
pub struct Becomes(pub Entity);

/// What a member is to become, while they choose.
#[derive(Component, Debug)]
#[relationship_target(relationship = Becomes, linked_spawn)]
pub struct Becoming(Entity);

impl Becoming {
    pub fn draft(&self) -> Entity {
        self.0
    }
}

/// A draft's point budgets, profession minimums and player allocations.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
pub struct Allotted {
    pub attribute_points: u32,
    pub skill_points: u32,
    pub forced: EnumMap<Attribute, u32>,
    pub attributes: EnumMap<Attribute, u32>,
    pub skills: EnumMap<Skill, u32>,
}

impl Allotted {
    pub fn attributes_left(&self) -> u32 {
        self.attribute_points
            - self.forced.values().sum::<u32>()
            - self.attributes.values().sum::<u32>()
    }

    pub fn skills_left(&self) -> u32 {
        self.skill_points - self.skills.values().sum::<u32>()
    }

    pub fn may_raise_attribute(&self, abilities: &Abilities, attribute: Attribute) -> bool {
        self.attributes_left() > 0
            && self.attribute_fits(abilities, attribute, step(self.attribute_points))
    }

    fn attribute_fits(&self, abilities: &Abilities, attribute: Attribute, limit: u32) -> bool {
        abilities.0[attribute] < 100 && self.forced[attribute] + self.attributes[attribute] < limit
    }

    pub fn may_raise_skill(
        &self,
        (training, usable): (&Training, &UsableSkills),
        skill: Skill,
    ) -> bool {
        self.skills_left() > 0
            && self.skill_fits((training, usable), skill, step(self.skill_points))
    }

    fn skill_fits(
        &self,
        (training, usable): (&Training, &UsableSkills),
        skill: Skill,
        limit: u32,
    ) -> bool {
        training.0[skill] < 75 && self.skills[skill] < limit && usable.0.contains(skill)
    }

    pub fn attributes_done(&self, abilities: &Abilities) -> bool {
        let limit = step(self.attribute_points);
        self.attributes_left() == 0
            || !EnumSet::<Attribute>::all().iter().any(|a| self.attribute_fits(abilities, a, limit))
    }

    pub fn skills_done(&self, sheet: (&Training, &UsableSkills)) -> bool {
        let limit = step(self.skill_points);
        self.skills_left() == 0
            || !sheet.1.0.iter().any(|skill| self.skill_fits(sheet, skill, limit))
    }
}

/// The spells picked, in the order they were picked.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
pub struct Picked(pub Vec<SpellId>);

impl Picked {
    pub fn spells(&self) -> impl Iterator<Item = SpellId> + '_ {
        let returning = self.0.contains(&SpellId::SET_PORTAL).then_some(SpellId::RETURN_TO_PORTAL);
        self.0.iter().copied().chain(returning)
    }

    pub fn contains(&self, spell: SpellId) -> bool {
        self.0.contains(&pick_key(spell))
    }

    fn learn(&self, actor: Entity, commands: &mut Commands) {
        if !self.0.is_empty() {
            let spells: Vec<_> = self.spells().collect();
            commands
                .entity(actor)
                .entry::<Learned>()
                .and_modify(move |mut known| known.0.extend(spells));
        }
    }
}

/// The most an attribute or a skill takes of a pool: a third of it rounded
/// up, at least 3, never more than the pool (retail `RecomputeAttributeLimits`,
/// `RecomputeSkillLimits`).
pub fn step(pool: u32) -> u32 {
    pool.div_ceil(3).max(3).min(pool)
}

/// What is spent on a draft, up or down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Allotment {
    Attribute(Attribute),
    Skill(Skill),
}

impl Allotment {
    pub fn allowed(
        self,
        up: bool,
        allotted: &Allotted,
        sheet: (&Abilities, &Training, &UsableSkills),
    ) -> bool {
        let (abilities, training, usable) = sheet;
        match (self, up) {
            (Self::Attribute(a), true) => allotted.may_raise_attribute(abilities, a),
            (Self::Attribute(a), false) => allotted.attributes[a] > 0,
            (Self::Skill(s), true) => allotted.may_raise_skill((training, usable), s),
            (Self::Skill(s), false) => allotted.skills[s] > 0,
        }
    }
}

/// A point is put into, or taken back from, an attribute or a skill.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Allot {
    #[event_target]
    pub draft: Entity,
    pub what: Allotment,
    pub up: bool,
}

/// Give back all user-allocated points of one kind, leaving forced raises.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Refund {
    #[event_target]
    pub draft: Entity,
    pub attributes: bool,
}

fn refund(
    refund: On<Refund>,
    mut drafts: Query<(&mut Allotted, &mut Abilities, &mut Training), With<Drafted>>,
) -> Result {
    let (mut allotted, mut abilities, mut training) = drafts.get_mut(refund.draft)?;
    if refund.attributes {
        for (attribute, put) in &mut allotted.attributes {
            abilities.0[attribute] -= std::mem::take(put);
        }
    } else {
        for (skill, put) in &mut allotted.skills {
            training.0[skill] -= std::mem::take(put);
        }
    }
    Ok(())
}

/// A spell is picked, or given back.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Pick {
    #[event_target]
    pub draft: Entity,
    pub spell: SpellId,
}

/// The profession a draft is to follow.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Follow {
    #[event_target]
    pub draft: Entity,
    pub profession: Profession,
}

/// A point goes in or comes back, within its limits.
fn allot(
    allot: On<Allot>,
    mut drafts: Query<(&mut Allotted, &mut Abilities, &mut Training, &UsableSkills)>,
) -> Result {
    let (mut allotted, mut abilities, mut training, usable) = drafts.get_mut(allot.draft)?;
    if !allot.what.allowed(allot.up, &allotted, (&abilities, &training, usable)) {
        return Ok(());
    }
    let (bought, value) = match allot.what {
        Allotment::Attribute(a) => (&mut allotted.attributes[a], &mut abilities.0[a]),
        Allotment::Skill(s) => (&mut allotted.skills[s], &mut training.0[s]),
    };
    if allot.up {
        *bought += 1;
        *value += 1;
    } else {
        *bought -= 1;
        *value -= 1;
    }
    Ok(())
}

/// Whether a member may take up a new profession at a level: one of their
/// gender, whose minimums their attributes reach within 3 each and 6 in all
/// (retail `DetermineEligibleProfessions`); their own always.
pub fn may_follow(
    profession: Profession,
    (birth, abilities, calling): (&Birth, &Abilities, &Calling),
) -> bool {
    if profession == calling.profession {
        return true;
    }
    if profession.row().only_gender.is_some_and(|only| only != birth.gender) {
        return false;
    }
    profession
        .row()
        .minimums
        .iter()
        .try_fold(0, |sum, (a, &n)| {
            let debt = n - n.min(abilities.0[a]);
            (debt <= 3 && sum + debt <= 6).then_some(sum + debt)
        })
        .is_some()
}

/// A member gains a level: what they are to become is a draft of them, the
/// level gained in the profession they follow, until they accept it or let
/// it go.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Advance {
    #[event_target]
    pub member: Entity,
}

/// The same live eligibility drives opening a draft and offering the player a level.
#[derive(bevy::ecs::system::SystemParam)]
pub struct Advancement<'w, 's> {
    members: Query<
        'w,
        's,
        (&'static Calling, &'static Experience, &'static Vitals),
        (With<crate::game::party::roster::PartyMember>, Without<Becoming>),
    >,
    busy: Query<
        'w,
        's,
        (),
        Or<(
            With<crate::game::world::level::Destination>,
            With<crate::game::npcs::conversation::Conversation>,
            With<crate::game::world::level::TravelQuestion>,
        )>,
    >,
    battle: Option<Res<'w, crate::game::combat::Battle>>,
}

impl Advancement<'_, '_> {
    pub fn ready(&self, member: Entity) -> bool {
        self.battle.is_none()
            && self.busy.is_empty()
            && self.members.get(member).is_ok_and(|(calling, experience, vitals)| {
                super::progression::ready(calling, experience, vitals)
            })
    }
}

#[derive(bevy::ecs::query::QueryData)]
struct LevelSource {
    birth: &'static Birth,
    calling: Ref<'static, Calling>,
    abilities: Ref<'static, Abilities>,
    training: Ref<'static, Training>,
    picks: Ref<'static, SpellPicks>,
    experience: Ref<'static, Experience>,
    learned: Ref<'static, Learned>,
}

impl LevelSourceItem<'_, '_> {
    fn changed_after(&self, drafted: Ref<Drafted>, now: bevy::ecs::change_detection::Tick) -> bool {
        [
            self.calling.last_changed(),
            self.abilities.last_changed(),
            self.training.last_changed(),
            self.picks.last_changed(),
            self.experience.last_changed(),
            self.learned.last_changed(),
        ]
        .into_iter()
        .any(|tick| tick.is_newer_than(drafted.added(), now))
    }
}

/// A preview of the member's next level. Their identity stays on the member.
fn advance(
    advance: On<Advance>,
    eligibility: Advancement,
    members: Query<(&Vitals, LevelSource)>,
    mut commands: Commands,
) -> Result {
    let member = advance.member;
    if !eligibility.ready(member) {
        return Ok(());
    }
    let (vitals, source) = members.get(member)?;
    commands
        .spawn((
            *source.birth,
            vitals.clone(),
            Drafted,
            Becomes(member),
            level_up(source.calling.profession, source),
        ))
        .observe(follow)
        .observe(pick_learning)
        .observe(accept);
    Ok(())
}

/// A level-up draft follows a profession: what was spent comes back, and it
/// is laid out again from its member (retail `InitializeCharacterLevelUp`,
/// `RebuildLevelUpPoolsForProfession`): a level more in the profession, the
/// next goal from the one passed, attributes raised to its minimums out of
/// the points, a new profession's skills and bonus skill raised to 5 for
/// free, and its spellbook skills too once its caster level reaches 1; a
/// pick more at caster level 1 or more.
fn follow(
    follow: On<Follow>,
    drafts: Query<&Becomes>,
    members: Query<LevelSource, Without<Becomes>>,
    mut commands: Commands,
) -> Result {
    let Follow { draft, profession } = *follow;
    let &Becomes(member) = drafts.get(draft)?;
    let source = members.get(member)?;
    if may_follow(profession, (source.birth, &source.abilities, &source.calling)) {
        commands.entity(draft).insert(level_up(profession, source));
    }
    Ok(())
}

fn level_up(profession: Profession, source: LevelSourceItem<'_, '_>) -> impl Bundle + use<> {
    let (was, mut abilities, mut training, mut picks, experience) = (
        &*source.calling,
        *source.abilities,
        (*source.training).clone(),
        (*source.picks).clone(),
        *source.experience,
    );
    let mut calling = was.clone();
    calling.profession = profession;
    calling.levels[profession] += 1;
    let experience = Experience { last_goal: was.experience_goal(&experience), ..experience };
    let mut allotted = Allotted { attribute_points: 6, skill_points: 9, ..default() };
    allotted.forced = match profession == was.profession {
        true => {
            allotted.attribute_points -=
                pay_down_debt(&mut abilities, profession, allotted.attribute_points);
            default()
        }
        false => raise_to_minimums(&mut abilities, profession),
    };
    if profession != was.profession {
        let row = profession.row();
        for &s in row.skills.iter().chain(std::iter::once(&row.bonus_skill)) {
            training.0[s] = training.0[s].max(5);
        }
    }
    let caster = magic::caster_level(&calling, profession);
    if caster == 1 && magic::caster_level(was, profession) < 1 {
        for book in profession.row().books {
            let s = book.skill();
            training.0[s] = training.0[s].max(5);
        }
    }
    if caster > 0 {
        picks.grant(profession, 1);
    }
    (calling, experience, abilities, training, picks, allotted, Picked::default())
}

/// Attributes fallen below one's own profession's minimums are a debt, paid
/// down out of a level's points a point at a time, the largest deficit first,
/// as far as the points go (retail `PayDownAttributeDebt`, CG:371-417). The
/// points it took.
fn pay_down_debt(abilities: &mut Abilities, profession: Profession, points: u32) -> u32 {
    let minimums = &profession.row().minimums;
    let mut paid = 0;
    let mut debt = EnumMap::from_fn(|a| minimums[a] - minimums[a].min(abilities.0[a]));
    while paid < points {
        let Some((worst, &amount)) =
            debt.iter().max_by_key(|&(a, amount)| (*amount, std::cmp::Reverse(a as u8)))
        else {
            break;
        };
        if amount == 0 {
            break;
        }
        debt[worst] -= 1;
        abilities.0[worst] += 1;
        paid += 1;
    }
    paid
}

/// A new profession's minimums, raised out of the points (retail
/// `ApplyProfessionMinimumAttributes`): what each raise took.
fn raise_to_minimums(abilities: &mut Abilities, profession: Profession) -> EnumMap<Attribute, u32> {
    let mut forced = EnumMap::default();
    for (a, &minimum) in &profession.row().minimums {
        forced[a] = minimum - minimum.min(abilities.0[a]);
        abilities.0[a] = abilities.0[a].max(minimum);
    }
    forced
}

/// The spell a pick holds it under: Set Portal brings Return to Portal for
/// one pick (retail `SelectCreationSpell`).
fn pick_key(id: SpellId) -> SpellId {
    if id == SpellId::RETURN_TO_PORTAL { SpellId::SET_PORTAL } else { id }
}

/// What picks are left of those granted once the spells picked are charged
/// to their books; none if they cannot all be.
pub fn picks_left(
    granted: &SpellPicks,
    calling: &Calling,
    picked: &[SpellId],
    content: &Catalogs,
) -> Option<SpellPicks> {
    let mut picks = granted.clone();
    for &id in picked {
        let books = content.spells.get(id)?.books;
        if !picks.spend(calling, books) {
            return None;
        }
    }
    Some(picks)
}

#[derive(bevy::ecs::query::QueryData)]
pub struct Learning {
    pub member: &'static Becomes,
    pub calling: Ref<'static, Calling>,
    pub traits: Ref<'static, crate::game::actors::Traits>,
    pub training: Ref<'static, Training>,
    pub allotted: Ref<'static, Allotted>,
    pub granted: Ref<'static, SpellPicks>,
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct Study<'w, 's> {
    members: Query<'w, 's, (&'static Learned, &'static Skills), Without<Becomes>>,
    content: Res<'w, Catalogs>,
}

impl LearningItem<'_, '_> {
    pub fn changed(&self) -> bool {
        self.calling.is_changed()
            || self.traits.is_changed()
            || self.training.is_changed()
            || self.allotted.is_changed()
            || self.granted.is_changed()
    }
}

impl Study<'_, '_> {
    /// Level-up spells use skills from before this level's allocation.
    pub fn may_pick(&self, plan: &LearningItem<'_, '_>, left: &SpellPicks, id: SpellId) -> bool {
        let id = pick_key(id);
        let Some(spell) = self.content.spells.get(id) else { return false };
        let Ok((owned, standing)) = self.members.get(plan.member.0) else { return false };
        if owned.0.contains(&id) {
            return false;
        }
        magic::can_learn(
            (&plan.calling, plan.traits.0, |skill| {
                plan.training.0[skill] - plan.allotted.skills[skill]
            }),
            standing,
            spell,
        ) && left.can_spend(&plan.calling, spell.books)
    }

    pub fn budget(&self, plan: &LearningItem<'_, '_>, picked: &Picked) -> Option<SpellPicks> {
        picks_left(&plan.granted, &plan.calling, &picked.0, &self.content)
    }
}

/// Pick a spell the member may learn now, or give one back.
fn pick_learning(
    pick: On<Pick>,
    mut drafts: Query<(Learning, &mut Picked)>,
    study: Study,
) -> Result {
    let (plan, mut picked) = drafts.get_mut(pick.draft)?;
    let id = pick_key(pick.spell);
    if let Some(at) = picked.0.iter().position(|&spell| spell == id) {
        picked.0.remove(at);
    } else if study.budget(&plan, &picked).is_some_and(|budget| study.may_pick(&plan, &budget, id))
    {
        picked.0.push(id);
    }
    Ok(())
}

/// A level-up draft is accepted.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Accept {
    #[event_target]
    pub draft: Entity,
}

/// Why a level-up draft may not be accepted yet.
pub fn unfinished(
    allotted: &Allotted,
    (abilities, training, usable): (&Abilities, &Training, &UsableSkills),
) -> Option<&'static str> {
    if !allotted.attributes_done(abilities) {
        return Some("Allocate the remaining attribute points.");
    }
    if !allotted.skills_done((training, usable)) {
        return Some("Allocate the remaining skill points.");
    }
    None
}

/// Accepting a level writes what the draft became onto its member: the
/// level, the profession, the attributes, the skills, the picks left and the
/// spells. Health, stamina, points and armour follow as figures do, with no
/// healing; a Gadgeteer's omnigun follows the level. The draft is gone.
fn accept(
    accept: On<Accept>,
    drafts: Query<(
        &Becomes,
        (&Allotted, &UsableSkills),
        (&Calling, &Experience, &Abilities, &Training, &SpellPicks, &Picked),
    )>,
    mut members: Query<
        (&mut Calling, &mut Experience, &mut Abilities, &mut Training, &mut SpellPicks),
        (Without<Drafted>, Without<Becomes>),
    >,
    content: Res<Catalogs>,
    mut commands: Commands,
) -> Result {
    let (
        &Becomes(member),
        (allotted, usable),
        (calling, experience, abilities, training, granted, picked),
    ) = drafts.get(accept.draft)?;
    if unfinished(allotted, (abilities, training, usable)).is_some() {
        return Ok(());
    }
    let Some(picks) = picks_left(granted, calling, &picked.0, &content) else { return Ok(()) };
    let (mut was, mut gained, mut base, mut trained, mut left) = members.get_mut(member)?;
    was.set_if_neq(calling.clone());
    gained.set_if_neq(*experience);
    base.set_if_neq(*abilities);
    trained.set_if_neq(training.clone());
    left.set_if_neq(picks);
    picked.learn(member, &mut commands);
    commands.trigger(crate::game::inventory::omnigun::Advanced { member });
    commands.entity(accept.draft).despawn();
    Ok(())
}

/// A draft whose member changed after it was made goes: what it was made
/// from is no longer what they are. What its own acceptance wrote is older
/// than any draft made after it.
fn let_go_stale(
    drafts: Query<(Entity, &Becomes, Ref<Drafted>)>,
    members: Query<LevelSource, Without<Drafted>>,
    ticks: bevy::ecs::system::SystemChangeTick,
    mut commands: Commands,
) {
    for (draft, &Becomes(member), made) in &drafts {
        if members.get(member).is_ok_and(|source| source.changed_after(made, ticks.this_run())) {
            commands.entity(draft).despawn();
        }
    }
}

/// The session a character being made belongs to; one not chosen for the
/// party goes with it, and one who joins is no longer of it.
#[derive(Component, Clone, Copy, Debug)]
#[relationship(relationship_target = Making)]
pub struct MadeIn(pub Entity);

/// The characters being made in a session.
#[derive(Component, Debug, Default)]
#[relationship_target(relationship = MadeIn, linked_spawn)]
pub struct Making(Vec<Entity>);

impl Making {
    pub fn entities(&self) -> &[Entity] {
        &self.0
    }
}

/// One being made to start a game: their skills are seeded from their
/// attributes as those change, and they pick first spells (its hook).
#[derive(Component, Clone, Copy, Debug, Default)]
#[component(on_add = newborn)]
pub struct Newborn;

fn newborn(mut world: bevy::ecs::world::DeferredWorld, context: bevy::ecs::lifecycle::HookContext) {
    world.commands().entity(context.entity).observe(pick_first).observe(conceive);
}

/// The attribute points a race, gender and profession leave to spend: 60
/// less what raising the race's attributes to the profession's minimums
/// costs (retail `ApplyProfessionMinimumAttributes`); none for a race with
/// no attributes of its own, a male Valkyrie, or minimums past 60.
pub fn budget(
    race: super::Race,
    gender: super::Gender,
    profession: Profession,
) -> Result<u32, &'static str> {
    birth_attributes(race, gender, profession).map(|(_, points)| points)
}

fn birth_attributes(
    race: super::Race,
    gender: super::Gender,
    profession: Profession,
) -> Result<(Abilities, u32), &'static str> {
    let base = race.row().attributes.ok_or("Choose a playable race.")?;
    if profession.row().only_gender.is_some_and(|only| only != gender) {
        return Err("Valkyries must be female.");
    }
    let mut abilities = Abilities(base);
    let required: u32 = raise_to_minimums(&mut abilities, profession).values().sum();
    if required > 60 {
        return Err("This race cannot meet the profession's requirements.");
    }
    Ok((abilities, 60 - required))
}

/// What a new character's skills start at: each of the profession's skills
/// and its bonus skill at its base, the average of its two attributes, times
/// 60 / (1 + the number of profession skills) / 100 (retail
/// `RebuildSkillAllocations`).
pub fn seeded(profession: Profession, abilities: &Abilities) -> Training {
    let row = profession.row();
    let mut training = Training::default();
    let share = 60 / (1 + row.skills.len() as u32);
    for &skill in row.skills.iter().chain(std::iter::once(&row.bonus_skill)) {
        training.0[skill] = super::skill_base(abilities, skill) * share / 100;
    }
    training
}

/// A character to be made is given a race, a gender and a profession, at
/// first or anew: what was spent comes back; they start at the race's
/// attributes, raised to the profession's minimums out of the 60; with the
/// recipe's portrait, personality and voice, and the profession's first
/// picks.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Conceive {
    #[event_target]
    pub draft: Entity,
    pub race: super::Race,
    pub gender: super::Gender,
    pub profession: Profession,
}

fn conceive(
    conceive: On<Conceive>,
    mut drafts: Query<&mut Identity>,
    mut commands: Commands,
) -> Result {
    let Conceive { draft, race, gender, profession } = *conceive;
    let Ok((abilities, points)) = birth_attributes(race, gender, profession) else { return Ok(()) };
    let (portrait, personality, voice) =
        super::creation::identity::defaults(race, gender, profession);
    let mut identity = drafts.get_mut(draft)?;
    identity.portrait = portrait.into();
    identity.personality = personality;
    identity.voice = voice;
    let mut picks = SpellPicks::default();
    picks.grant(profession, magic::starting_picks(profession));
    commands.entity(draft).insert((
        super::Birth { race, gender },
        // What the race is of itself, which its figures read: resistances,
        // carrying and armour.
        crate::game::actors::Nature::of_race(race),
        crate::game::actors::armour::born(race),
        Calling::begun(profession),
        seeded(profession, &abilities),
        abilities,
        picks,
        Allotted { attribute_points: points, skill_points: 15, ..default() },
        Picked::default(),
    ));
    Ok(())
}

/// A character to be made, before a race, gender and profession are chosen:
/// a Human Fighter, as the original's first page offers.
pub fn newborn_bundle(name: &str) -> impl Bundle {
    let identity = Identity { name: name.to_owned(), full_name: name.to_owned(), ..default() };
    (Drafted, identity, Vitals::full(1, 1), Experience::default())
}

/// Refund skills the draft can no longer use, then seed a new character's
/// training from its current attributes and the allocations that remain.
pub(crate) fn revise_training(
    mut drafts: Query<
        (&Calling, &Abilities, Ref<UsableSkills>, &mut Allotted, &mut Training, Has<Newborn>),
        (
            With<Drafted>,
            Or<(Changed<Abilities>, Changed<Allotted>, Changed<Calling>, Changed<UsableSkills>)>,
        ),
    >,
) {
    for (calling, abilities, usable, mut allotted, mut training, newborn) in &mut drafts {
        if usable.is_changed() {
            for skill in EnumSet::<Skill>::all() - usable.0 {
                if allotted.skills[skill] != 0 {
                    let points = std::mem::take(&mut allotted.skills[skill]);
                    if !newborn {
                        training.0[skill] -= points;
                    }
                }
            }
        }
        if newborn {
            let mut now = seeded(calling.profession, abilities);
            for (skill, &put) in &allotted.skills {
                now.0[skill] += put;
            }
            training.set_if_neq(now);
        }
    }
}

/// A new character picks one of the first-level spells of their books
/// (spells the game has, below the original's own), while picks are left;
/// one picked is given back; with all picks spent, the earliest picked but
/// the last gives way (retail `SelectSpell`).
fn pick_first(
    pick: On<Pick>,
    mut drafts: Query<(&Calling, &SpellPicks, &mut Picked)>,
    content: Res<Catalogs>,
) -> Result {
    let (calling, granted, mut picked) = drafts.get_mut(pick.draft)?;
    let id = pick.spell;
    if let Some(at) = picked.0.iter().position(|&spell| spell == id) {
        picked.0.remove(at);
    } else {
        let Some(spell) =
            content.spells.get(id).filter(|spell| may_pick_first(calling, granted, spell))
        else {
            return Ok(());
        };
        let fits = picks_left(granted, calling, &picked.0, &content)
            .is_some_and(|left| left.can_spend(calling, spell.books));
        if !fits {
            let before_last = picked.0.len().saturating_sub(1);
            let Some((at, _)) = picked.0[..before_last].iter().enumerate().min_by_key(|(_, s)| s.0)
            else {
                return Ok(());
            };
            picked.0.remove(at);
        }
        picked.0.push(id);
    }
    Ok(())
}

/// Whether a new character may pick a spell first: a first-level spell of
/// a realm, of one of their books, that the game has below the original's
/// own, if they pick any at all.
pub fn may_pick_first(
    calling: &Calling,
    granted: &SpellPicks,
    spell: &crate::content::spells::SpellDefinition,
) -> bool {
    let books =
        if granted.total() == 0 { EnumSet::empty() } else { calling.profession.row().books };
    spell.id.0 > 0
        && spell.id.0 < 0x72
        && spell.realm.is_some()
        && spell.level == 1
        && !(spell.books & books).is_empty()
}

/// The longest full name and nickname, in characters.
pub const NAME_LIMIT: usize = 39;
pub const NICKNAME_LIMIT: usize = 9;

/// Whether a nickname is another's already: nicknames tell characters
/// apart (retail `ValidateName`), compared trimmed.
pub fn nickname_taken<'a>(name: &str, others: impl IntoIterator<Item = &'a Identity>) -> bool {
    others.into_iter().any(|other| other.name.trim() == name.trim())
}

/// Why a new character may not join yet: a name, a nickname, a portrait, or
/// points left to spend. Picks may be kept for later.
pub fn unready(
    identity: &Identity,
    allotted: &Allotted,
    (abilities, training, usable): (&Abilities, &Training, &UsableSkills),
) -> Option<&'static str> {
    let bad = |name: &str| name.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c));
    if identity.full_name.trim().is_empty()
        || identity.full_name.chars().count() > NAME_LIMIT
        || bad(&identity.full_name)
    {
        return Some("Enter a valid full name of 1–39 characters.");
    }
    if identity.name.trim().is_empty() {
        return Some("Enter a nickname.");
    }
    if identity.name.chars().count() > NICKNAME_LIMIT || bad(&identity.name) {
        return Some("Enter a valid nickname of at most nine characters.");
    }
    if identity.portrait.is_empty() || !identity.portrait.bytes().all(|c| c.is_ascii_alphanumeric())
    {
        return Some("Choose a portrait.");
    }
    unfinished(allotted, (abilities, training, usable))
}

/// A new character joins the party, complete (retail
/// `FinalizeCreatedCharacter`, `AddCharacterStartingEquipment`): what was
/// spent is theirs, their goal is their profession's weight, their health,
/// stamina and points are full, and they carry their starting equipment.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Join {
    #[event_target]
    pub draft: Entity,
    pub party: Entity,
}

fn join(
    join: On<Join>,
    drafts: Query<
        (&Identity, &super::Birth, &Calling, &Training, &SpellPicks, &Picked),
        With<Drafted>,
    >,
    content: Res<Catalogs>,
    mut commands: Commands,
) -> Result {
    let Join { draft, party } = *join;
    let (identity, birth, calling, training, granted, picked) = drafts.get(draft)?;
    let picks = picks_left(granted, calling, &picked.0, &content)
        .ok_or("a joined character's picks hold")?;
    picked.learn(draft, &mut commands);
    let skills = Skills::affected(training, calling, &super::Conditions::default());
    let starting =
        crate::game::party::roster::starting_items(birth.race, calling.profession, &skills);
    commands.entity(draft).remove::<(Drafted, Newborn, MadeIn, Allotted, Picked)>().insert((
        Name::new(identity.name.clone()),
        picks,
        crate::game::party::roster::PartyMember(party),
    ));
    crate::game::party::roster::outfit(&mut commands, draft, starting, &content);
    Ok(())
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, let_go_stale)
        .add_observer(join)
        .add_observer(allot)
        .add_observer(refund)
        .add_observer(advance);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::characters::Realm;
    use crate::content::characters::{Gender, Race};
    use crate::content::spells::{SpellCatalog, SpellDefinition, Spellbook};
    use crate::game::characters::born;

    /// Whether an actor knows a spell: has learned it as a castable.
    fn knows(world: &mut World, actor: Entity, id: SpellId) -> bool {
        world.get::<Learned>(actor).is_some_and(|known| known.0.contains(&id))
    }

    /// Three first-level Divinity spells, as the game's catalogue has them.
    fn divine_firsts() -> Catalogs {
        let first = |id: u8| SpellDefinition {
            id: SpellId(id),
            realm: Some(Realm::Divine),
            level: 1,
            cost: 1,
            books: Spellbook::Divinity.into(),
            ..default()
        };
        let mut spells: Vec<SpellDefinition> =
            (0..=20).map(|id| SpellDefinition { id: SpellId(id), ..default() }).collect();
        for id in [6, 13, 16] {
            spells[id as usize] = first(id);
        }
        Catalogs { spells: SpellCatalog::new(spells), ..default() }
    }

    /// A new Priest spends every attribute and skill point within their
    /// steps and picks their two first spells; a third pick gives way to the
    /// earliest but the last; with a name, a nickname and a portrait they
    /// are ready to join.
    #[test]
    fn a_new_priest_spends_every_point_and_picks_two_first_spells() {
        let mut app = App::new();
        app.add_plugins(crate::game::actors::plugin)
            .init_resource::<crate::game::rng::GameRng>()
            .insert_resource(divine_firsts());
        let world = app.world_mut();
        let draft = world.spawn((newborn_bundle("Pia"), Newborn)).id();
        let (race, gender, profession) = (Race::Human, Gender::Female, Profession::Priest);
        world.trigger(Conceive { draft, race, gender, profession });
        world.flush();
        crate::game::actors::settle(world);
        assert_eq!(world.get::<Allotted>(draft).unwrap().skill_points, 15);
        for attribute in EnumSet::<Attribute>::all() {
            for _ in 0..30 {
                world.trigger(Allot { draft, what: Allotment::Attribute(attribute), up: true });
            }
        }
        world.flush();
        crate::game::actors::settle(world);
        let allotted = world.get::<Allotted>(draft).unwrap();
        assert_eq!(allotted.attributes_left(), 0, "the pool is spent");
        assert!(allotted.attributes.values().all(|&put| put <= step(allotted.attribute_points)));
        for spell in [6, 13, 16] {
            world.trigger(Pick { draft, spell: SpellId(spell) });
        }
        world.flush();
        let picked = &world.get::<Picked>(draft).unwrap().0;
        assert_eq!(picked, &[SpellId(13), SpellId(16)], "the third gives way to the first");
        crate::game::actors::settle(world);
        let usable = world.get::<UsableSkills>(draft).unwrap().0;
        for skill in usable.iter() {
            for _ in 0..6 {
                world.trigger(Allot { draft, what: Allotment::Skill(skill), up: true });
            }
        }
        world.flush();
        crate::game::actors::settle(world);
        let identity = Identity {
            name: "Pia".into(),
            full_name: "Pia of Arnika".into(),
            portrait: "humf1".into(),
            ..default()
        };
        world.entity_mut(draft).insert(identity);
        let mut ready =
            world.query::<(&Identity, &Allotted, (&Abilities, &Training, &UsableSkills))>();
        let (identity, spent, sheet) = ready.get(world, draft).unwrap();
        assert_eq!(unready(identity, spent, sheet), None);
        assert!(world.get::<Picked>(draft).unwrap().contains(SpellId(16)));
        assert!(!knows(world, draft, SpellId(16)), "a pick is not learned before joining");
    }

    /// A Priest whose experience has reached the goal gains a level: the
    /// draft made of them lasts while frames pass, takes the level's 6
    /// attribute and 9 skill points, at most 3 apiece, and a spell, and
    /// accepting it writes the level and the spell onto them; the draft is
    /// gone.
    #[test]
    fn a_member_gains_a_level_through_a_draft_gone_once_accepted() {
        let mut app = App::new();
        app.add_plugins(crate::game::actors::plugin)
            .init_resource::<crate::game::rng::GameRng>()
            .insert_resource(divine_firsts());
        let world = app.world_mut();
        let member = world.spawn(born("A", Race::Human, Gender::Male, Profession::Priest)).id();
        crate::game::magic::castable::test_learn(world, member, &[SpellId(16)]);
        crate::game::party::roster::test_party(world, &[member]);
        let goal = world.get::<Calling>(member).unwrap().experience_goal(&Experience::default());
        world.get_mut::<Experience>(member).unwrap().earned = goal;
        crate::game::actors::settle(world);
        let strength_before = world.get::<Abilities>(member).unwrap().0[Attribute::Strength];

        world.trigger(Advance { member });
        world.flush();
        // Frames pass while the player chooses: nothing lets the draft go.
        for _ in 0..3 {
            app.update();
        }
        let world = app.world_mut();
        let mut drafts = world.query::<(Entity, &Becomes)>();
        let (draft, _) = drafts.single(world).expect("one draft of the member");
        let allotted = world.get::<Allotted>(draft).unwrap();
        assert_eq!((allotted.attribute_points, allotted.skill_points), (6, 9));

        for _ in 0..4 {
            world.trigger(Allot {
                draft,
                what: Allotment::Attribute(Attribute::Strength),
                up: true,
            });
        }
        for attribute in [Attribute::Vitality, Attribute::Dexterity] {
            for _ in 0..3 {
                world.trigger(Allot { draft, what: Allotment::Attribute(attribute), up: true });
            }
        }
        world.flush();
        let allotted = world.get::<Allotted>(draft).unwrap();
        assert_eq!(allotted.attributes[Attribute::Strength], 3, "no more than 3 an attribute");
        crate::game::actors::settle(world);
        let usable = world.get::<UsableSkills>(draft).unwrap().0;
        assert!(usable.contains(Realm::Divine.skill()), "the preview sees the member's spell");
        let preview_points = |world: &World| {
            world.get::<crate::game::magic::SpellPoints>(draft).unwrap().most(Realm::Divine)
        };
        assert!(preview_points(world) > 0);
        for skill in usable.iter().take(3) {
            for _ in 0..3 {
                world.trigger(Allot { draft, what: Allotment::Skill(skill), up: true });
            }
        }
        world.flush();
        crate::game::actors::settle(world);
        let before_pick = preview_points(world);
        world.trigger(Pick { draft, spell: SpellId(6) });
        world.flush();
        crate::game::actors::settle(world);
        assert!(preview_points(world) > before_pick, "pending spells raise the live preview");

        world.trigger(Accept { draft });
        world.flush();
        assert!(world.get_entity(draft).is_err(), "the draft is gone");
        assert_eq!(world.get::<Calling>(member).unwrap().level(), 2);
        let strength = world.get::<Abilities>(member).unwrap().0[Attribute::Strength];
        assert_eq!(strength, strength_before + 3);
        assert!(knows(world, member, SpellId(6)), "the spell picked");
        assert!(knows(world, member, SpellId(16)), "and the spell known before");
    }
}
