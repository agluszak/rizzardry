//! The radar (retail `MGSRadarMap.cpp`): a disc and view cone 91 pixels
//! square from (30, 359), the blips of monsters and lying items, and the
//! compass rim on top, turned with the party. Clicking it opens the
//! automap.

use crate::game::world::obstacles::WorldObstacles;
use bevy::prelude::*;
use bevy::ui_widgets::Activate;

use super::{MainScreenArt, layer};
use crate::presentation::party_view::PartyCamera;
use crate::presentation::screen::OpenWorldView;
use crate::presentation::screen_art::{absolute, picture};

pub fn panel(art: &MainScreenArt) -> impl SceneList {
    let at = Vec2::new(30.0, 359.0);
    let disc = picture(art.radar_disc.clone(), 0, at);
    let cone = picture(art.view_cone.clone(), 0, at);
    let rim = picture(art.radar_rim.clone(), 0, at);
    // Left-clicking the radar opens the automap (retail region 0x62, a
    // circle of radius 46 about (75, 402)).
    let disc_area = Node {
        border_radius: BorderRadius::all(Val::Px(46.0)),
        ..absolute(Vec2::new(29.0, 356.0), Vec2::splat(92.0))
    };
    bsn_list! {
        @{disc}
        -- @{cone}
        -- @layer() RadarBlips
        -- @{rim} RadarRim UiTransform
        -- disc_area bevy::ui_widgets::Button bevy::input_focus::tab_navigation::TabIndex(0) crate::presentation::retail_controls::FocusRing
        on(|_: On<Activate>, mut open: MessageWriter<OpenWorldView>| {
                open.write(OpenWorldView::Automap);
            })
    }
}

/// The radar's compass rim, turned with the party.
#[derive(Component, Clone, Default)]
pub struct RadarRim;

/// Holds the radar's blips.
#[derive(Component, Clone, Default)]
pub struct RadarBlips;

/// The UI hierarchy owns placement; the target relationship owns validity.
/// Despawning either the screen or the target removes its blip automatically.
#[derive(Component)]
#[relationship(relationship_target = RadarView)]
pub(super) struct RadarBlip(Entity);

#[derive(Component)]
#[relationship_target(relationship = RadarBlip, linked_spawn)]
pub(super) struct RadarView(Entity);

/// Retail's blip colours: the hue is the blip's class, and its height
/// changes all channels' brightness by the same factor.
fn blip_colour(stance: Option<crate::game::world::hostility::Stance>, height: f32) -> Color {
    use crate::game::world::hostility::Stance;
    let [r, g, b] = match stance {
        Some(Stance::Neutral) => [1., 1., 0.],
        Some(Stance::Hostile) => [1., 0., 0.],
        Some(Stance::Friendly) => [0., 1., 0.],
        None => [1., 1., 1.],
    };
    let brightness = if height.abs() < 3.0 {
        0.7
    } else if height > 0.0 {
        1.0
    } else {
        0.5
    };
    Color::srgb(r * brightness, g * brightness, b * brightness)
}

/// Pixels from the radar's centre to the party's radius.
const PARTY_EDGE: f32 = 2.0;
/// Pixels from the radar's centre to its rim, at extreme range.
const RIM: f32 = 38.0;

/// Where a blip `delta` away from the party goes on the radar, for a party
/// facing `yaw` (retail `PlaceRadarBlip`, zoomed out: 2 pixels at the
/// party's radius, growing to the 38-pixel rim at extreme range). Inside
/// the party's radius monsters sit on its edge and items (`spread`) are
/// spread across it.
fn blip_position(delta: Vec3, yaw: f32, spread: bool) -> Vec2 {
    let inner = 1.0;
    let outer = 50.0 + inner;
    // Right and forward: in the party's frame forward is -Z.
    let local = Quat::from_rotation_y(-yaw) * delta;
    let flat = Vec2::new(local.x, -local.z);
    let distance = flat.length();
    let pixels = if distance <= inner {
        if spread { PARTY_EDGE * distance / inner } else { PARTY_EDGE }
    } else {
        (PARTY_EDGE + (distance - inner) * (RIM - PARTY_EDGE) / (outer - inner)).min(RIM)
    };
    let unit = flat.normalize_or_zero();
    Vec2::new(75.0 + unit.x * pixels, 404.0 - unit.y * pixels)
}

/// What the radar knows of lying items (retail's `RADAR_SEEN` flag, cleared
/// whenever a level is entered, and `LightRadarBlip`'s 10-second glow for
/// a find).
#[derive(Component, Default)]
pub struct RadarItem {
    seen: bool,
    glow: Option<Timer>,
}

const ITEM_GLOW_SECONDS: f32 = 10.0;

/// Presentation memory belongs to the item and survives rebuilding the HUD,
/// but disappears with the item or level. It is never part of a save record.
pub fn track_radar_items(
    time: Res<Time>,
    mut items: Query<&mut RadarItem, With<crate::game::items::Lying>>,
    mut news: MessageReader<crate::game::world::search::SearchNews>,
) {
    for mut known in &mut items {
        if known.glow.is_none() {
            continue;
        }
        if known.glow.as_mut().is_some_and(|glow| glow.tick(time.delta()).is_finished()) {
            known.glow = None;
        }
    }
    for notice in news.read() {
        let crate::game::world::search::SearchNews::Spotted { target, .. } = notice else {
            continue;
        };
        let Ok(mut known) = items.get_mut(*target) else { continue };
        known.glow = Some(Timer::from_seconds(ITEM_GLOW_SECONDS, TimerMode::Once));
    }
}

/// Turn the compass rim with the party, and mark the monsters within the
/// far clip by how each stands now: hostile red, friendly green, neutral
/// yellow, brighter above and dimmer below;
/// and the items once seen, grey to white.
pub fn update_radar(
    mut commands: Commands,
    party: Single<(
        &avian3d::prelude::Position,
        &crate::game::party::body::PartyBody,
        Entity,
        Option<&crate::game::party::roster::PartyRoster>,
    )>,
    laid: crate::game::actors::Laid,
    camera: Option<Single<(&Projection, &GlobalTransform), With<PartyCamera>>>,
    mut rims: Query<&mut UiTransform, With<RadarRim>>,
    layer: Single<Entity, With<RadarBlips>>,
    members: Query<
        (
            &crate::game::actors::Traits,
            &crate::game::characters::Conditions,
            &crate::game::actors::Attributes,
            &crate::game::actors::Skills,
        ),
        With<crate::game::actors::CanFight>,
    >,
    monsters: Query<(
        Entity,
        (&crate::game::world::population::Monster, &crate::game::characters::Vitals),
        &crate::game::actors::Level,
        crate::game::world::ActorPose,
        Option<&crate::game::world::navigation::Walker>,
        Has<crate::game::combat::Combatant>,
        &crate::game::world::level::LevelOwned,
    )>,
    content: Option<Res<crate::game::data::Catalogs>>,
    views: Query<&RadarView>,
    mut blips: Query<(Entity, &mut Node, &mut BackgroundColor, &mut Visibility), With<RadarBlip>>,
    (mut items, obstacles): (
        Query<
            (
                Entity,
                Has<crate::game::items::Hidden>,
                crate::game::world::ActorPose,
                &mut RadarItem,
            ),
            With<crate::game::items::Lying>,
        >,
        WorldObstacles,
    ),
    allegiances: Query<crate::game::world::hostility::Allegiances>,
    sides: crate::game::world::hostility::Sides,
    (search, battle, levels): (
        Option<Res<crate::game::world::search::Search>>,
        Option<Res<crate::game::combat::Battle>>,
        Query<(), With<crate::game::world::level::InPlay>>,
    ),
) {
    let (position, body, effects, roster) = *party;
    // North stays put while the view turns.
    let rotation = Rot2::radians(body.yaw);
    for mut rim in &mut rims {
        if rim.rotation != rotation {
            rim.rotation = rotation;
        }
    }
    let (far, eye) = match camera.as_deref() {
        Some(&(p, eye)) => (bevy::camera::CameraProjection::far(&**p), eye.translation()),
        None => (0.0, position.0),
    };
    let xray = laid.has(effects, crate::content::spells::SpellId::X_RAY);
    // Each blip's visibility is decided once, so one that stays in view
    // stays clean.
    let mut shown = bevy::ecs::entity::EntityHashSet::default();
    let mut show = |target: Entity, at: Vec2, colour: Color| {
        if let Ok(view) = views.get(target)
            && let Ok((_, mut node, mut color, mut visibility)) = blips.get_mut(view.0)
        {
            let position = (px(at.x), px(at.y));
            if (node.left, node.top) != position {
                (node.left, node.top) = position;
            }
            color.set_if_neq(BackgroundColor(colour));
            visibility.set_if_neq(Visibility::Inherited);
            shown.insert(view.0);
        } else {
            commands.spawn((
                RadarBlip(target),
                absolute(at, Vec2::splat(2.0)),
                BackgroundColor(colour),
                Pickable::IGNORE,
                ChildOf(*layer),
            ));
        }
    };
    let view = crate::game::world::perception::View {
        eye,
        forward: body.forward(),
        far,
        searching: search.as_ref().is_some_and(|s| s.on(battle.is_some())),
    };
    let shadow_hound = laid.has(effects, crate::content::spells::SpellId::SHADOW_HOUND);
    for (entity, monster, level, at, walker, in_combat, owner) in &monsters {
        let Some(roster) = roster else { continue };
        if !levels.contains(owner.0) {
            continue;
        }
        let position_of_monster = at.translation();
        let feet = crate::game::world::navigation::feet(position_of_monster, walker);
        let Some(gap) = view.gap(monster, feet) else { continue };
        if !xray
            && !view.sees_at_gap(
                members.iter_many(roster.iter()).matched(),
                shadow_hound,
                monster.0,
                (
                    *level,
                    content
                        .as_ref()
                        .and_then(|c| c.species.kind(monster.0.species))
                        .map_or(0, |kind| kind.camouflage),
                ),
                feet,
                gap,
                in_combat,
                &obstacles,
            )
        {
            continue;
        }
        let delta = position_of_monster - position.0;
        let stance = allegiances.get(entity).map(|side| sides.own(&side)).unwrap_or_default();
        let at = blip_position(delta, body.yaw, false) - Vec2::ONE;
        show(entity, at, blip_colour(Some(stance), delta.y));
    }
    // Items: once the eye has had them in sight, within the far clip.
    for (entity, hidden, at, mut known) in &mut items {
        if hidden {
            continue;
        }
        let to = at.translation();
        let delta = to - position.0;
        if delta.length() > far {
            continue;
        }
        if !known.seen {
            if !xray && !obstacles.clear(eye, to) {
                continue;
            }
            known.seen = true;
        }
        // Retail makes a find's blip glow between `below` and `above`;
        // here it shows `above`.
        let colour = if known.glow.is_some() { Color::WHITE } else { blip_colour(None, delta.y) };
        let at = blip_position(delta, body.yaw, true) - Vec2::ONE;
        show(entity, at, colour);
    }
    for (blip, _, _, mut visible) in &mut blips {
        if !shown.contains(&blip) {
            visible.set_if_neq(Visibility::Hidden);
        }
    }
}
