//! Retail's "Proceed to <level>?" question before a level change, in native
//! Bevy UI with the retail message box buttons and text font.

use bevy::input_focus::{InputFocus, tab_navigation::TabGroup};
use bevy::prelude::*;
use bevy_enhanced_input::prelude::*;

use super::retail_controls::RestoreFocus;
use crate::content::levels::LevelInfo;
use crate::content::ui::SpriteSheet;
use crate::game::world::level::{TravelAnswer, TravelQuestion};
use crate::presentation::screen_art::{BitmapText, centred};

/// "Proceed to" in the game string table.
const PROCEED_TO: usize = 0x799;
const PANEL: Vec2 = Vec2::new(320.0, 110.0);

#[derive(Component, Clone, Default)]
pub struct DialogButton(bool);

/// The travel question on screen, with its keys: Enter accepts and Escape
/// declines, like its buttons. They come before every other screen's keys,
/// which do not see them while it is up.
#[derive(Component, Clone)]
#[relationship(relationship_target = QuestionView)]
pub struct QuestionDialog(pub Entity);

#[derive(Component)]
#[relationship_target(relationship = QuestionDialog, linked_spawn)]
pub struct QuestionView(Entity);

#[derive(InputAction)]
#[action_output(bool)]
struct Accept;

#[derive(InputAction)]
#[action_output(bool)]
struct Decline;

pub fn open_travel_question(
    add: On<Add<TravelQuestion>>,
    mut commands: Commands,
    questions: Query<&TravelQuestion>,
    assets: Res<AssetServer>,
    strings: crate::presentation::screen_art::GameStrings,
    focus: Res<InputFocus>,
) -> Result {
    let question_id = add.entity;
    let dialog = QuestionDialog(question_id);
    let view = commands
        .spawn_scene(bsn! {
        @centred()
        dialog TabGroup::modal() bevy::ui_widgets::ModalDialog
        ContextPriority::<QuestionDialog>::new(1)
        Actions<QuestionDialog> [
            Action::<Accept>::new()
            ActionSettings { consume_input: true }
            Bindings [ Binding(KeyCode::Enter) ]
            --
            Action::<Decline>::new()
            ActionSettings { consume_input: true }
            Bindings [ Binding(KeyCode::Escape) ]
        ]
        on(accept_key)
        on(decline_key)
        })
        .insert(RestoreFocus(focus.get()))
        .id();
    let question = questions.get(question_id)?;
    let level = LevelInfo::for_entrance(&question.entrance)
        .and_then(LevelInfo::name_string)
        .map(|name| strings.get(name))
        .filter(|name| !name.is_empty())
        .unwrap_or(&question.entrance);
    let proceed = strings.get(PROCEED_TO);
    let text =
        format!("{} {}?", if proceed.is_empty() { "Proceed to" } else { proceed }, level.trim());
    let label_font = assets.load::<SpriteSheet>("retail://data/fonts/wiz_text_font.sti");
    let buttons: Vec<_> = [("ok.sti", true), ("cancel.sti", false)]
        .into_iter().map(|(path, accept)| {
            let sheet = assets.load::<SpriteSheet>(format!("retail://data/message box/{path}"));
            bsn! {
                @crate::presentation::retail_controls::image_button(sheet, Vec2::ZERO, crate::presentation::retail_controls::ControlSkin::new(0, 1, 1, 1, 0))
                Node { position_type: PositionType::Relative } DialogButton(accept)
                on(press)
            }
        }).collect();
    commands.entity(view).queue_spawn_related_scenes::<Children>(bsn! {
            Node {
                width: px(PANEL.x),
                height: px(PANEL.y),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::SpaceEvenly,
                align_items: AlignItems::Center,
                border: UiRect::all(px(1)),
            }
            BackgroundColor(Color::srgba(0.05, 0.04, 0.03, 0.92))
            BorderColor::all(Color::srgb(0.55, 0.45, 0.3))
            Children [
                template(move |_| Ok(BitmapText { font: label_font.clone(), value: text.clone(), ..default() }))
                Node { position_type: PositionType::Relative }
                --
                Node { column_gap: px(24) }
                Children [ {buttons} ]
            ]
    });
    Ok(())
}

fn accept_key(
    event: On<Start<Accept>>,
    dialogs: Query<&QuestionDialog>,
    buttons: Query<(), With<DialogButton>>,
    focus: Option<Res<InputFocus>>,
    mut answers: MessageWriter<TravelAnswer>,
) {
    if !focus.as_ref().and_then(|f| f.get()).is_some_and(|e| buttons.contains(e))
        && let Ok(&QuestionDialog(question)) = dialogs.get(event.context)
    {
        answers.write(TravelAnswer { question, accept: true });
    }
}

fn decline_key(
    event: On<Start<Decline>>,
    dialogs: Query<&QuestionDialog>,
    mut answers: MessageWriter<TravelAnswer>,
) {
    if let Ok(&QuestionDialog(question)) = dialogs.get(event.context) {
        answers.write(TravelAnswer { question, accept: false });
    }
}

fn press(
    event: On<bevy::ui_widgets::Activate>,
    buttons: Query<&DialogButton>,
    parents: Query<&ChildOf>,
    dialogs: Query<&QuestionDialog>,
    mut answers: MessageWriter<TravelAnswer>,
) {
    let Ok(button) = buttons.get(event.entity) else { return };
    if let Some(question) =
        parents.iter_ancestors(event.entity).find_map(|entity| dialogs.get(entity).ok())
    {
        answers.write(TravelAnswer { question: question.0, accept: button.0 });
    }
}

pub fn focus_ready_question(
    buttons: Query<(Entity, &DialogButton), Added<DialogButton>>,
    mut focus: Option<ResMut<InputFocus>>,
) {
    if let Some(focus) = focus.as_mut() {
        for (entity, button) in &buttons {
            if button.0 {
                focus.set(entity, bevy::input_focus::FocusCause::Navigated);
            }
        }
    }
}
