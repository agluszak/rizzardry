//! Speech pacing lives on the session's line entity, independently of its UI.
use crate::game::npcs::conversation::{ConversationSpeech, Spoken};
use bevy::audio::{AudioSink, AudioSinkPlayback};
use bevy::prelude::*;

pub(super) fn plugin(app: &mut App) {
    app.add_observer(play_line).add_systems(Update, advance_lines);
}

/// A text-only line uses its reading time. While audio plays this holds
/// the post-audio pause instead.
#[derive(Component)]
struct LinePace(f32);

fn play_line(
    event: On<Add<ConversationSpeech>>,
    mut commands: Commands,
    lines: Query<&ConversationSpeech>,
    assets: Res<AssetServer>,
) -> Result {
    let e = event.entity;
    let line = lines.get(e)?;
    commands.entity(e).insert(LinePace(line.text.encode_utf16().count() as f32 * 0.06 + 2.0));
    if let Some(voice) = &line.voice {
        commands.entity(e).insert((
            bevy::audio::AudioPlayer::new(
                assets.load(crate::presentation::voice::voice_path(voice)),
            ),
            bevy::audio::PlaybackSettings::ONCE,
        ));
    }
    // Retail `SpeakNpcSubquote`: the alert chime, while the line waits
    // out its text, not the sound.
    if line.alert {
        commands.spawn((
            bevy::audio::AudioPlayer::new(
                assets.load("retail://data/sound/npcs/dialogue alert.wav"),
            ),
            bevy::audio::PlaybackSettings::DESPAWN,
        ));
    }
    Ok(())
}
fn advance_lines(
    time: Res<Time<Real>>,
    mut lines: Query<(Entity, &mut LinePace, Option<Ref<AudioSink>>)>,
    mut commands: Commands,
) {
    for (speech, mut pace, sink) in &mut lines {
        if sink.as_ref().is_some_and(|sink| !sink.empty()) {
            pace.0 = 0.7;
            continue;
        }
        // A clip whose sink has just appeared can already be empty.
        if sink.is_some_and(|sink| sink.is_added()) {
            pace.0 = 0.7;
        }
        pace.0 -= time.delta_secs();
        if pace.0 <= 0.0 {
            commands.trigger(Spoken { speech });
        }
    }
}
