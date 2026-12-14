//! Native text editing with imported retail glyphs. Bevy owns text, caret,
//! selection, pointer hit-testing, clipboard and IME.
use super::*;
use bevy::input::keyboard::Key;
use bevy::input_focus::{FocusCause, FocusedInput, InputFocus};
use bevy::text::{EditableText, EditableTextFilter, TextCursorStyle};
use bevy::ui_widgets::TextInput;

#[derive(Component)]
pub(crate) struct NoteInput;
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FinishNote {
    Accept,
    Cancel,
}

pub(crate) fn sync_note_input(
    mut commands: Commands,
    map: Option<Single<&Automap>>,
    viewport: Query<Entity, With<MapViewport>>,
    notes: Query<&MapNotes>,
    editors: Query<Entity, With<NoteInput>>,
    assets: Res<AssetServer>,
    mut focus: ResMut<InputFocus>,
) {
    let Some((map, draft)) = map.as_deref().and_then(|map| Some((map, map.editing.as_ref()?)))
    else {
        for entity in &editors {
            commands.entity(entity).despawn();
        }
        return;
    };
    if !editors.is_empty() {
        return;
    }
    let Ok(parent) = viewport.single() else { return };
    let text = draft
        .original()
        .and_then(|i| notes.get(map.level).ok()?.notes.get(i))
        .map_or("", |n| n.text.as_str());
    let entity = commands
        .spawn((
            NoteInput,
            TextInput,
            TextLayout::no_wrap(),
            TabIndex(0),
            EditableText {
                max_characters: Some(crate::game::automap::MAX_NOTE_LENGTH),
                allow_newlines: false,
                ..EditableText::new(text)
            },
            EditableTextFilter::new(|c| crate::content::ui::glyph_index(c).is_some()),
            TextFont {
                font: assets.load("retail://data/fonts/wiz_text_font.sti#font").into(),
                font_size: 11.0.into(),
                ..default()
            },
            TextColor(Color::WHITE),
            TextCursorStyle {
                color: EDIT_BOX,
                selection_color: Color::srgba(0.8, 0.5, 0.1, 0.5),
                ..default()
            },
            Node { position_type: PositionType::Absolute, border: UiRect::all(px(1)), ..default() },
            BorderColor::all(EDIT_BOX),
            Pickable::default(),
            ChildOf(parent),
        ))
        .observe(finish)
        .id();
    focus.set(entity, FocusCause::Navigated);
}

fn finish(
    mut event: On<FocusedInput<KeyboardInput>>,
    inputs: Query<&EditableText, With<NoteInput>>,
    mut commands: Commands,
) -> Result {
    let input = inputs.get(event.original_event_target())?;
    if !event.input.state.is_pressed() || input.is_composing() {
        return Ok(());
    }
    if !matches!(event.input.logical_key, Key::Enter | Key::Escape) {
        return Ok(());
    }
    event.propagate(false);
    let outcome =
        if event.input.logical_key == Key::Enter { FinishNote::Accept } else { FinishNote::Cancel };
    commands.entity(event.original_event_target()).insert((outcome, InteractionDisabled));
    Ok(())
}

pub(super) fn cancel_from_controls(
    mut event: On<FocusedInput<KeyboardInput>>,
    inputs: Query<Entity, With<NoteInput>>,
    mut commands: Commands,
) {
    if event.input.state.is_pressed()
        && event.input.logical_key == Key::Escape
        && !inputs.is_empty()
    {
        event.propagate(false);
        for entity in &inputs {
            commands.entity(entity).insert((FinishNote::Cancel, InteractionDisabled));
        }
    }
}

/// The editor owns the text until then: the draft keeps the text it started
/// with. Native edits (including same-frame text/IME and asynchronous paste)
/// settle before Enter commits. Cancellation also waits until after input dispatch,
/// so the same raw Escape cannot re-enable and close the underlying map.
/// A cancelled or replaced editor cannot commit later.
pub(crate) fn finish_note_input(
    inputs: Query<(Entity, &EditableText, &FinishNote)>,
    mut map: Single<&mut Automap>,
    mut commands: Commands,
) {
    for (entity, input, outcome) in &inputs {
        if *outcome == FinishNote::Accept
            && (!input.pending_edits.is_empty() || input.pending_paste.is_some())
        {
            continue;
        }
        if let Some(draft) = map.editing.take()
            && *outcome == FinishNote::Accept
        {
            let text = input.value().to_string();
            let edit = match draft {
                NoteDraft::Existing(index) => Edit::Retype { index, text },
                NoteDraft::New(position) => {
                    Edit::Pin(crate::game::automap::MapNote { position, layer: map.layer, text })
                }
            };
            commands.trigger(CommitNote { level: map.level, edit });
        }
        commands.entity(entity).despawn();
    }
}

pub(crate) fn draw_note_input(
    map: Single<&Automap>,
    art: Res<AutomapArt>,
    sheets: Res<Assets<SpriteSheet>>,
    notes: Query<&MapNotes>,
    mut inputs: Query<(&EditableText, &mut Node), With<NoteInput>>,
) {
    let Some(font) = sheets.get(&art.font) else { return };
    let Some(at) =
        notes.get(map.level).ok().and_then(|notes| map.editing.as_ref()?.position(notes))
    else {
        return;
    };
    for (input, mut node) in &mut inputs {
        let height = font
            .frames
            .first()
            .map_or(11., |f| (i32::from(f.offset[1]) + f.height as i32).max(1) as f32);
        let size =
            Vec2::new(font.text_width(input.editor.raw_text()).max(20) as f32 + 2., height + 2.);
        let at = map.project(at) + Vec2::new(MARKER / 2. + 1., -size.y / 2.);
        node.set_if_neq(Node { border: UiRect::all(px(1)), ..absolute(at, size) });
    }
}
