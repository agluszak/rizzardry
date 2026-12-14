//! Retail profession and attributes page of character creation.
use super::{Action, Creation, CreatorChoice, NameInput, NicknameInput, Page};
use crate::content::characters::{Attribute, Gender, Profession, Realm, Skill};
use crate::content::ui::SpriteSheet;
use crate::game::actors::{
    Abilities, Armour, Attributes, HitPlaces, Nature, Resistances, UsableSkills,
};
use crate::game::characters::draft::{self, Allotment, Allotted, Picked};
use crate::game::characters::progression::SpellPicks;
use crate::game::characters::{Birth, Calling, Training, Vitals};
use crate::game::magic::SpellPoints;
use crate::presentation::retail_controls::{ControlSkin, FocusHighlight, set_enabled};
use crate::presentation::screen_art::visible_if;
use crate::presentation::screen_art::{BitmapText, Picture, spawn_picture};
use bevy::input_focus::tab_navigation::TabIndex;
use bevy::prelude::*;
use bevy::text::EditableText;
use bevy::ui::InteractionDisabled;
use bevy::ui_widgets::Button;
use enumset::EnumSet;

#[derive(Component)]
pub(super) enum Value {
    String(usize),
    Title(Page),
    Help(Page, usize),
    LimitLabel(Page, usize),
    TotalLabel(usize),
    Wrapped(usize, usize, u16),
    Error(usize),
    Profession,
    Race,
    Gender,
    Attribute(Attribute),
    Allocated(Attribute),
    SkillName(Skill),
    Skill(Skill),
    AllocatedSkill(Skill),
    Remaining,
    Limit(Page),
    Total(Page),
    Summary(usize),
    Health,
    Stamina,
    Capacity,
    Armour,
    SpellPoints,
    SkillTotal,
    Resistance(Realm),
    Trait(usize),
    ProfessionSkill(usize),
}
#[derive(Component)]
pub(super) enum Icon {
    Profession,
    Race,
    Gender,
}

#[derive(Component)]
pub(super) struct StatsAssets {
    font: Handle<SpriteSheet>,
    base_icons: Handle<SpriteSheet>,
    profession_icons: Handle<SpriteSheet>,
    race_icons: Handle<SpriteSheet>,
    gender_icons: Handle<SpriteSheet>,
    blue: Handle<SpriteSheet>,
}

#[derive(Component)]
pub(super) struct StatsControl;
#[derive(Component)]
pub(super) struct ChoiceMenu(CreatorChoice);

pub(super) fn label(
    commands: &mut Commands,
    parent: Entity,
    font: Handle<SpriteSheet>,
    at: Vec2,
    width: f32,
    justify: bevy::text::Justify,
    value: Value,
) {
    commands.spawn((value, BitmapText { font, at, width, justify, ..default() }, ChildOf(parent)));
}
pub(super) fn button(
    commands: &mut Commands,
    parent: Entity,
    sheet: Handle<SpriteSheet>,
    at: Vec2,
    normal: usize,
    action: Action,
) {
    commands.spawn((
        Button,
        TabIndex(0),
        FocusHighlight,
        StatsControl,
        ControlSkin::new(normal, normal + 1, normal + 2, normal + 2, normal + 3),
        Picture { sheet, frame: normal, bounds: Some(normal), at },
        Pickable::default(),
        action,
        ChildOf(parent),
    ));
}

pub(super) fn navigation(
    commands: &mut Commands,
    parent: Entity,
    sheet: Handle<SpriteSheet>,
    reset: Option<Action>,
    back: Option<Page>,
    next: Action,
) {
    button(commands, parent, sheet.clone(), Vec2::new(464., 450.), 4, Action::Cancel);
    for (x, frame, action, inactive) in [
        (508., 20, reset, 23),
        (552., 12, back.map(Action::Page), 15),
        (596., if next == Action::Finish { 16 } else { 8 }, Some(next), 0),
    ] {
        let at = Vec2::new(x, 450.);
        if let Some(action) = action {
            button(commands, parent, sheet.clone(), at, frame, action);
        } else {
            spawn_picture(commands, parent, sheet.clone(), inactive, at);
        }
    }
}

/// The creator's shared retail frame; each retained page owns its own controls.
pub(super) fn frame(commands: &mut Commands, parent: Entity, assets: &AssetServer, page: Page) {
    let pieces: Handle<SpriteSheet> = assets.load("retail://data/char generation/cg_pieces.sti");
    let font: Handle<SpriteSheet> = assets.load("retail://data/fonts/wiz_text_font.sti");
    let heading: Handle<SpriteSheet> = assets.load("retail://data/fonts/opt_detail_font.sti");
    for (frame, x, y) in [(0, 195., 0.), (1, 0., 0.), (2, 10., 12.), (4, 0., 450.)] {
        spawn_picture(commands, parent, pieces.clone(), frame, Vec2::new(x, y));
    }
    use bevy::text::Justify::{Center, Right};
    if page == Page::Identity {
        spawn_picture(commands, parent, pieces.clone(), 3, Vec2::new(5., 165.));
    }
    for y in [354., 388.].into_iter().filter(|_| !matches!(page, Page::Review | Page::Magic)) {
        spawn_picture(commands, parent, pieces.clone(), 5, Vec2::new(143., y));
    }
    label(commands, parent, heading, Vec2::new(195., 14.), 445., Center, Value::Title(page));
    let mut line = |x, y, width, justify, value| {
        label(commands, parent, font.clone(), Vec2::new(x, y), width, justify, value)
    };
    if page != Page::Identity {
        for i in 0..3 {
            line(5., 180. + i as f32 * 14., 188., Center, Value::Summary(i));
        }
    }
    for i in 0..5 {
        line(8., 280. + i as f32 * 11., 180., Center, Value::Help(page, i));
    }
    match page {
        Page::Review => {
            for i in 0..3 {
                line(8., 412. + i as f32 * 11., 180., Center, Value::Error(i));
            }
        }
        Page::Magic => {}
        _ => {
            for i in 0..2 {
                let dy = i as f32 * 11.;
                line(8., 354. + dy, 130., Center, Value::LimitLabel(page, i));
                line(8., 388. + dy, 130., Center, Value::TotalLabel(i));
            }
            line(145., 358., 45., Right, Value::Limit(page));
            line(145., 392., 45., Right, Value::Total(page));
        }
    }
}

const PROFESSION_FRAMES: [usize; 15] = [10, 24, 8, 2, 16, 20, 12, 28, 6, 0, 18, 22, 4, 14, 26];
const RACE_FRAMES: [usize; 11] = [8, 4, 12, 16, 14, 20, 0, 10, 2, 18, 6];

pub(super) fn build(commands: &mut Commands, parent: Entity, assets: &AssetServer) {
    let load = |path: &str| assets.load(crate::content::paths::sheet(path));
    let stats = load("char generation/cg_profession");
    let controls = load("char generation/cg_buttons");
    let bottom = load("char generation/cg_bottombuttons");
    let font = load("fonts/wiz_text_font");
    let heading = load("fonts/opt_detail_font");
    let base_icons = load("char generation/cg_icons_base");
    let profession_icons = load("char generation/cg_icons_profession");
    let race_icons = load("char generation/cg_icons_race");
    let gender_icons = load("char generation/cg_icons_gender");
    commands.entity(parent).insert(StatsAssets {
        font: font.clone(),
        base_icons: base_icons.clone(),
        profession_icons: profession_icons.clone(),
        race_icons: race_icons.clone(),
        gender_icons: gender_icons.clone(),
        blue: load("fonts/paletteblue"),
    });
    frame(commands, parent, assets, Page::Identity);
    spawn_picture(commands, parent, stats.clone(), 0, Vec2::new(195., 43.));
    use bevy::text::Justify::{Center, Left, Right};
    let mut line = |x, y, width, justify, value| {
        label(commands, parent, font.clone(), Vec2::new(x, y), width, justify, value);
    };
    for (id, x, y, width, justify) in [
        (0x96, 424., 57., 195., Center),
        (0x87, 473., 169., 143., Left),
        (0xb1, 221., 215., 202., Center),
        (0xa6, 438., 215., 180., Center),
        (0xa7, 443., 229., 110., Left),
        (0xa9, 443., 243., 110., Left),
        (0xed, 443., 257., 110., Left),
        (0xad, 443., 271., 110., Left),
        (0xaf, 443., 285., 110., Left),
        (0xb3, 438., 331., 180., Center),
        (0xb9, 221., 363., 202., Center),
        (0x87, 487., 420., 125., Left),
    ] {
        line(x, y, width, justify, Value::String(id));
    }
    for (field, x, y, width) in [
        (Value::Remaining, 445., 169., 22.),
        (Value::Health, 559., 229., 39.),
        (Value::Stamina, 559., 243., 39.),
        (Value::SpellPoints, 559., 257., 39.),
        (Value::Armour, 559., 271., 39.),
        (Value::Capacity, 559., 285., 39.),
        (Value::SkillTotal, 454., 420., 22.),
    ] {
        line(x, y, width, Right, field);
    }
    for i in 0..7 {
        line(224., 230. + i as f32 * 14., 195., Left, Value::Trait(i));
    }
    for i in 0..5 {
        line(441., 345. + i as f32 * 14., 170., Left, Value::ProfessionSkill(i));
    }
    for (i, attribute) in EnumSet::<Attribute>::all().iter().enumerate() {
        let y = 70. + 14. * i as f32;
        line(425., y, 120., Left, Value::String(0x274 + i));
        line(546., y, 21., Right, Value::Attribute(attribute));
        line(586., y, 14., Right, Value::Allocated(attribute));
    }
    for (i, attribute) in EnumSet::<Attribute>::all().iter().enumerate() {
        let y = 70. + 14. * i as f32;
        for (x, frame, up) in [(570., 25, false), (604., 30, true)] {
            button(
                commands,
                parent,
                controls.clone(),
                Vec2::new(x, y),
                frame,
                Action::Allocate(Allotment::Attribute(attribute), up),
            );
        }
    }
    for (i, (name, icon, left, right)) in [
        (Value::Profession, Icon::Profession, Action::Profession(-1), Action::Profession(1)),
        (Value::Race, Icon::Race, Action::Race(-1), Action::Race(1)),
        (Value::Gender, Icon::Gender, Action::Gender(-1), Action::Gender(1)),
    ]
    .into_iter()
    .enumerate()
    {
        let y = 57. + 51. * i as f32;
        spawn_picture(commands, parent, stats.clone(), 1, Vec2::new(244., y));
        let e = spawn_picture(
            commands,
            parent,
            base_icons.clone(),
            [2, 0, 4][i],
            Vec2::new(246., y + 2.),
        );
        commands.entity(e).insert(icon);
        label(commands, parent, heading.clone(), Vec2::new(270., y + 5.), 95., Left, name);
        button(commands, parent, controls.clone(), Vec2::new(218., y), 0, left);
        button(commands, parent, controls.clone(), Vec2::new(376., y), 5, right);
        let choice = [CreatorChoice::Profession, CreatorChoice::Race, CreatorChoice::Gender][i];
        commands.spawn((
            Button,
            TabIndex(0),
            crate::presentation::retail_controls::FocusRing,
            StatsControl,
            Action::ToggleChoice(choice),
            super::absolute(Vec2::new(244., y), Vec2::new(126., 24.)),
            Pickable::default(),
            ChildOf(parent),
        ));
    }
    for (i, (file, frame, _)) in crate::presentation::screen_art::REALM_ART.into_iter().enumerate()
    {
        let realm = Realm::try_from(i as u8).unwrap();
        let x = 230. + (i / 2) as f32 * 63.;
        let y = 384. + (i % 2) as f32 * 26.;
        spawn_picture(
            commands,
            parent,
            crate::presentation::screen_art::realm_icon(assets, file),
            frame,
            Vec2::new(x, y),
        );
        label(
            commands,
            parent,
            font.clone(),
            Vec2::new(x + 22., y + 2.),
            33.,
            Center,
            Value::Resistance(realm),
        );
    }
    navigation(
        commands,
        parent,
        bottom,
        Some(Action::ResetAttributes),
        None,
        Action::Page(Page::Skills),
    );
    for (choice, y) in [
        (CreatorChoice::Profession, 57.),
        (CreatorChoice::Race, 108.),
        (CreatorChoice::Gender, 159.),
    ] {
        let menu = commands
            .spawn((
                ChoiceMenu(choice),
                super::absolute(Vec2::new(375., y), Vec2::new(126., 330.)),
                Visibility::Hidden,
                ZIndex(10),
                Pickable::IGNORE,
                ChildOf(parent),
            ))
            .id();
        let entries: Vec<(Action, usize, usize, Handle<SpriteSheet>)> = match choice {
            CreatorChoice::Profession => EnumSet::<Profession>::all()
                .iter()
                .map(|profession| {
                    let index = profession as usize;
                    (
                        Action::ChooseProfession(profession),
                        crate::content::ui::PROFESSION_NAMES + index,
                        PROFESSION_FRAMES[index],
                        profession_icons.clone(),
                    )
                })
                .collect(),
            CreatorChoice::Race => super::PLAYABLE_RACES
                .into_iter()
                .map(|race| {
                    let index = race as usize;
                    (
                        Action::ChooseRace(race),
                        crate::content::ui::RACE_NAMES + index,
                        RACE_FRAMES[index],
                        race_icons.clone(),
                    )
                })
                .collect(),
            CreatorChoice::Gender => [Gender::Male, Gender::Female]
                .into_iter()
                .map(|gender| {
                    (
                        Action::ChooseGender(gender),
                        crate::content::ui::GENDER_NAMES + gender as usize,
                        2 * gender as usize,
                        gender_icons.clone(),
                    )
                })
                .collect(),
        };
        for (index, (action, id, frame, sheet)) in entries.into_iter().enumerate() {
            let row = commands
                .spawn((
                    Button,
                    TabIndex(0),
                    FocusHighlight,
                    StatsControl,
                    action,
                    ControlSkin::new(3, 2, 2, 2, 3),
                    Picture {
                        sheet: stats.clone(),
                        frame: 3,
                        bounds: Some(3),
                        at: Vec2::new(0., index as f32 * 22.),
                    },
                    Pickable::default(),
                    ChildOf(menu),
                ))
                .id();
            spawn_picture(commands, row, sheet, frame, Vec2::new(2., 1.));
            label(commands, row, heading.clone(), Vec2::new(26., 4.), 98., Left, Value::String(id));
        }
    }
}

pub(super) fn refresh(
    session: Single<Ref<Creation>>,
    drafts: Query<(
        Ref<Allotted>,
        (Ref<Birth>, Ref<Calling>),
        (Ref<Abilities>, Ref<Training>, Ref<UsableSkills>),
        (Ref<Attributes>, Ref<Vitals>, Ref<Nature>),
        (Ref<Armour>, Ref<HitPlaces>, Ref<Resistances>, Ref<SpellPoints>),
        (Ref<SpellPicks>, Ref<Picked>),
    )>,
    art: Single<Ref<StatsAssets>>,
    strings: crate::presentation::screen_art::GameStrings,
    content: If<Res<crate::game::data::Catalogs>>,
    sheets: Res<Assets<SpriteSheet>>,
    mut labels: Query<(&Value, &mut BitmapText)>,
    mut icons: Query<(&Icon, &mut Picture)>,
    controls: Query<(Entity, &Action, Has<InteractionDisabled>), With<StatsControl>>,
    mut menus: Query<(&ChoiceMenu, &mut Node, &mut Visibility)>,
    names: Query<Ref<EditableText>, Or<(With<NameInput>, With<NicknameInput>)>>,
    added: Query<(), Or<(Added<Value>, Added<Icon>, Added<StatsControl>, Added<ChoiceMenu>)>>,
    mut commands: Commands,
) {
    let Some(draft) = session.mode.draft() else { return };
    let (allotted, who, sheet, figures, defences, spells) =
        drafts.get(draft).expect("the draft edited is a character");
    let (birth, calling) = who;
    let (abilities, training, usable) = sheet;
    let (attributes, vitals, nature) = figures;
    let (armour, places, resistances, spell_points) = defences;
    let (granted, picked) = spells;
    // The page shows the draft: redraw it only when the draft, the words
    // or the art change, or when the page gains parts.
    let draft_changed = allotted.is_changed()
        || birth.is_changed()
        || calling.is_changed()
        || abilities.is_changed()
        || training.is_changed()
        || usable.is_changed()
        || attributes.is_changed()
        || vitals.is_changed()
        || nature.is_changed()
        || armour.is_changed()
        || places.is_changed()
        || resistances.is_changed()
        || spell_points.is_changed()
        || granted.is_changed()
        || picked.is_changed();
    if !session.is_changed()
        && !draft_changed
        && !art.is_changed()
        && !strings.is_changed()
        && !sheets.is_changed()
        && !content.is_changed()
        && added.is_empty()
        && !names.iter().any(|name| name.is_changed())
    {
        return;
    }
    let (race, gender, profession) = (birth.race, birth.gender, calling.profession);
    let attributes_left = allotted.attributes_left();
    let (picks_left, picks) = super::spell_picks(&calling, &granted, &picked, &content);
    let string = |id| strings.get(id);
    let font = sheets.get(&art.font);
    let wrap = |id, width| {
        font.map(|font| crate::presentation::notices::wrap(font, string(id), width))
            .unwrap_or_default()
    };
    let mut paragraphs = bevy::platform::collections::HashMap::<_, _>::default();
    let mut line = |id, width, i: usize| {
        paragraphs
            .entry((id, width))
            .or_insert_with(|| wrap(id, width))
            .get(i)
            .cloned()
            .unwrap_or_default()
    };
    let errors = font.map_or_else(Vec::new, |font| {
        crate::presentation::notices::wrap(font, &session.message, 180)
    });
    let race_chosen = session.choices.race;
    let profession_chosen = session.choices.profession;
    let complete = race_chosen && profession_chosen;
    let profession_row = profession.row();
    let bonus = session.choices.profession.then(|| {
        format!(
            "{} {}",
            string(crate::content::ui::SKILL_NAMES + profession_row.bonus_skill as usize),
            string(0xb2)
        )
    });
    let traits = (if profession_chosen { profession_row.traits } else { EnumSet::empty() })
        | (if race_chosen { race.row().traits } else { EnumSet::empty() });
    let trait_name = |i| {
        bonus
            .as_deref()
            .into_iter()
            .chain(
                traits
                    .iter()
                    .map(|ability| string(crate::content::ui::ABILITY_NAMES + ability as usize)),
            )
            .nth(i)
            .unwrap_or_default()
    };
    let skill_name = |skill: Skill| string(crate::content::ui::SKILL_NAMES + skill as usize);
    let when = |show: bool, value: &dyn Fn() -> String| {
        if show { value() } else { String::new() }
    };
    for (field, mut label) in &mut labels {
        let value = match *field {
            Value::String(0) => "-".to_owned(),
            Value::String(id) => string(id).to_owned(),
            Value::Title(page) => string(match page {
                Page::Identity => 0xcf,
                Page::Magic => 0xd1,
                Page::Skills => 0xd0,
                Page::Review => 0xd2,
                Page::Party => 0xcf,
            })
            .to_owned(),
            Value::Help(page, i) => line(
                match page {
                    Page::Identity => 0xe5,
                    Page::Magic => 0xea,
                    Page::Skills => 0xe8,
                    _ => 0xe9,
                },
                180,
                i,
            ),
            Value::LimitLabel(page, i) => {
                line(if page == Page::Skills { 0xe3 } else { 0xe2 }, 130, i)
            }
            Value::TotalLabel(i) => line(0xe4, 130, i),
            Value::Error(i) => errors.get(i).cloned().unwrap_or_default(),
            Value::Wrapped(id, i, width) => line(id, u32::from(width), i),
            Value::Profession => string(if session.choices.profession {
                crate::content::ui::PROFESSION_NAMES + profession as usize
            } else {
                0x8f
            })
            .to_owned(),
            Value::Race => string(if session.choices.race {
                crate::content::ui::RACE_NAMES + race as usize
            } else {
                0x90
            })
            .to_owned(),
            Value::Gender => string(if session.choices.gender {
                crate::content::ui::GENDER_NAMES + gender as usize
            } else {
                0x91
            })
            .to_owned(),
            Value::Attribute(a) => when(race_chosen, &|| attributes[a].to_string()),
            Value::Allocated(a) => when(race_chosen, &|| allotted.attributes[a].to_string()),
            Value::SkillName(skill) => skill_name(skill).to_owned(),
            Value::Skill(skill) => training.0[skill].to_string(),
            Value::AllocatedSkill(skill) => allotted.skills[skill].to_string(),
            Value::Remaining => when(complete, &|| attributes_left.to_string()),
            Value::Limit(Page::Skills) => "5".into(),
            Value::Limit(_) => {
                if session.choices.profession && session.choices.race {
                    draft::step(allotted.attribute_points).to_string()
                } else {
                    picks.to_string()
                }
            }
            Value::Total(Page::Magic) => {
                format!("{picks_left}/{picks}")
            }
            Value::Total(Page::Skills) => {
                format!("{}/{}", allotted.skills_left(), allotted.skill_points)
            }
            Value::Total(_) if session.choices.profession && session.choices.race => format!(
                "{}/{}",
                attributes_left,
                attributes_left + allotted.attributes.values().sum::<u32>()
            ),
            Value::Total(_) => "0/0".into(),
            Value::Summary(i) => match i {
                0 => format!(
                    "{} {}",
                    string(crate::content::ui::GENDER_NAMES + gender as usize),
                    string(crate::content::ui::RACE_NAMES + race as usize)
                ),
                1 => string(crate::content::ui::PROFESSION_NAMES + profession as usize).to_owned(),
                _ => format!("{} 1 (Novice)", string(0x6b9)),
            },
            Value::Health => {
                when(race_chosen, &|| if complete { vitals.health.max } else { 0 }.to_string())
            }
            Value::Stamina => when(race_chosen, &|| vitals.stamina.max.to_string()),
            Value::Capacity => when(race_chosen, &|| {
                (crate::game::characters::capacity(&attributes, nature.carry_factor) / 10)
                    .to_string()
            }),
            Value::Armour => when(race_chosen, &|| armour.average(&places).to_string()),
            Value::SpellPoints => when(race_chosen, &|| spell_points.total().1.to_string()),
            Value::SkillTotal => when(profession_chosen, &|| allotted.skill_points.to_string()),
            Value::Resistance(realm) => {
                let amount = if session.choices.race || session.choices.profession {
                    resistances.realms[realm] - 25
                } else {
                    0
                };
                if amount == 0 { "-".into() } else { format!("{amount:+}") }
            }
            Value::Trait(i) => {
                let value = trait_name(i);
                if label.value != value {
                    label.value = value.to_owned();
                }
                continue;
            }
            Value::ProfessionSkill(i) => when(profession_chosen, &|| {
                if i == 0 {
                    Some(profession_row.bonus_skill)
                } else {
                    profession_row.skills.get(i - 1).copied()
                }
                .map(skill_name)
                .unwrap_or_default()
                .to_owned()
            }),
        };
        if label.value != value {
            label.value = value;
        }
        let blue = match *field {
            Value::SkillName(skill) => skill == profession_row.bonus_skill,
            Value::ProfessionSkill(0) => true,
            _ => continue,
        };
        let palette = blue.then(|| art.blue.clone());
        if label.palette != palette {
            label.palette = palette;
        }
    }
    for (icon, mut picture) in &mut icons {
        let (sheet, frame) = match icon {
            Icon::Profession => {
                if session.choices.profession {
                    (&art.profession_icons, PROFESSION_FRAMES[profession as usize])
                } else {
                    (&art.base_icons, 2)
                }
            }
            Icon::Race => {
                if session.choices.race {
                    (&art.race_icons, RACE_FRAMES[race as usize])
                } else {
                    (&art.base_icons, 0)
                }
            }
            Icon::Gender => {
                if session.choices.gender {
                    (&art.gender_icons, if gender == Gender::Male { 0 } else { 2 })
                } else {
                    (&art.base_icons, 4)
                }
            }
        };
        if picture.sheet != *sheet {
            picture.sheet = sheet.clone();
        }
        if picture.frame != frame {
            picture.frame = frame;
        }
    }
    let mut attributes_done = None;
    let mut reset_attributes = None;
    let mut reset_skills = None;
    let mut names_entered = None;
    for (entity, action, disabled) in &controls {
        let enabled = match *action {
            Action::Allocate(what, up) => {
                (!matches!(what, Allotment::Attribute(_)) || session.choices.complete())
                    && what.allowed(up, &allotted, (&abilities, &training, &usable))
            }
            Action::Page(Page::Skills) if session.mode.page() == Page::Magic => picks_left < picks,
            Action::Page(Page::Skills) => {
                session.choices.complete()
                    && *attributes_done.get_or_insert_with(|| allotted.attributes_done(&abilities))
            }
            Action::ResetAttributes => *reset_attributes
                .get_or_insert_with(|| allotted.attributes.values().any(|&put| put > 0)),
            Action::ResetSkills => {
                *reset_skills.get_or_insert_with(|| allotted.skills.values().any(|&put| put > 0))
            }
            Action::Page(Page::Review) => allotted.skills_done((&training, &usable)),
            Action::Finish => *names_entered.get_or_insert_with(|| {
                names
                    .iter()
                    .filter(|name| name.value().chars().any(|c| !c.is_whitespace()))
                    .take(3)
                    .count()
                    == 2
            }),
            Action::ChooseProfession(choice) => {
                let gender = crate::game::characters::creation::default_gender(
                    choice,
                    gender,
                    session.choices.gender,
                );
                draft::budget(race, gender, choice).is_ok()
            }
            Action::ChooseRace(choice) => draft::budget(choice, gender, profession).is_ok(),
            Action::ChooseGender(choice) => draft::budget(race, choice, profession).is_ok(),
            _ => true,
        };
        set_enabled(&mut commands, entity, enabled, disabled);
    }
    for (menu, mut node, mut visibility) in &mut menus {
        let show = session.choices.open == Some(menu.0);
        crate::presentation::screen_art::display_if(&mut node, show);
        visibility.set_if_neq(visible_if(show));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::characters::Identity;
    use crate::game::characters::draft::newborn_bundle;
    use crate::presentation::frontend::{
        CreationMode, CreatorChoices, MadeIn, Making, MenuPage, Screen, Session, activate,
        commit_creation,
    };
    use bevy::app::AppExit;
    use bevy::input_focus::InputFocus;
    use bevy::ui_widgets::Activate;

    #[test]
    fn finish_reads_the_names_entered_for_a_new_character() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_resource::<crate::game::data::Catalogs>()
            .init_resource::<Assets<SpriteSheet>>()
            .init_resource::<InputFocus>()
            .init_resource::<NextState<Session>>()
            .init_resource::<NextState<MenuPage>>()
            .init_resource::<NextState<Screen>>()
            .add_message::<AppExit>()
            .add_systems(Update, refresh)
            .add_systems(PostUpdate, commit_creation)
            .add_observer(activate);
        let world = app.world_mut();
        let draft = world
            .spawn((
                newborn_bundle(""),
                Allotted::default(),
                Birth { race: crate::content::characters::Race::Human, gender: Gender::Male },
                Calling::begun(Profession::Fighter),
                Abilities::default(),
                Training::default(),
                UsableSkills::default(),
                Attributes::default(),
                Nature::default(),
                Armour::default(),
                HitPlaces::default(),
                Resistances::default(),
                Picked::default(),
            ))
            .id();
        world.get_mut::<Identity>(draft).unwrap().portrait = "hummf".into();
        let existing = world.spawn(newborn_bundle("Taken")).id();
        let session = world
            .spawn(Creation {
                mode: CreationMode::Editing { draft, page: Page::Review },
                choices: CreatorChoices { profession: true, race: true, gender: true, open: None },
                party: vec![],
                selected: None,
                message: String::new(),
            })
            .id();
        for member in [existing, draft] {
            world.entity_mut(member).insert(MadeIn(session));
        }
        let candidates = |app: &App| {
            let session = app.world().entity(session);
            session
                .get::<Creation>()
                .unwrap()
                .candidates(session.get::<Making>())
                .collect::<Vec<_>>()
        };
        world.spawn(StatsAssets {
            font: default(),
            base_icons: default(),
            profession_icons: default(),
            race_icons: default(),
            gender_icons: default(),
            blue: default(),
        });
        let name = world.spawn((NameInput, EditableText::default())).id();
        let nickname = world.spawn((NicknameInput, EditableText::default())).id();
        let finish = world.spawn((Action::Finish, StatsControl)).id();
        app.update();
        assert!(app.world().get::<InteractionDisabled>(finish).is_some());
        for (entity, value) in [(name, "Test Fighter"), (nickname, "Taken")] {
            app.world_mut().get_mut::<EditableText>(entity).unwrap().editor_mut().set_text(value);
        }
        app.update();
        assert!(app.world().get::<InteractionDisabled>(finish).is_none());
        assert!(app.world().get::<Identity>(draft).unwrap().name.is_empty());
        app.world_mut().trigger(Activate { entity: finish });
        app.update();
        assert_eq!(candidates(&app), [existing]);
        assert_eq!(
            app.world().get::<Creation>(session).unwrap().message,
            "A character with that nickname already exists."
        );
        app.world_mut().get_mut::<EditableText>(nickname).unwrap().editor_mut().set_text("Tester");
        app.update();
        app.world_mut().trigger(Activate { entity: finish });
        app.update();
        assert_eq!(candidates(&app), [existing, draft]);
        let identity = app.world().get::<Identity>(draft).unwrap();
        assert_eq!((&*identity.full_name, &*identity.name), ("Test Fighter", "Tester"));
    }
}
