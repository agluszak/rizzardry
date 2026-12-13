//! Confirm consequential choices in the character creator.
use super::{Creation, Identity, Making, Page, Session};
use crate::content::ui::SpriteSheet;
use crate::presentation::retail_controls::ControlSkin;
use crate::presentation::screen_art::{BitmapText, Picture, spawn_dialog_frame};
use bevy::input_focus::{
    FocusCause, InputFocus,
    tab_navigation::{TabGroup, TabIndex},
};
use bevy::prelude::*;
use bevy::ui_widgets::{Activate, Button, ModalDialog};
use bevy_enhanced_input::prelude::*;

enum Purpose {
    Delete(Entity),
    KeepSpells,
}

#[derive(Component)]
pub(super) struct ConfirmDialog {
    purpose: Purpose,
}
#[derive(Component)]
pub(super) struct ConfirmationButton(bool);

impl ConfirmationButton {
    fn frame(&self) -> usize {
        if self.0 { 0 } else { 4 }
    }
}
/// The dialog's panel, with the font of its question.
#[derive(Component)]
pub(super) struct Panel(Handle<SpriteSheet>);
/// On a panel whose question has been laid out.
#[derive(Component)]
pub(super) struct Measured;
#[derive(Event)]
pub(super) struct Answer {
    dialog: Entity,
    accepted: bool,
}
#[derive(InputAction)]
#[action_output(bool)]
struct Accept;
#[derive(InputAction)]
#[action_output(bool)]
struct Cancel;

pub(super) fn open(
    commands: &mut Commands,
    assets: &AssetServer,
    candidate: Entity,
    focus: &mut InputFocus,
) {
    open_dialog(commands, assets, Purpose::Delete(candidate), focus);
}

pub(super) fn confirm_remaining_spells(
    commands: &mut Commands,
    assets: &AssetServer,
    focus: &mut InputFocus,
) {
    open_dialog(commands, assets, Purpose::KeepSpells, focus);
}

fn open_dialog(
    commands: &mut Commands,
    assets: &AssetServer,
    purpose: Purpose,
    focus: &mut InputFocus,
) {
    let restore = crate::presentation::retail_controls::RestoreFocus(focus.get());
    let dialog = commands.spawn_scene(bsn! {
        Node { width: percent(100), height: percent(100), justify_content: JustifyContent::Center, align_items: AlignItems::Center }
        GlobalZIndex(100)
        Pickable::default()
        TabGroup::modal()
        ModalDialog
        ContextPriority::<ConfirmDialog>::new(10)
        ContextActivity::<ConfirmDialog>::INACTIVE
        Actions<ConfirmDialog> [
            Action::<Accept>::new() ActionSettings { consume_input: true, require_reset: true } Bindings [ Binding(KeyCode::Enter) ]
            -- Action::<Cancel>::new() ActionSettings { consume_input: true, require_reset: true } Bindings [ Binding(KeyCode::Escape) ]
        ]
        on(|event: On<Start<Accept>>, mut commands: Commands| { commands.trigger(Answer { dialog: event.context, accepted: true }); })
        on(|event: On<Start<Cancel>>, mut commands: Commands| { commands.trigger(Answer { dialog: event.context, accepted: false }); })
    }).insert((ConfirmDialog { purpose }, restore, DespawnOnExit(Session::Creation))).id();
    let panel = commands
        .spawn((
            Panel(assets.load("retail://data/fonts/wiz_text_font.sti")),
            Node { width: px(210), height: px(100), overflow: Overflow::clip(), ..default() },
            Pickable::IGNORE,
            ChildOf(dialog),
        ))
        .id();
    spawn_dialog_frame(commands, assets, panel, true);
    let sheet: Handle<SpriteSheet> = assets.load("retail://data/dialogs/dialogconfirmation.sti");
    for (x, accepted) in [(68., true), (117., false)] {
        let control = ConfirmationButton(accepted);
        let frame = control.frame();
        let button = commands
            .spawn((
                Button,
                TabIndex(0),
                control,
                ControlSkin::new(frame, frame + 1, frame + 2, frame + 2, frame + 3),
                Picture { sheet: sheet.clone(), frame, at: Vec2::new(x, 61.), bounds: Some(frame) },
                Pickable::default(),
                ChildOf(panel),
            ))
            .observe(press)
            .id();
        if accepted {
            focus.set(button, FocusCause::Navigated);
        }
    }
}

fn press(
    event: On<Activate>,
    buttons: Query<&ConfirmationButton>,
    parents: Query<&ChildOf>,
    dialogs: Query<(), With<ConfirmDialog>>,
    mut commands: Commands,
) {
    let Ok(button) = buttons.get(event.entity) else { return };
    if let Some(dialog) = parents.iter_ancestors(event.entity).find(|&e| dialogs.contains(e)) {
        commands.trigger(Answer { dialog, accepted: button.0 });
    }
}

pub(super) fn resolve(
    answer: On<Answer>,
    dialogs: Query<(&ConfirmDialog, &ContextActivity<ConfirmDialog>)>,
    mut sessions: Query<(&mut Creation, Option<&Making>)>,
    mut commands: Commands,
) -> Result {
    let (dialog, active) = dialogs.get(answer.dialog)?;
    if !**active {
        return Ok(());
    }
    if answer.accepted
        && let Ok((mut session, making)) = sessions.single_mut()
    {
        match &dialog.purpose {
            Purpose::Delete(candidate) => {
                let mut candidates = session.candidates(making);
                let mut next = None;
                for id in &mut candidates {
                    if id == *candidate {
                        let next = next.or_else(|| candidates.next());
                        session.party.retain(|id| id != candidate);
                        session.selected = next;
                        commands.entity(*candidate).despawn();
                        break;
                    }
                    next = Some(id);
                }
            }
            Purpose::KeepSpells => {
                // Asked only when some picks were spent and some are kept.
                if session.mode.page() == Page::Magic {
                    session.mode.set_page(Page::Skills);
                }
            }
        }
    }
    commands.entity(answer.dialog).despawn();
    Ok(())
}

/// Word the question once its font and strings are there, each line centred
/// on its own, and size the panel around it.
pub(super) fn show_text(
    mut commands: Commands,
    game_strings: crate::presentation::screen_art::GameStrings,
    sheets: Res<Assets<SpriteSheet>>,
    dialogs: Query<&ConfirmDialog>,
    identities: Query<&Identity>,
    mut panels: Query<
        (Entity, &Panel, &ChildOf, &mut Node),
        (Without<Measured>, Without<ConfirmationButton>),
    >,
    mut buttons: Query<(&ConfirmationButton, &ChildOf, &mut Picture), Without<Panel>>,
) {
    for (entity, Panel(font), dialog, mut node) in &mut panels {
        let (Some(table), Some(sheet)) = (game_strings.table(), sheets.get(font)) else { continue };
        let message = match &dialogs.get(dialog.parent()).unwrap().purpose {
            Purpose::Delete(candidate) => format!(
                "{} {} {}?",
                table.get(0x6d4).unwrap_or("Erase"),
                identities.get(*candidate).map_or("", |identity| identity.name.as_str()),
                table.get(0x6d5).unwrap_or("Permanently")
            ),
            Purpose::KeepSpells => table
                .get(0xc4)
                .unwrap_or("You still have some spell picks. Save them and proceed?")
                .to_owned(),
        };
        let lines = crate::presentation::notices::wrap(sheet, &message, 220);
        let width = lines.iter().map(|line| sheet.text_width(line)).max().unwrap_or(0) as f32;
        let width = (width * 1.25).max(170.).floor();
        let line_height = sheet.line_height();
        let text_height = line_height * lines.len() as f32;
        let height = (text_height + 63.).max(text_height * 7.);
        let top = ((height - 33. - text_height) / 2.).floor();
        for (line, value) in lines.into_iter().enumerate() {
            let at = Vec2::new(0., top + line as f32 * line_height);
            let text = BitmapText { value, ..BitmapText::centred(font.clone(), at, width) };
            commands.spawn((text, ChildOf(entity)));
        }
        node.width = px(width);
        node.height = px(height);
        for (button, panel, mut picture) in &mut buttons {
            if panel.parent() == entity {
                let left = if button.0 {
                    ((width - 75.) / 2.).floor()
                } else {
                    ((width + 25.) / 2.).floor()
                };
                picture.at = Vec2::new(left, height - 24. - 15.);
            }
        }
        commands.entity(entity).insert(Measured);
    }
}
