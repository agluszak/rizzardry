//! Retail character-creation skills page.
use super::{Action, Creation, Page, absolute, creator_stats};
use crate::content::characters::Skill;
use crate::content::ui::SpriteSheet;
use crate::presentation::screen_art::spawn_picture;
use crate::presentation::screen_art::{place_skill_row, skill_rows};
use bevy::prelude::*;
use enumset::EnumSet;

#[derive(Component)]
pub(super) struct SkillRow(Skill);

pub(super) fn build(commands: &mut Commands, root: Entity, assets: &AssetServer) {
    creator_stats::frame(commands, root, assets, Page::Skills);
    let load = |path: &str| assets.load(crate::content::paths::sheet(path));
    let background: Handle<SpriteSheet> = load("char generation/cg_skills");
    let buttons: Handle<SpriteSheet> = load("char generation/cg_buttons");
    let bottom: Handle<SpriteSheet> = load("char generation/cg_bottombuttons");
    let font: Handle<SpriteSheet> = load("fonts/wiz_text_font");
    let icons: Handle<SpriteSheet> = load("review/reviewskillsicons");
    spawn_picture(commands, root, background.clone(), 0, Vec2::new(195., 43.));
    // No expert skills can be reached by the currently modelled creation rules.
    spawn_picture(commands, root, background.clone(), 1, Vec2::new(195., 323.));
    for (frame, x, y) in [(2, 422., 50.), (3, 422., 245.), (0, 207., 50.), (1, 207., 175.)] {
        spawn_picture(commands, root, icons.clone(), frame, Vec2::new(x, y));
    }
    use bevy::text::Justify::{Left, Right};
    for skill in EnumSet::<Skill>::all().iter().take(34) {
        let row = commands
            .spawn((
                SkillRow(skill),
                absolute(Vec2::ZERO, Vec2::new(186., 14.)),
                Visibility::Hidden,
                Pickable::IGNORE,
                ChildOf(root),
            ))
            .id();
        spawn_picture(commands, row, background.clone(), 2, Vec2::ZERO);
        for (x, width, align, value) in [
            (5., 104., Left, creator_stats::Value::SkillName(skill)),
            (109., 23., Right, creator_stats::Value::Skill(skill)),
            (151., 15., Right, creator_stats::Value::AllocatedSkill(skill)),
        ] {
            creator_stats::label(
                commands,
                row,
                font.clone(),
                Vec2::new(x, 1.),
                width,
                align,
                value,
            );
        }
        for (x, frame, up) in [(136., 25, false), (170., 30, true)] {
            creator_stats::button(
                commands,
                row,
                buttons.clone(),
                Vec2::new(x, 1.),
                frame,
                Action::Allocate(crate::game::characters::draft::Allotment::Skill(skill), up),
            );
        }
    }
    creator_stats::navigation(
        commands,
        root,
        bottom,
        Some(Action::ResetSkills),
        Some(Page::Identity),
        Action::Page(Page::Review),
    );
}

pub(super) fn refresh(
    session: Single<Ref<Creation>>,
    drafts: Query<(Ref<crate::game::characters::Training>, Ref<crate::game::actors::UsableSkills>)>,
    mut rows: Query<(&SkillRow, &mut Node, &mut Visibility)>,
    added: Query<(), Added<SkillRow>>,
) {
    let Some(draft) = session.mode.draft() else { return };
    let (training, usable) = drafts.get(draft).expect("the draft edited is a character");
    if !session.is_changed() && !training.is_changed() && !usable.is_changed() && added.is_empty() {
        return;
    }
    let (positions, _) =
        skill_rows([(444., 53.), (444., 248.), (229., 53.), (229., 178.), (444., 331.)], |skill| {
            usable.0.contains(skill) || training.0[skill] > 0
        });
    for (row, mut node, mut visibility) in &mut rows {
        place_skill_row(&mut node, &mut visibility, positions[row.0]);
    }
}
