//! Retail character statistics and skills review pages.
use super::super::screen_art::{BitmapText, Picture, PictureCrop, format_text, set_text};
use super::{InventoryArt, InventoryScreen, absolute};
use crate::content::characters::{Attribute, Skill};
use crate::content::items::EquipClass;
use crate::content::ui::SpriteSheet;
use crate::game::data::Catalogs;
use crate::game::inventory::EquipSlot;
use crate::game::items::{Cursed, Items};
use crate::game::party::roster::PartyRoster;
use crate::presentation::retail_controls::ControlSkin;
use crate::presentation::retail_controls::FocusRing;
use crate::presentation::retail_controls::button_art;
use crate::presentation::screen_art::spawn_picture as picture;
use crate::presentation::screen_art::{place_skill_row, skill_rows, visible_if};
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui::Selected;
use bevy::ui_widgets::{Activate, SelectedTab, Tab, TabList, tablist_self_update};
use bevy::ui_widgets::{SetSliderValue, SliderRange, SliderValue, SliderValueChange};
use enumset::EnumSet;

#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Items,
    Statistics,
    Skills,
    Spells,
}
#[derive(Component)]
pub(super) struct PageButton(pub(super) Page);
#[derive(Component)]
pub(super) struct PageTabs;

#[derive(Component)]
pub(super) enum Field {
    String(usize),
    InfoString(Option<usize>, Option<usize>),
    Attribute(Attribute),
    Skill(Skill),
    SkillName(Skill),
    Bonus,
    Effect(usize),
    HandName(bool),
    CombatValue(usize),
    Kills,
    Deaths,
}
#[derive(Component, Default)]
pub(super) struct StatsInfo {
    armour: bool,
    filter: EffectFilter,
    items: bool,
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum EffectFilter {
    #[default]
    All,
    Beneficial,
    Detrimental,
}
#[derive(Component)]
pub(super) enum EffectButton {
    Filter(EffectFilter),
    Items,
}
#[derive(Component)]
pub(super) struct StatsScroll;
#[derive(Component)]
pub(super) struct InfoToggle;
#[derive(Component)]
pub(super) struct InfoBackground;
#[derive(Component)]
pub(super) struct SkillRow(Skill);
#[derive(Component)]
pub(super) enum Bar {
    Attribute(Attribute),
    SkillBase(Skill),
    SkillBonus(Skill),
}

fn label(
    commands: &mut Commands,
    parent: Entity,
    font: Handle<SpriteSheet>,
    at: Vec2,
    width: f32,
    field: Field,
) {
    let label = crate::presentation::screen_art::spawn_label(
        commands,
        parent,
        BitmapText {
            font,
            at,
            width,
            justify: if width > 0.0 {
                bevy::text::Justify::Center
            } else {
                bevy::text::Justify::Left
            },
            ..default()
        },
    );
    commands.entity(label).insert(field);
}
fn bar(
    commands: &mut Commands,
    parent: Entity,
    sheet: Handle<SpriteSheet>,
    at: Vec2,
    kind: Bar,
    frame: usize,
) {
    commands.spawn((
        kind,
        Picture { sheet, frame, at, bounds: None },
        PictureCrop::horizontal(0.0, 0.0),
        ChildOf(parent),
    ));
}
fn panel(commands: &mut Commands, root: Entity, page: Page) -> Entity {
    commands
        .spawn((
            page,
            Node {
                display: Display::None,
                ..absolute(Vec2::new(0.0, 165.0), Vec2::new(640.0, 285.0))
            },
            ChildOf(root),
        ))
        .id()
}

pub(super) fn build(commands: &mut Commands, root: Entity, art: &InventoryArt) -> Entity {
    super::progression::build(commands, root, art);
    // Retail's item actions: Identify, Merge, Split, Use, Drop, Use on Item,
    // Use on Character and Cast. The ones without their gameplay operations
    // yet show retail's disabled art.
    for (i, base) in [0, 10, 5, 15, 20, 30, 35, 25].into_iter().enumerate() {
        let at = Vec2::new(i as f32 * 44.0, 450.0);
        let action = match i {
            0 => super::ItemAction::Identify,
            1 => super::ItemAction::Merge,
            _ => {
                picture(commands, root, art.item_buttons.clone(), base + 3, at);
                continue;
            }
        };
        commands
            .spawn((
                super::ItemActionButton(action),
                button_art(
                    art.item_buttons.clone(),
                    at,
                    ControlSkin::new(base, base + 1, base + 2, base + 4, base + 3),
                ),
                absolute(at, Vec2::new(44.0, 30.0)),
                ChildOf(root),
            ))
            .observe(super::press_item_action);
    }
    let list = commands
        .spawn((
            PageTabs,
            TabList::default(),
            absolute(Vec2::new(420.0, 450.0), Vec2::new(176.0, 30.0)),
            Pickable::IGNORE,
            ChildOf(root),
        ))
        .observe(tablist_self_update)
        .id();
    let mut initial = Entity::PLACEHOLDER;
    for (i, (page, base)) in
        [(Page::Items, 0), (Page::Spells, 10), (Page::Skills, 15), (Page::Statistics, 5)]
            .into_iter()
            .enumerate()
    {
        let at = Vec2::new(i as f32 * 44.0, 0.0);
        let mut button = commands.spawn((
            Tab,
            ControlSkin::new(base, base + 1, base + 4, base + 2, base + 3),
            Hovered::default(),
            Picture { sheet: art.page_buttons.clone(), frame: base, bounds: Some(base), at },
            absolute(at, Vec2::new(44.0, 30.0)),
            Pickable::default(),
            FocusRing,
            ChildOf(list),
        ));
        button.insert(PageButton(page));
        if page == Page::Items {
            initial = button.id();
        }
    }
    commands.entity(list).insert(SelectedTab(Some(initial)));
    let stats = panel(commands, root, Page::Statistics);
    commands.entity(stats).insert(StatsInfo::default());
    picture(commands, stats, art.stats_page.clone(), 1, Vec2::ZERO);
    let background =
        picture(commands, stats, art.combat_panel.clone(), 0, Vec2::new(310.0, -165.0));
    commands.entity(background).insert(InfoBackground);
    let at = Vec2::new(318.0, -26.0);
    commands
        .spawn((
            InfoToggle,
            button_art(art.combat_buttons.clone(), at, ControlSkin::new(15, 17, 16, 19, 15)),
            absolute(at, Vec2::splat(20.0)),
            ChildOf(stats),
        ))
        .observe(toggle_info);
    let mut caption = |x, y, width, field| {
        label(commands, stats, art.font.clone(), Vec2::new(x, y), width, field);
    };
    for (x, y, width, field) in [
        (347., -155., 285., Field::InfoString(Some(0x8b0), Some(0x8be))),
        (350., -117., 0., Field::InfoString(Some(0x8b1), None)),
        (430., -117., 32., Field::CombatValue(8)),
        (470., -131., 80., Field::HandName(true)),
        (552., -131., 80., Field::HandName(false)),
        (474., -33., 0., Field::InfoString(None, Some(0x8bf))),
        (350., -33., 0., Field::String(0x935)),
        (350., -19., 0., Field::String(0x936)),
        (430., -33., 32., Field::Kills),
        (430., -19., 32., Field::Deaths),
        (10., 10., 287., Field::String(0x937)),
        (10., 141., 287., Field::String(0x938)),
        (315., 10., 315., Field::String(0x939)),
        (16., 157., 0., Field::Bonus),
    ] {
        caption(x, y, width, field);
    }
    for (i, id) in [0x8b6, 0x8bd, 0x8bc, 0x8ba, 0x8bb, 0x8b7, 0x8b8, 0x8b9].into_iter().enumerate()
    {
        let y = -117. + i as f32 * 14.;
        caption(504., y, 94., Field::InfoString(Some(id), None));
        caption(470., y, 32., Field::CombatValue(i));
    }
    for (i, id) in (1052..1064).enumerate() {
        let x = if i < 6 { 350. } else { 495. };
        caption(x, -131. + (i % 6) as f32 * 14., 0., Field::InfoString(None, Some(id)));
    }
    let names = [0x924, 0x925, 0x926, 0x927, 0x928, 0x92a, 0x929];
    let attributes = EnumSet::<Attribute>::all().iter().zip(names).enumerate();
    for (i, (attribute, name)) in attributes.clone() {
        let y = 25. + i as f32 * 14.;
        caption(10., y, 123., Field::String(name));
        caption(264., y, 33., Field::Attribute(attribute));
    }
    for i in 0..17 {
        caption(350., 26. + i as f32 * 14., 0., Field::Effect(i));
    }
    for (i, (attribute, _)) in attributes {
        bar(
            commands,
            stats,
            art.slider.clone(),
            Vec2::new(136., 26. + i as f32 * 14.),
            Bar::Attribute(attribute),
            0,
        );
    }
    for (i, (y, button)) in [
        (25., EffectButton::Filter(EffectFilter::Beneficial)),
        (49., EffectButton::Filter(EffectFilter::Detrimental)),
        (78., EffectButton::Items),
    ]
    .into_iter()
    .enumerate()
    {
        let at = Vec2::new(316.0, y);
        commands
            .spawn((
                button,
                button_art(
                    art.effect_filters.clone(),
                    at,
                    ControlSkin::new(
                        i * 5,
                        i * 5 + 2,
                        if i == 2 { 15 } else { i * 5 + 1 },
                        if i == 2 { 17 } else { i * 5 + 4 },
                        i * 5 + 3,
                    ),
                ),
                absolute(at, Vec2::splat(24.0)),
                ChildOf(stats),
            ))
            .observe(select_filter);
    }
    let track = crate::presentation::retail_controls::step_scrollbar(
        commands,
        stats,
        art.scroll.clone(),
        Vec2::new(612.0, 25.0),
        215.0,
        0.0,
    );
    commands.entity(track).insert(StatsScroll);
    commands
        .spawn((
            crate::presentation::retail_controls::ScrollWheel(track),
            absolute(Vec2::new(349.0, 25.0), Vec2::new(259.0, 247.0)),
            Pickable::default(),
            ChildOf(stats),
        ))
        .observe(crate::presentation::retail_controls::scroll_wheel);
    let skills = panel(commands, root, Page::Skills);
    picture(commands, skills, art.skills_page.clone(), 2, Vec2::ZERO);
    let expert = picture(commands, skills, art.skills_page.clone(), 0, Vec2::new(310.0, -165.0));
    commands.entity(expert).insert(ExpertBackdrop);
    for (i, (x, y, frame)) in
        [(352.0, 8.0, 2), (352.0, 204.0, 3), (34.0, 9.0, 0), (34.0, 134.0, 1), (352.0, -132.0, 4)]
            .into_iter()
            .enumerate()
    {
        commands.spawn((
            Picture {
                sheet: art.skills_icons.clone(),
                frame,
                at: Vec2::new(x - 22.0, y - 3.0),
                bounds: None,
            },
            CategoryIcon(i),
            ChildOf(skills),
        ));
    }
    for skill in EnumSet::<Skill>::all() {
        let row = commands
            .spawn((SkillRow(skill), absolute(Vec2::ZERO, Vec2::new(273.0, 14.0)), ChildOf(skills)))
            .id();
        picture(commands, row, art.skills_page.clone(), 3, Vec2::ZERO);
        commands
            .spawn((
                super::info::InfoTarget { subject: super::info::Subject::Skill(skill), root },
                absolute(Vec2::ZERO, Vec2::new(109.0, 14.0)),
                Pickable::default(),
                ChildOf(row),
            ))
            .observe(super::info::open_info);
        label(commands, row, art.font.clone(), Vec2::new(2.0, 1.0), 107.0, Field::SkillName(skill));
        label(commands, row, art.font.clone(), Vec2::new(238.0, 1.0), 36.0, Field::Skill(skill));
        bar(commands, row, art.slider.clone(), Vec2::new(111.0, 2.0), Bar::SkillBase(skill), 0);
        bar(commands, row, art.slider.clone(), Vec2::new(111.0, 2.0), Bar::SkillBonus(skill), 1);
    }
    initial
}
#[derive(Component)]
pub(super) struct CategoryIcon(usize);
#[derive(Component)]
pub(super) struct ExpertBackdrop;

fn select_filter(
    click: On<Activate>,
    buttons: Query<&EffectButton>,
    mut info: Single<&mut StatsInfo>,
    slider: Single<Entity, With<StatsScroll>>,
    mut commands: Commands,
) {
    if let Ok(button) = buttons.get(click.entity) {
        match *button {
            EffectButton::Filter(filter) => {
                info.filter = if info.filter == filter { EffectFilter::All } else { filter };
            }
            EffectButton::Items => info.items = !info.items,
        }
        commands
            .trigger(SetSliderValue { entity: *slider, change: SliderValueChange::Absolute(0.0) });
    }
}
fn toggle_info(_: On<Activate>, mut info: Single<&mut StatsInfo>) {
    info.armour = !info.armour;
}

fn words(value: impl std::fmt::Debug) -> String {
    let value = format!("{value:?}");
    let mut result = String::new();
    for (i, c) in value.chars().enumerate() {
        if i > 0 && c.is_uppercase() {
            result.push(' ');
        }
        result.push(c);
    }
    result
}
fn condition_heading(prefix: &str, name: &str) -> String {
    // Trim only the outer edges of the joined heading, just as retail displays it.
    if prefix.trim().is_empty() {
        name.trim().to_owned()
    } else if name.trim().is_empty() {
        prefix.trim().to_owned()
    } else {
        format!("{} {}", prefix.trim_start(), name.trim_end())
    }
}

pub(super) fn show_pages(
    selected: Single<&SelectedTab, With<PageTabs>>,
    buttons: Query<&PageButton>,
    mut pages: Query<(&Page, &mut Node, &mut Visibility)>,
) {
    let current = selected.0.and_then(|entity| buttons.get(entity).ok()).map(|button| button.0);
    for (page, mut node, mut visibility) in &mut pages {
        let shown = Some(*page) == current;
        crate::presentation::screen_art::display_if(&mut node, shown);
        visibility.set_if_neq(visible_if(shown));
    }
}

pub(super) fn refresh(
    (laid, party, held, curses): (
        crate::game::actors::Laid,
        Option<Single<Entity, With<crate::game::party::roster::Party>>>,
        Items,
        Query<&Cursed>,
    ),
    bearers: Query<(&crate::game::actors::arm::Arms, &crate::game::actors::Initiative)>,
    screen: Single<&InventoryScreen>,
    characters: Query<(
        (&crate::game::characters::Calling, &crate::game::actors::UsableSkills),
        &crate::game::characters::Vitals,
        &crate::game::characters::Conditions,
        &crate::game::actors::Attributes,
        &crate::game::actors::Skills,
    )>,
    roster: Option<Single<&PartyRoster>>,
    profiles: Query<&crate::game::actors::Skills>,
    tallies: Query<&crate::game::characters::Tally>,
    info: Option<Single<&StatsInfo>>,
    slider: Option<Single<(Entity, &SliderValue, &SliderRange), With<StatsScroll>>>,
    mut commands: Commands,
    content: If<Res<Catalogs>>,
    art: Res<InventoryArt>,
    strings: crate::presentation::screen_art::GameStrings,
    mut fields: Query<(&Field, &mut BitmapText)>,
    mut info_background: Query<&mut Picture, With<InfoBackground>>,
    mut scratch: Local<String>,
) -> Result {
    use std::borrow::Cow;
    let member = screen.member;
    let ((calling, usable), vitals, ailing, attributes, skills) = characters.get(member).unwrap();

    let tally = tallies.get(screen.member).copied().unwrap_or_default();
    // The sheet shows the primary weapon slot's numbers.
    let primary = crate::game::inventory::WeaponSlot::Primary;
    let (arms, attacks) = bearers.get(member)?;
    let Some(hand) = arms.all().iter().find(|hand| hand.hand == primary) else {
        return Ok(());
    };
    let armour_view = info.as_ref().is_some_and(|info| info.armour);
    let effect_filter = info.as_ref().map_or(EffectFilter::All, |info| info.filter);
    let show_items = info.as_ref().is_some_and(|info| info.items);
    let worn = |slot| held.worn(member, slot);
    let main = worn(EquipSlot::Primary);
    let unarmed = main.is_none() && worn(EquipSlot::Secondary).is_none();
    let unidentified =
        main.and_then(|item| held.known(item)).is_some_and(|known| !known.identified);
    let table = strings.table();
    let spell_catalog = &content.spells;
    let string = |id| table.and_then(|table| table.get(id)).unwrap_or("");
    let mut effects = Vec::new();
    if show_items {
        for (slot, item) in held.in_use(member) {
            let Some((definition, known, ..)) = held.details(item) else { continue };
            if !known.identified {
                continue;
            }
            let armour = if definition.armor_class_bonus < 0
                || (!matches!(
                    slot,
                    EquipSlot::Head
                        | EquipSlot::Torso
                        | EquipSlot::Hands
                        | EquipSlot::Legs
                        | EquipSlot::Feet
                ) && definition.class != EquipClass::Shield)
            {
                definition.armor_class_bonus
            } else {
                0
            };
            let cursed = curses.get(item).is_ok_and(|curse| !curse.released);
            let mut beneficial = definition.hit_bonus > 0 || armour > 0;
            let mut detrimental = definition.hit_bonus < 0 || armour < 0 || cursed;
            for &value in definition.resistance_bonus.values() {
                beneficial |= value > 0;
                detrimental |= value < 0;
                if beneficial && detrimental {
                    break;
                }
            }
            if !(beneficial || detrimental)
                || (effect_filter == EffectFilter::Beneficial && !beneficial)
                || (effect_filter == EffectFilter::Detrimental && !detrimental)
            {
                continue;
            }
            effects.push((Cow::Borrowed(definition.name.as_str()), true));
            if definition.hit_bonus != 0 {
                effects
                    .push((format!("{} {:+}", string(0x8b7), definition.hit_bonus).into(), false));
            }
            if armour != 0 {
                effects.push((format!("{} {:+}", string(0x8df), armour).into(), false));
            }
            for (realm, &bonus) in definition.resistance_bonus.iter() {
                if bonus != 0 {
                    effects.push((
                        format!(
                            "{} {} {:+}%",
                            string(0x30b + realm as usize),
                            string(0x8e0),
                            bonus
                        )
                        .into(),
                        false,
                    ));
                }
            }
            if cursed {
                effects.push((Cow::Borrowed(string(0x8e1)), false));
            }
            effects.push((Cow::Borrowed(""), false));
        }
    } else if effect_filter != EffectFilter::Beneficial {
        if vitals.is_dead() {
            effects.push((condition_heading(string(0x8d1), string(0x390)).into(), true));
            effects.push((Cow::Borrowed(string(0x8d2)), false));
            effects.push((Cow::Borrowed(""), false));
        } else {
            let mut conditions: Vec<_> = ailing.iter().collect();
            conditions.sort_unstable_by_key(|(condition, _)| std::cmp::Reverse(*condition));
            for &(condition, lasting) in &conditions {
                let ordinal = *condition as usize + 1;
                let name_id = match ordinal {
                    16 => 0x38c,
                    17 => 0x388,
                    _ => 0x348 + ordinal * 4,
                };
                let name = string(name_id);
                let fallback;
                let name = if name.is_empty() {
                    fallback = words(condition);
                    &fallback
                } else {
                    name
                };
                effects.push((condition_heading(string(0x8d1), name).into(), true));
                if matches!(lasting, crate::game::characters::Lasting::Indefinite) {
                    effects.push((Cow::Borrowed(string(0x8d2)), false));
                }
                effects.push((Cow::Borrowed(""), false));
            }
        }
    }
    if effect_filter != EffectFilter::Detrimental && !show_items {
        let shared = party.as_ref().into_iter().flat_map(|party| laid.listed(**party));
        for (effect, turns) in laid.listed(screen.member).chain(shared) {
            effects.push((Cow::Borrowed(spell_catalog[effect.spell].name.as_str()), true));
            let turns = turns.unwrap_or(0);
            effects.push((format!("Power {} · {} turns", effect.power, turns).into(), false));
            effects.push((Cow::Borrowed(""), false));
        }
    }
    let maximum = effects.len().max(17) - 17;
    let offset = slider.as_deref().map_or(0, |(_, value, _)| (value.0 as usize).min(maximum));
    if let Some((entity, value, range)) = slider.as_deref() {
        crate::presentation::retail_controls::set_scroll_maximum(
            &mut commands,
            *entity,
            value,
            range,
            maximum as f32,
        );
    }
    let mut best_by_skill = None;
    for (field, mut text) in &mut fields {
        let effect = match *field {
            Field::Effect(index) => effects.get(index + offset),
            _ => None,
        };
        let palette = match *field {
            Field::Effect(_) if effect.is_some_and(|(_, heading)| *heading) => Some(&art.green),
            Field::SkillName(skill) => {
                let active = usable.0.contains(skill);
                let level = skills[skill];
                let best = level > 0
                    && roster.as_ref().is_some_and(|roster| {
                        let best = best_by_skill.get_or_insert_with(|| {
                            let mut best = enum_map::EnumMap::<Skill, u32>::default();
                            for other in profiles.iter_many(roster.iter()).matched() {
                                for (skill, level) in &mut best {
                                    *level = (*level).max(other[skill]);
                                }
                            }
                            best
                        });
                        best[skill] <= level
                    });
                match (best, active) {
                    (true, true) => Some(&art.yellow),
                    (true, false) => Some(&art.beige),
                    (false, false) => Some(&art.gray),
                    (false, true) => None,
                }
            }
            _ => None,
        };
        if text.palette.as_ref() != palette {
            text.palette = palette.cloned();
        }
        let mut number = |value: u32| {
            format_text(&mut text, &mut scratch, format_args!("{value}"));
        };
        match *field {
            Field::String(id) => set_text(&mut text, string(id)),
            Field::InfoString(combat, armour) => {
                set_text(&mut text, (if armour_view { armour } else { combat }).map_or("", string));
            }
            Field::Attribute(attribute) => number(attributes[attribute]),
            Field::Kills => number(tally.kills),
            Field::Deaths => number(tally.deaths),
            Field::Skill(skill) => number(skills[skill]),
            Field::SkillName(skill) => {
                set_text(&mut text, string(crate::content::ui::SKILL_NAMES + skill as usize))
            }
            Field::Bonus => {
                format_text(
                    &mut text,
                    &mut scratch,
                    format_args!(
                        "{} {}",
                        string(
                            crate::content::ui::SKILL_NAMES
                                + calling.profession.row().bonus_skill as usize
                        ),
                        string(0x8c5)
                    ),
                );
            }
            Field::Effect(_) => set_text(&mut text, effect.map_or("", |(value, _)| value.as_ref())),
            Field::HandName(_) | Field::CombatValue(_) if armour_view => set_text(&mut text, ""),
            Field::HandName(left) => set_text(
                &mut text,
                string(match (unarmed, left) {
                    (true, true) => 0x8b5,
                    (true, false) => 0x8b4,
                    (false, true) => 0x8b2,
                    (false, false) => 0x8b3,
                }),
            ),
            Field::CombatValue(index) => {
                if unidentified && index != 8 {
                    set_text(&mut text, "?");
                } else {
                    match index {
                        1 => {
                            let dice = hand.rolls.dice;
                            let min = dice.base + dice.count;
                            let max = dice.base + dice.count * dice.sides;
                            let scale = 100 + hand.damage;
                            format_text(
                                &mut text,
                                &mut scratch,
                                format_args!(
                                    "{}-{}",
                                    ((min * scale + 50) / 100).max(1),
                                    ((max * scale + 50) / 100).max(1)
                                ),
                            );
                        }
                        3 => number(hand.attacks),
                        4 => number(hand.swings.most),
                        5 => {
                            format_text(&mut text, &mut scratch, format_args!("{:+}", hand.to_hit))
                        }
                        7 => {
                            format_text(&mut text, &mut scratch, format_args!("{:+}%", hand.damage))
                        }
                        8 => format_text(
                            &mut text,
                            &mut scratch,
                            format_args!("{}", attacks.0 + hand.initiative),
                        ),
                        _ => set_text(&mut text, ""),
                    }
                }
            }
        }
    }
    for mut picture in &mut info_background {
        let frame = usize::from(armour_view);
        if picture.frame != frame {
            picture.frame = frame;
        }
    }
    Ok(())
}

pub(super) fn layout_skills(
    screen: Single<&InventoryScreen>,
    characters: Query<(
        (&crate::game::characters::Training, &crate::game::actors::Abilities),
        &crate::game::actors::UsableSkills,
        &crate::game::actors::Skills,
    )>,
    mut rows: Query<(&SkillRow, &mut Node, &mut Visibility), (Without<Bar>, Without<CategoryIcon>)>,
    mut bars: Query<(&Bar, &mut PictureCrop), Without<SkillRow>>,
    mut backdrop: Query<&mut Picture, With<ExpertBackdrop>>,
    mut icons: Query<(&CategoryIcon, &mut Visibility), Without<SkillRow>>,
) {
    let ((training, abilities), usable, skills) = characters.get(screen.member).unwrap();
    let (positions, experts) = skill_rows(
        [(352.0, 8.0), (352.0, 204.0), (34.0, 9.0), (34.0, 134.0), (352.0, -132.0)],
        |skill| usable.0.contains(skill) || training.0[skill] > 0 || skills[skill] > 0,
    );
    for (row, mut node, mut visibility) in &mut rows {
        place_skill_row(&mut node, &mut visibility, positions[row.0]);
    }
    for mut picture in &mut backdrop {
        picture.reborrow().map_unchanged(|p| &mut p.frame).set_if_neq(usize::from(experts));
    }
    for (icon, mut visibility) in &mut icons {
        visibility.set_if_neq(visible_if(icon.0 != 4 || experts));
    }
    for (bar, mut crop) in &mut bars {
        let (start, end) = match *bar {
            Bar::Attribute(attribute) => (0.0, abilities.0[attribute].min(125) as f32),
            Bar::SkillBase(skill) => (0.0, training.0[skill].min(skills[skill]) as f32),
            Bar::SkillBonus(skill) => {
                (training.0[skill].min(skills[skill]) as f32, skills[skill] as f32)
            }
        };
        crop.set_if_neq(PictureCrop::horizontal(start, end));
    }
}

pub(super) fn style_info_button(
    info: Single<&StatsInfo>,
    mut buttons: Query<(&mut ControlSkin, &mut Picture), With<InfoToggle>>,
) {
    let base = if info.armour { 10 } else { 15 };
    for (mut skin, mut picture) in &mut buttons {
        skin.set_if_neq(ControlSkin::new(base, base + 2, base + 1, base + 4, base));
        if picture.bounds != Some(base) {
            picture.bounds = Some(base);
        }
    }
}

pub(super) fn style_effect_buttons(
    info: Single<&StatsInfo>,
    mut commands: Commands,
    buttons: Query<(Entity, &EffectButton, Has<Selected>)>,
) {
    for (entity, button, selected) in &buttons {
        let active = match *button {
            EffectButton::Filter(filter) => info.filter == filter,
            EffectButton::Items => info.items,
        };
        crate::presentation::retail_controls::set_selected(&mut commands, entity, active, selected);
    }
}
