//! What the pointer rests on in the world, and retail's help box naming it
//! (`SetCombatSelection`, `SetCombatTarget`, `VideoToolTip`).

use bevy::picking::pointer::{PointerId, PointerLocation};
use bevy::prelude::*;
use bevy::time::Stopwatch;

use crate::content::ui::SpriteSheet;
use crate::game::items::{Hidden, Items, Lying};
use crate::game::party::roster::PartyRoster;
use crate::game::world::identify::{GroupMember, MonsterGroup, health_known};
use crate::game::world::items::REACH;
use crate::game::world::population::Monster;
use crate::presentation::screen_art::{BitmapText, absolute};

/// The living monster, or the lying item within reach, drawn under the
/// pointer, and how long it has been (retail `highlighted_item`,
/// `selected_item`).
#[derive(Resource, Debug, Default)]
pub struct Hover(Option<(Entity, Stopwatch)>);

impl Hover {
    pub fn entity(&self) -> Option<Entity> {
        self.0.as_ref().map(|(entity, _)| *entity)
    }
}

/// Retail picks the monster whose model is under the cursor, however far
/// (`PickNearestMonsterUnderCursor`), and items within 5000 units
/// (`PickNearestItemUnderCursor`).
pub fn hover(
    time: Res<Time>,
    selection: Res<super::selection::WorldSelection>,
    items: Query<Has<Hidden>, With<Lying>>,
    monsters: Query<&crate::game::characters::Vitals, With<Monster>>,
    mut hovered: ResMut<Hover>,
) {
    let under = selection.hit.and_then(|hit| {
        let wanted = match (items.get(hit.entity), monsters.get(hit.entity)) {
            (Ok(hidden), _) => hit.distance < REACH && !hidden,
            (_, Ok(vitals)) => !vitals.is_dead(),
            _ => false,
        };
        wanted.then_some(hit.entity)
    });
    if under != hovered.entity() {
        hovered.0 = under.map(|entity| (entity, Stopwatch::new()));
    }
    if let Some((_, held)) = &mut hovered.0 {
        held.tick(time.delta());
    }
}

/// Retail's help box waits the tooltip delay, at most half a second.
const TOOLTIP_DELAY: f32 = 0.5;
/// Retail raises the box by half the cursor's height: its arrow is 32
/// pixels high.
const HALF_CURSOR: f32 = 16.0;

/// The help box (retail `VideoToolTip`): Arial 10 on black inside a tan
/// border, at the pointer, kept on screen.
#[derive(Component, Clone, Default)]
pub struct Tooltip;

pub fn show_tooltip(
    mut commands: Commands,
    hovered: Res<Hover>,
    (items, monsters, groups, memberships, roster, members): (
        Items,
        Query<(&Monster, &crate::game::characters::Vitals)>,
        Query<&MonsterGroup>,
        Query<&GroupMember>,
        Single<&PartyRoster>,
        Query<(
            &crate::game::actors::Level,
            &crate::game::actors::Skills,
            Has<crate::game::actors::CanAct>,
            Has<crate::game::npcs::CompanionOf>,
        )>,
    ),
    pointers: Query<(&PointerId, &PointerLocation)>,
    scale: Res<UiScale>,
    interface: Option<Single<&Camera, With<bevy::ui::IsDefaultUiCamera>>>,
    (content, sheets, assets): (
        If<Res<crate::game::data::Catalogs>>,
        Res<Assets<SpriteSheet>>,
        Res<AssetServer>,
    ),
    mut shown: Query<(&mut Node, &mut Visibility, &Children), With<Tooltip>>,
    mut labels: Query<&mut BitmapText>,
    mut font: Local<Option<Handle<SpriteSheet>>>,
) {
    let font = font.get_or_insert_with(|| assets.load("retail://data/fonts/font10arial.sti"));
    let cursor = pointers
        .iter()
        .find(|(id, _)| id.is_mouse())
        .and_then(|(_, location)| location.location())
        .map(|location| (location.position / scale.0).round());
    // Resolve the description from its real dependencies every time. The
    // retained label caches only rasterized text, never a target/cursor key.
    let wanted = (|| {
        let (entity, at) = hovered
            .0
            .as_ref()
            .filter(|(_, held)| held.elapsed_secs() >= TOOLTIP_DELAY)
            .map(|(entity, _)| *entity)
            .zip(cursor)?;
        let target = interface.as_ref()?.logical_target_size()? / scale.0;
        let sheet = sheets.get(&*font)?;
        let text = if let Some(name) = items.name(entity, true) {
            // "Bullets (Unidentified) (16)".
            name
        } else if let Ok((monster, vitals)) = monsters.get(entity) {
            // "Crustacean (?/12)" (retail `SetCombatSelection`).
            let catalog = &content.species;
            let kind = &catalog[monster.species];
            let identified = memberships
                .get(entity)
                .ok()
                .and_then(|m| groups.get(m.0).ok())
                .is_some_and(|g| g.identified);
            let party = members.iter_many(roster.iter()).matched().map(
                |(level, skills, can_act, companion)| {
                    let myth = if can_act {
                        skills[crate::content::characters::Skill::Mythology]
                    } else {
                        0
                    };
                    (level.0 as u8, myth, companion)
                },
            );
            let health = health_known(party, vitals.health, kind.display_level);
            format!("{} ({health})", kind.shown_name(identified, 1))
        } else {
            return None;
        };
        let width = sheet.text_width(&text).max(1) as f32;
        let height = sheet
            .frames
            .first()
            .map_or(1.0, |f| (i32::from(f.offset[1]) + f.height as i32).max(1) as f32);
        let size = Vec2::new(width + 4.0, height + 2.0);
        let corner = tooltip_corner(at, size, target);
        Some((text, corner, size))
    })();
    let Some((value, at, size)) = wanted else {
        for (_, mut visible, _) in &mut shown {
            visible.set_if_neq(Visibility::Hidden);
        }
        return;
    };
    if let Ok((mut node, mut visible, children)) = shown.single_mut() {
        let desired = absolute(at, size);
        node.reborrow().map_unchanged(|node| &mut node.left).set_if_neq(desired.left);
        node.reborrow().map_unchanged(|node| &mut node.top).set_if_neq(desired.top);
        node.reborrow().map_unchanged(|node| &mut node.width).set_if_neq(desired.width);
        node.reborrow().map_unchanged(|node| &mut node.height).set_if_neq(desired.height);
        visible.set_if_neq(Visibility::Inherited);
        for child in children.iter() {
            if let Ok(mut label) = labels.get_mut(child) {
                if label.value != value {
                    label.value = value;
                }
                break;
            }
        }
    } else {
        let font = font.clone();
        let node = absolute(at, size);
        commands.spawn_scene(bsn!{
            Tooltip node Node{border:UiRect::all(px(1))}
            BackgroundColor(Color::BLACK) BorderColor::all(Color::srgb(0.93,0.6,0.33)) GlobalZIndex(30) Pickable::IGNORE
            Children [
                template(move |_|Ok(BitmapText{palette:None,font:font.clone(),value:value.clone(),at:Vec2::new(1.0,0.0),width:0.0,justify:bevy::text::Justify::Left}))
                Node{position_type:PositionType::Absolute}
                Pickable::IGNORE
            ]
        });
    }
}

/// Cursor, tooltip and camera target are all in unscaled, full-target UI coordinates.
fn tooltip_corner(cursor: Vec2, size: Vec2, target: Vec2) -> Vec2 {
    (cursor - Vec2::new(0.0, HALF_CURSOR))
        .max(Vec2::splat(2.0))
        .min((target - size - 2.0).max(Vec2::splat(2.0)))
}
