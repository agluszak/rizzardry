//! Drawing retail screen art in its 640×480 coordinates: sprite frames at
//! their offsets, lines of text in a retail font, and buttons that show
//! their hover frame.

use bevy::prelude::*;

use crate::content::ui::SpriteSheet;
use crate::content::ui::TextTable;
use crate::game::characters::{Race, Vitals};

/// Retail realm icon files, resting frames, and cycle lengths, by Realm.
pub(super) const REALM_ART: [(&str, usize, usize); 6] = [
    ("fire", 3, 22),
    ("water", 8, 18),
    ("air", 8, 14),
    ("earth", 1, 21),
    ("mental", 14, 16),
    ("divine", 11, 24),
];

pub(super) fn realm_icon(assets: &AssetServer, name: &str) -> Handle<SpriteSheet> {
    assets.load(crate::content::paths::sheet(&format!("spell casting/{name}_realm")))
}

/// The two empty hand sprites used by the HUD and character review.
fn empty_hands(race: Race) -> [&'static str; 2] {
    match race {
        Race::Faerie => ["fhandright", "fhandleft"],
        Race::Lizardman | Race::Dracon | Race::TRang | Race::Rapax => ["clawright", "clawleft"],
        Race::Felpurr | Race::Rawulf | Race::Mook | Race::Trynnie => ["pawright", "pawleft"],
        Race::Android => ["rhandright", "rhandleft"],
        _ => ["handright", "handleft"],
    }
}

/// The hand art is the equipped item at frame 2, or the race's bare hand.
pub(super) fn hand_art(
    race: Race,
    off: bool,
    item: Option<&crate::content::items::ItemDefinition>,
) -> (String, usize) {
    match item {
        Some(item) => (crate::content::paths::retail(&item.image), 2),
        None => {
            let hand = empty_hands(race)[usize::from(off)];
            (format!("retail://data/main interface/{hand}.sti"), 0)
        }
    }
}

pub(super) fn condition_word(condition: crate::game::characters::Condition) -> &'static str {
    use crate::game::characters::Condition::*;
    match condition {
        Drained => "drained",
        Diseased => "diseased",
        Irritated => "irritated",
        Nauseated => "nauseated",
        Slowed => "slowed",
        Afraid => "afraid",
        Poisoned => "poisoned",
        Silenced => "silenced",
        Hexed => "hexed",
        Infatuated => "infatuated",
        Insane => "insane",
        Blind => "blind",
        Turncoat => "turncoat",
        Webbed => "webbed",
        Asleep => "asleep",
        Paralyzed => "paralyzed",
        Unconscious => "unconscious",
        Missing => "missing",
    }
}

/// The worst condition's icon name, `dead` for the dead.
pub fn condition_icon(
    vitals: &Vitals,
    conditions: &crate::game::characters::Conditions,
) -> Option<&'static str> {
    if vitals.is_dead() { Some("dead") } else { conditions.worst().map(condition_word) }
}

/// The dead's medium skull by race (retail `g_dead_portrait_catalog_ids`).
pub fn skull(race: Race) -> &'static str {
    match race {
        Race::Lizardman => "mskull_liz",
        Race::Dracon => "mskull_drac",
        Race::Felpurr => "mskull_felp",
        Race::Rawulf => "mskull_raw",
        Race::Mook => "mskull_mook",
        Race::Trynnie => "mskull_tryn",
        Race::TRang => "mskull_trang",
        Race::Umpani => "mskull_ump",
        Race::Rapax => "mskull_rap",
        Race::Android => "mskull_and",
        _ => "mskull",
    }
}

/// Retail's screen, in its own pixels.
pub const SCREEN: Vec2 = Vec2::new(640.0, 480.0);

/// A node at `at` of `size`, in retail screen pixels.
pub fn absolute(at: Vec2, size: Vec2) -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: Val::Px(at.x),
        top: Val::Px(at.y),
        width: Val::Px(size.x),
        height: Val::Px(size.y),
        ..default()
    }
}

/// Fills what it is drawn into and centres its children: holds a retail
/// screen, scaled as the interface is.
pub fn centred() -> impl Scene {
    bsn! {
        Node {
            width: percent(100),
            height: percent(100),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
        }
    }
}

/// A retail screen: 640×480, its children placed in its pixels.
pub fn screen() -> impl Scene {
    bsn! { Node { width: px(SCREEN.x), height: px(SCREEN.y) } }
}

/// A rectangle of colour at `at` of `size`.
pub fn rect(at: Vec2, size: Vec2, colour: Color) -> impl Scene {
    let node = absolute(at, size);
    bsn! { node BackgroundColor({colour}) Pickable::IGNORE }
}

/// The source frame of a retained retail picture. The ImageNode owns the
/// displayed image; this keeps its source sheet alive while it loads/changes.
#[derive(Component, Clone, Default, PartialEq)]
#[require(ImageNode, Node = Node { position_type: PositionType::Absolute, ..default() }, Pickable = Pickable::IGNORE)]
pub struct Picture {
    pub sheet: Handle<SpriteSheet>,
    pub frame: usize,
    /// Hover frames keep the button's resting hit rectangle.
    pub bounds: Option<usize>,
    pub at: Vec2,
}

/// Visible region in sprite-local coordinates, including the authored offset.
/// Cropping preserves texel alignment rather than stretching a shortened node.
#[derive(Component, Clone, Copy, PartialEq)]
pub struct PictureCrop(pub Rect);
impl PictureCrop {
    pub fn horizontal(start: f32, end: f32) -> Self {
        Self(Rect::from_corners(Vec2::new(start, f32::MIN), Vec2::new(end, f32::MAX)))
    }
}

/// A retained bitmap-font label. Only its rasterized image is cached.
#[derive(Component, Clone, Default, PartialEq)]
#[require(ImageNode, Node = Node { position_type: PositionType::Absolute, ..default() }, Pickable = Pickable::IGNORE)]
pub struct BitmapText {
    pub font: Handle<SpriteSheet>,
    pub palette: Option<Handle<SpriteSheet>>,
    pub value: String,
    pub at: Vec2,
    pub width: f32,
    pub justify: bevy::text::Justify,
}

impl BitmapText {
    /// Text centred in the `width` running right from `at`.
    pub fn centred(font: Handle<SpriteSheet>, at: Vec2, width: f32) -> Self {
        Self { font, at, width, justify: bevy::text::Justify::Center, ..default() }
    }
}

/// Only write a borrowed label when its retained text differs.
pub(super) fn set_text(label: &mut Mut<BitmapText>, value: &str) {
    if label.value != value {
        label.value.clear();
        label.value.push_str(value);
    }
}

/// Format a dynamic label in reusable scratch, then keep the text only if changed.
pub(super) fn format_text(
    label: &mut Mut<BitmapText>,
    scratch: &mut String,
    value: std::fmt::Arguments<'_>,
) {
    use std::fmt::Write as _;
    scratch.clear();
    scratch.write_fmt(value).expect("writing to a string");
    set_text(label, scratch);
}

/// Opt a label into wrapping, separately from its horizontal alignment box.
#[derive(Component, Clone, Copy, PartialEq)]
pub struct BitmapWrap {
    pub width: u32,
    pub line_spacing: u32,
}

/// Retail monochrome text uses an explicit foreground index and optional
/// shadow, unlike multicolour bitmap labels (PortraitQuote / mprintf).
#[derive(Component, Clone, Copy, PartialEq)]
pub struct BitmapInk {
    pub foreground: u8,
    pub shadow: Option<u8>,
}

/// Spawn a retained image; callers attach screen-specific roles.
pub fn spawn_picture(
    commands: &mut Commands,
    parent: Entity,
    sheet: Handle<SpriteSheet>,
    frame: usize,
    at: Vec2,
) -> Entity {
    commands.spawn((Picture { sheet, frame, at, bounds: None }, ChildOf(parent))).id()
}

/// Spawn a fully described label, including initial text, alignment and palette.
pub fn spawn_label(commands: &mut Commands, parent: Entity, text: BitmapText) -> Entity {
    commands.spawn((text, ChildOf(parent))).id()
}

pub fn picture(sheet: Handle<SpriteSheet>, frame: usize, at: Vec2) -> impl Scene {
    bsn! {
        template(move |_| Ok(Picture { sheet: sheet.clone(), frame, at, bounds: None }))
    }
}

pub fn label(font: Handle<SpriteSheet>, at: Vec2, width: f32) -> impl Scene {
    bsn! {
        template(move |_| Ok(BitmapText { value: String::new(), ..BitmapText::centred(font.clone(), at, width) }))
    }
}

/// Retail skill rows, packed in skill order within each of the five panels.
pub(super) fn skill_rows(
    origins: [(f32, f32); 5],
    shown: impl Fn(crate::content::characters::Skill) -> bool,
) -> (enum_map::EnumMap<crate::content::characters::Skill, Option<Vec2>>, bool) {
    use crate::content::characters::Skill::*;
    let mut counts = [0; 5];
    let positions = enum_map::EnumMap::from_fn(|skill| {
        if !shown(skill) {
            return None;
        }
        let group = match skill {
            Sword | Axe | Polearm | MaceAndFlail | Dagger | StaffAndWand | Shield
            | ModernWeapon | Bow | ThrowingAndSling | MartialArts => 0,
            LocksAndTraps | Stealth | Music | Pickpocket | Scouting => 1,
            CloseCombat | RangedCombat | DualWeapons | CriticalStrike | Artifacts | Mythology
            | Communication | Engineering => 2,
            Wizardry | Divinity | Alchemy | Psionics | FireMagic | WaterMagic | AirMagic
            | EarthMagic | MentalMagic | DivineMagic => 3,
            PowerStrike | PowerCast | IronWill | IronSkin | Reflextion | SnakeSpeed | EagleEye => 4,
        };
        let (x, y) = origins[group];
        let top = y + counts[group] as f32 * 14.0;
        counts[group] += 1;
        Some(Vec2::new(x, top))
    });
    (positions, counts[4] > 0)
}

pub(super) fn place_skill_row(
    node: &mut Mut<Node>,
    visibility: &mut Mut<Visibility>,
    at: Option<Vec2>,
) {
    let show = at.is_some();
    display_if(node, show);
    visibility.set_if_neq(visible_if(show));
    if let Some(at) = at {
        node.reborrow().map_unchanged(|node| &mut node.left).set_if_neq(px(at.x));
        node.reborrow().map_unchanged(|node| &mut node.top).set_if_neq(px(at.y));
    }
}

/// The sprite sheets that have loaded, changed or gone since last read.
fn changed_sheets(
    events: &mut MessageReader<AssetEvent<SpriteSheet>>,
) -> std::collections::HashSet<AssetId<SpriteSheet>> {
    events
        .read()
        .filter_map(|event| match event {
            AssetEvent::Added { id }
            | AssetEvent::Modified { id }
            | AssetEvent::Removed { id }
            | AssetEvent::LoadedWithDependencies { id } => Some(*id),
            AssetEvent::Unused { .. } => None,
        })
        .collect()
}

pub fn render_pictures(
    sheets: Res<Assets<SpriteSheet>>,
    mut removed_crops: RemovedComponents<PictureCrop>,
    mut events: MessageReader<AssetEvent<SpriteSheet>>,
    mut pictures: Query<(
        Entity,
        Ref<Picture>,
        Option<Ref<PictureCrop>>,
        &mut ImageNode,
        &mut Node,
    )>,
) {
    let removed: bevy::ecs::entity::EntityHashSet = removed_crops.read().collect();
    let changed = changed_sheets(&mut events);
    for (entity, source, crop, mut image, mut node) in &mut pictures {
        if !source.is_changed()
            && !removed.contains(&entity)
            && !crop.as_ref().is_some_and(|c| c.is_changed())
            && !changed.contains(&source.sheet.id())
        {
            continue;
        }
        let frame = sheets.get(&source.sheet).and_then(|sheet| {
            Some((
                sheet.images.get(source.frame).or_else(|| {
                    (source.frame != usize::MAX && sheet.images.len() == 1)
                        .then_some(sheet.images.first())
                        .flatten()
                })?,
                sheet.frames.get(source.bounds.unwrap_or(source.frame))?,
            ))
        });
        let Some((handle, frame)) = frame else {
            image.color.set_alpha(0.0);
            continue;
        };
        if image.image != *handle {
            image.image = handle.clone();
        }
        let offset = Vec2::new(f32::from(frame.offset[0]), f32::from(frame.offset[1]));
        let native_size = Vec2::new(frame.width as f32, frame.height as f32);
        let (origin, size, rect) = if let Some(crop) = crop {
            let shown = Rect::from_corners(offset, offset + native_size).intersect(crop.0);
            let rect = Some(Rect::from_corners(shown.min - offset, shown.max - offset));
            (shown.min, shown.size().max(Vec2::ZERO), rect)
        } else {
            (offset, native_size, None)
        };
        image.color.set_alpha(if size.x > 0.0 && size.y > 0.0 { 1.0 } else { 0.0 });
        image.rect = rect;
        node.left = px(source.at.x + origin.x);
        node.top = px(source.at.y + origin.y);
        node.width = px(size.x);
        node.height = px(size.y);
    }
}

pub fn render_text(
    sheets: Res<Assets<SpriteSheet>>,
    mut events: MessageReader<AssetEvent<SpriteSheet>>,
    mut images: ResMut<Assets<Image>>,
    mut removed_wraps: RemovedComponents<BitmapWrap>,
    mut removed_inks: RemovedComponents<BitmapInk>,
    mut labels: Query<
        (
            Entity,
            Ref<BitmapText>,
            Option<Ref<BitmapWrap>>,
            Option<Ref<BitmapInk>>,
            &mut ImageNode,
            &mut Node,
        ),
        Without<Picture>,
    >,
) {
    let changed = changed_sheets(&mut events);
    let removed: bevy::ecs::entity::EntityHashSet =
        removed_wraps.read().chain(removed_inks.read()).collect();
    for (entity, text, wrap, ink, mut image, mut node) in &mut labels {
        if !text.is_changed()
            && !removed.contains(&entity)
            && !wrap.as_ref().is_some_and(|wrap| wrap.is_changed())
            && !ink.as_ref().is_some_and(|ink| ink.is_changed())
            && !changed.contains(&text.font.id())
            && !text.palette.as_ref().is_some_and(|palette| changed.contains(&palette.id()))
        {
            continue;
        }
        let Some(font) = sheets.get(&text.font) else {
            image.color.set_alpha(0.0);
            continue;
        };
        let palette = if let Some(palette) = &text.palette {
            let Some(palette) = sheets.get(palette) else {
                image.color.set_alpha(0.0);
                continue;
            };
            Some(palette)
        } else {
            None
        };
        let ink = ink.as_ref().map(|i| (i.foreground, i.shadow));
        let raster = if let Some(wrap) = wrap {
            let lines =
                crate::content::ui::wrapped_lines(&font.frames, &text.value, wrap.width, true);
            font.text_image_lines(lines.into_iter(), wrap.line_spacing, palette, ink)
        } else {
            font.text_image_spaced(&text.value, 0, palette, ink)
        };
        let size = raster.size_f32();
        image.image = images.add(raster);
        image.color.set_alpha(1.0);
        let x = match text.justify {
            bevy::text::Justify::Right if text.width > 0.0 => text.at.x + text.width - size.x,
            bevy::text::Justify::Center if text.width > 0.0 => {
                text.at.x + ((text.width - size.x) / 2.0).floor()
            }
            _ => text.at.x,
        };
        node.left = px(x);
        node.top = px(text.at.y);
        node.width = px(size.x);
        node.height = px(size.y);
    }
}

/// Fit the 640×480 screen layout into what the interface draws into (the
/// window, or an offscreen image).
pub fn scale_ui(
    interface: Option<Single<&Camera, With<bevy::ui::IsDefaultUiCamera>>>,
    mut scale: ResMut<UiScale>,
) {
    if let Some(size) = interface.and_then(|camera| camera.logical_target_size()) {
        let fit = (size.x / SCREEN.x).min(size.y / SCREEN.y);
        if scale.0 != fit {
            scale.0 = fit;
        }
    }
}

/// How many of a vital bar's 45 pixels are full: any of `now` shows at
/// least one.
pub fn vital_fill(now: u32, max: u32) -> u32 {
    if now == 0 || max == 0 { 0 } else { (now.min(max) * 45 / max).max(1) }
}

/// Inherited visibility when shown, hidden otherwise.
pub fn visible_if(visible: bool) -> Visibility {
    if visible { Visibility::Inherited } else { Visibility::Hidden }
}

/// Lay a node out only while it is shown, writing only a change.
pub fn display_if(node: &mut Mut<Node>, shown: bool) {
    let display = if shown { Display::Flex } else { Display::None };
    if node.display != display {
        node.display = display;
    }
}

/// Point a picture at the sheet on `path`, loading it only when the path
/// changes rather than every frame.
pub fn show_sheet(picture: &mut Mut<Picture>, assets: &AssetServer, path: String) {
    if picture.sheet.path().is_none_or(|current| {
        bevy::asset::AssetPath::try_parse(&path).map_or(true, |next| *current != next)
    }) {
        picture.sheet = assets.load(path);
    }
}

/// A catalog image already stores its path within the retail asset source.
pub(super) fn show_retail_sheet(picture: &mut Mut<Picture>, assets: &AssetServer, path: &str) {
    let path = bevy::asset::AssetPath::from_path(std::path::Path::new(path))
        .with_source(bevy::asset::io::AssetSourceId::new(Some("retail")));
    if picture.sheet.path() != Some(&path) {
        picture.sheet = assets.load(path);
    }
}

/// The same retail strings used to name items during catalog decoding.
#[derive(bevy::ecs::system::SystemParam)]
pub struct GameStrings<'w>(Option<Res<'w, crate::game::data::Catalogs>>);

impl GameStrings<'_> {
    pub fn table(&self) -> Option<&TextTable> {
        self.0.as_ref().map(|catalogs| &catalogs.strings)
    }

    pub fn is_changed(&self) -> bool {
        self.0.as_ref().is_some_and(|c| c.is_changed())
    }

    pub fn get(&self, id: usize) -> &str {
        self.table().and_then(|t| t.get(id)).map_or("", str::trim)
    }
}

/// An authored sprite tiled into a layout-owned rectangle instead of resizing
/// the rectangle to the sprite. Shared by retail dialog backgrounds and borders.
#[derive(Component)]
pub struct TiledPicture {
    pub sheet: Handle<SpriteSheet>,
    pub frame: usize,
}
pub fn spawn_dialog_frame(
    commands: &mut Commands,
    assets: &AssetServer,
    panel: Entity,
    inner_edge: bool,
) {
    commands.spawn((
        TiledPicture { sheet: assets.load("retail://data/dialogs/dialogbackground.sti"), frame: 0 },
        Node {
            position_type: PositionType::Absolute,
            width: percent(100),
            height: percent(100),
            ..default()
        },
        ImageNode {
            image_mode: bevy::ui::widget::NodeImageMode::Tiled {
                tile_x: true,
                tile_y: true,
                stretch_value: 1.,
            },
            ..default()
        },
        Visibility::Hidden,
        Pickable::IGNORE,
        ChildOf(panel),
    ));
    for (path, inset, thickness) in [
        ("retail://data/dialogs/dialogborder.sti", 0., 9.),
        ("retail://data/dialogs/dialogedge.sti", 9., 3.),
    ] {
        if inset > 0. && !inner_edge {
            continue;
        }
        let sheet = assets.load(path);
        for frame in 0..8 {
            let mut node = Node { position_type: PositionType::Absolute, ..default() };
            match frame {
                0 | 2 | 5 | 7 => {
                    node.width = px(thickness);
                    node.height = px(thickness);
                    if frame == 0 || frame == 5 {
                        node.left = px(inset);
                    } else {
                        node.right = px(inset);
                    }
                    if frame == 0 || frame == 2 {
                        node.top = px(inset);
                    } else {
                        node.bottom = px(inset);
                    }
                }
                1 | 6 => {
                    node.left = px(inset + thickness);
                    node.right = px(inset + thickness);
                    node.height = px(thickness);
                    if frame == 1 {
                        node.top = px(inset);
                    } else {
                        node.bottom = px(inset);
                    }
                }
                3 | 4 => {
                    node.top = px(inset + thickness);
                    node.bottom = px(inset + thickness);
                    node.width = px(thickness);
                    if frame == 3 {
                        node.left = px(inset);
                    } else {
                        node.right = px(inset);
                    }
                }
                _ => unreachable!(),
            }
            commands.spawn((
                TiledPicture { sheet: sheet.clone(), frame },
                node,
                ImageNode {
                    image_mode: bevy::ui::widget::NodeImageMode::Tiled {
                        tile_x: true,
                        tile_y: true,
                        stretch_value: 1.,
                    },
                    ..default()
                },
                Visibility::Hidden,
                Pickable::IGNORE,
                ChildOf(panel),
            ));
        }
    }
}
pub fn render_tiled_pictures(
    sheets: Res<Assets<SpriteSheet>>,
    mut borders: Query<(&TiledPicture, &mut ImageNode, &mut Visibility), Without<Picture>>,
) {
    for (border, mut image, mut visibility) in &mut borders {
        if let Some(handle) =
            sheets.get(&border.sheet).and_then(|sheet| sheet.images.get(border.frame))
        {
            if image.image != *handle {
                image.image = handle.clone();
            }
            visibility.set_if_neq(Visibility::Inherited);
        }
    }
}
