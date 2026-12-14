//! Retail's spell casting and item use views over the bottom of the main
//! screen (`MGSSpellCasting.cpp`, `MGSUseItemSelect.cpp`): realms, the realm's spells, their
//! power pips and the cast's cost; or the member's usable items. The view
//! holds only the unconfirmed choice. It commits as soon as a source, a power
//! and a target are chosen, sending a [`MagicRequest`] gameplay accepts or
//! refuses.
//!
//! Spells for one victim of the party wait for a portrait click; spells at
//! enemies take the nearest monster in reach before the party, as retail's
//! auto-targeting option does. Retail's pointer picking of monsters in the 3D
//! view is not ported. Lists use native stepped scrollbars; pool items keep
//! their shared ownership through selection and payment.

use crate::game::actors::Attributes;
use crate::presentation::retail_controls::RestoreFocus;
use bevy::input_focus::InputFocus;
use bevy::input_focus::tab_navigation::{TabGroup, TabIndex};
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui::Selected;
use bevy::ui_widgets::{Activate, Button as UiButton, SliderRange, SliderValue};
use bevy_enhanced_input::prelude::*;
use enumset::EnumSet;

use crate::content::characters::Realm;
use crate::content::spells::{MAX_POWER, PowerChoice, SpellDefinition, Targeting};
use crate::content::ui::SpriteSheet;
use crate::game::actors::Skills;
use crate::game::characters::{Birth, Calling, Condition, Conditions};
use crate::game::data::Catalogs;
use crate::game::items::Items;
use crate::game::magic::castable::{
    Learned, LearnedCaster, Source, SpellSources, affordable, silenced,
};
use crate::game::magic::casting::{MagicChoice, resolvable, usable_item};
use crate::game::magic::may::{UseContext, usable_now};
use crate::game::magic::occasion::Occasion;
use crate::game::magic::power::AUTO as AUTO_POWER;
use crate::game::magic::reach::Aim;
use crate::game::magic::{MagicRequest, SpellPoints};
use crate::game::party::body::PartyBody;
use crate::game::party::roster::PartyRoster;
use crate::presentation::retail_controls::{
    ControlSkin, FocusRing, ScrollWheel, scroll_wheel, set_scroll_maximum, step_scrollbar,
};
use crate::presentation::screen_art::{BitmapText, Picture, absolute};
use crate::presentation::screen_art::{format_text, set_text, show_retail_sheet, visible_if};
use bevy::ecs::system::SystemParam;

/// The view's art (retail catalog entries 0x190-0x198, 0x86, 0x8e, 0x97).
#[derive(Resource, Clone)]
pub struct MagicViewArt {
    spell_panels: Handle<SpriteSheet>,
    realm_buttons: Handle<SpriteSheet>,
    realms: [Handle<SpriteSheet>; 6],
    pips: Handle<SpriteSheet>,
    cancel: Handle<SpriteSheet>,
    scroll: Handle<SpriteSheet>,
    item_panels: Handle<SpriteSheet>,
    font: Handle<SpriteSheet>,
    red: Handle<SpriteSheet>,
    orange: Handle<SpriteSheet>,
    blue: Handle<SpriteSheet>,
    yellow: Handle<SpriteSheet>,
}

pub(super) fn load_magic_view_art(mut commands: Commands, assets: Res<AssetServer>) {
    let sheet = |path: &str| assets.load(crate::content::paths::sheet(path));
    commands.insert_resource(MagicViewArt {
        spell_panels: sheet("spell casting/magicbottomnew"),
        realm_buttons: sheet("spell casting/realmhighlightnew"),
        realms: crate::presentation::screen_art::REALM_ART
            .map(|(name, ..)| crate::presentation::screen_art::realm_icon(&assets, name)),
        pips: sheet("spell casting/powerbuttons"),
        cancel: sheet("main interface/confirmation_buttons"),
        scroll: sheet("main interface/main_scroll"),
        item_panels: sheet("main interface/item_bottompanel"),
        font: sheet("fonts/wiz_text_font"),
        red: sheet("fonts/palettered"),
        orange: sheet("fonts/paletteorange"),
        blue: sheet("fonts/paletteblue"),
        yellow: sheet("fonts/paletteyellow"),
    });
}

/// The view's keys: Escape closes it, ahead of every screen beneath it (a
/// camp's Escape would end the rest). Its controls are tab stops and it
/// takes focus when it opens, so the world's keys and the panel it may
/// cover do not act while it is up; it gives focus back when it closes.
#[derive(Component, Clone, Default)]
pub struct MagicKeys;

#[derive(InputAction)]
#[action_output(bool)]
struct CloseMagic;

pub(super) fn plugin(app: &mut App) {
    app.add_input_context::<MagicKeys>();
}

fn close_by_key(event: On<Start<CloseMagic>>, mut commands: Commands) {
    commands.entity(event.context).despawn();
}

/// The open view and its unconfirmed choice.
#[derive(Component, Debug, Clone, PartialEq)]
pub struct MagicView {
    pub caster: Entity,
    source_list: SourceList,
    choice: Option<DraftCast>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SourceList {
    Learned(Option<Realm>),
    Carried,
    Pool,
}

/// A power and a target only exist once there is a source to cast.
#[derive(Debug, Clone, Copy, PartialEq)]
struct DraftCast {
    source: Source,
    power: Option<u32>,
    member: Option<Entity>,
}

impl MagicView {
    fn items(&self) -> bool {
        !matches!(self.source_list, SourceList::Learned(_))
    }

    /// Whether a portrait click now aims the spell rather than selects, for
    /// a view not casting at a device: a source is chosen whose spell is
    /// cast at one party member, and none is chosen yet.
    pub(super) fn wants_member(&self, targeting: &SpellSources, at_device: bool) -> bool {
        !at_device
            && self.choice.is_some_and(|choice| {
                choice.member.is_none()
                    && targeting
                        .spell(choice.source)
                        .is_some_and(|spell| spell.targeting == Targeting::Ally)
            })
    }

    pub fn aim_at(&mut self, member: Entity) {
        if let Some(choice) = &mut self.choice {
            choice.member = Some(member);
        }
    }
}

/// The requested endpoint, validated when the view is opened.
#[derive(Clone, Copy)]
pub enum ViewTarget {
    Device(Entity),
    Conversation(Entity),
}

/// The view closes with the device attempt or conversation it was opened for.
#[derive(Component)]
#[relationship(relationship_target = CastingView)]
pub struct CastsAt(Entity);

impl CastsAt {
    pub(super) fn is_device(&self, occasion: &Occasion) -> bool {
        occasion.at_device(self.0)
    }
}

#[derive(Component)]
#[relationship_target(relationship = CastsAt, linked_spawn)]
pub struct CastingView(Entity);

#[derive(Component, Clone, Copy)]
pub(super) struct RealmButton(Realm);
#[derive(Component, Clone, Copy)]
pub(super) struct RealmIcon(Realm);

/// The offer this retained row actually shows, since it can change before a click.
#[derive(Component, Clone, Copy)]
pub(super) struct Row(usize, Option<Source>);

#[derive(Component, Clone, Copy)]
pub(super) struct Pip(u32);
#[derive(Component)]
pub(super) struct ItemIcon;
#[derive(Component, Clone, Copy)]
pub(super) enum Caption {
    Realm(Realm),
    Row { cost: bool },
    Cost,
    ItemSource,
}

const ROWS: usize = 7;
const ROW_HEIGHT: f32 = 11.0;

/// Realm buttons in retail order: their rect's top-left, the text's left and
/// width, the icon's place, and whether the button art is the right-hand one.
const REALM_BUTTONS: [(Vec2, f32, f32, Vec2, bool); 6] = [
    (Vec2::new(53.0, 371.0), 53.0, 55.0, Vec2::new(108.0, 373.0), false),
    (Vec2::new(136.0, 371.0), 156.0, 55.0, Vec2::new(138.0, 373.0), true),
    (Vec2::new(41.0, 393.0), 41.0, 55.0, Vec2::new(96.0, 395.0), false),
    (Vec2::new(148.0, 393.0), 168.0, 55.0, Vec2::new(150.0, 395.0), true),
    (Vec2::new(53.0, 415.0), 53.0, 55.0, Vec2::new(108.0, 417.0), false),
    (Vec2::new(136.0, 415.0), 156.0, 55.0, Vec2::new(138.0, 417.0), true),
];
/// Power pips: rect top-left and size (`MGSSpellCasting.cpp:176-215`).
const PIPS: [(Vec2, f32); 9] = [
    (Vec2::new(476.0, 360.0), 15.0),
    (Vec2::new(492.0, 362.0), 17.0),
    (Vec2::new(506.0, 374.0), 19.0),
    (Vec2::new(511.0, 393.0), 21.0),
    (Vec2::new(502.0, 414.0), 23.0),
    (Vec2::new(478.0, 423.0), 25.0),
    (Vec2::new(451.0, 416.0), 27.0),
    (Vec2::new(436.0, 389.0), 29.0),
    (Vec2::new(436.0, 389.0), 29.0),
];

fn text(art: &MagicViewArt, at: Vec2, width: f32, justify: bevy::text::Justify) -> BitmapText {
    BitmapText { font: art.font.clone(), at, width, justify, ..default() }
}

/// Open the view for `caster`, replacing one already open.
pub fn open(
    commands: &mut Commands,
    art: &MagicViewArt,
    caster: Entity,
    items: bool,
    requested_target: Option<ViewTarget>,
) {
    let art = art.clone();
    commands.queue(move |world: &mut World| {
        use crate::game::world::interaction::{Action, DeviceAction, current, magic_attempt};
        let target = match requested_target {
            Some(ViewTarget::Conversation(entity)) => {
                if current(world).is_some()
                    || !world
                        .query::<crate::game::npcs::conversation::DialogueReadOnly>()
                        .get(world, entity)
                        .is_ok_and(|talk| talk.idle())
                {
                    return;
                }
                Some(ViewTarget::Conversation(entity))
            }
            request => {
                let requested_attempt = request.map(|target| match target {
                    ViewTarget::Device(entity) => entity,
                    ViewTarget::Conversation(_) => unreachable!(),
                });
                let Ok(attempt) = magic_attempt(world, requested_attempt) else { return };
                attempt.map(ViewTarget::Device)
            }
        };
        let attempt = match target {
            Some(ViewTarget::Device(entity)) => Some(entity),
            _ => None,
        };
        if let Some(attempt) = attempt {
            world.trigger(DeviceAction { attempt, action: Action::ReleasePins(caster) });
        }
        // Serialize replacements, including multiple opens queued in one frame.
        // A replacement gives focus back to what the first view took it from.
        let previous: Vec<_> = world
            .query_filtered::<(Entity, &RestoreFocus), With<MagicView>>()
            .iter(world)
            .map(|(view, restore)| (view, restore.0))
            .collect();
        let restore = match previous.first() {
            Some(&(_, restore)) => restore,
            None => world.get_resource::<InputFocus>().and_then(InputFocus::get),
        };
        for (view, _) in previous {
            world.despawn(view);
        }
        let mut state = bevy::ecs::system::SystemState::<Commands>::new(world);
        let first =
            spawn_view(&mut state.get_mut(world).unwrap(), &art, caster, items, target, restore);
        state.apply(world);
        if let Some(mut focus) = world.get_resource_mut::<InputFocus>() {
            focus.set(first, bevy::input_focus::FocusCause::Navigated);
        }
    });
}

fn spawn_view(
    commands: &mut Commands,
    art: &MagicViewArt,
    caster: Entity,
    items: bool,
    target: Option<ViewTarget>,
    restore: Option<Entity>,
) -> Entity {
    let root = commands
        .spawn_scene(bsn! {
            MagicKeys
            ContextPriority::<MagicKeys>::new(2)
            Actions<MagicKeys> [
                Action::<CloseMagic>::new()
                ActionSettings { consume_input: true }
                Bindings [ Binding(KeyCode::Escape) ]
            ]
            on(close_by_key)
        })
        .insert((
            RestoreFocus(restore),
            TabGroup::modal(),
            MagicView {
                caster,
                source_list: if items { SourceList::Carried } else { SourceList::Learned(None) },
                choice: None,
            },
            absolute(Vec2::ZERO, crate::presentation::screen_art::SCREEN),
            GlobalZIndex(25),
            Pickable::IGNORE,
            DespawnOnExit(crate::presentation::screen::Screen::World),
        ))
        .id();
    if let Some(target) = target {
        let entity = match target {
            ViewTarget::Device(entity) | ViewTarget::Conversation(entity) => entity,
        };
        commands.entity(root).insert(CastsAt(entity));
    }
    let picture = |commands: &mut Commands, sheet: &Handle<SpriteSheet>, frame, at| {
        commands
            .spawn((Picture { sheet: sheet.clone(), frame, at, bounds: None }, ChildOf(root)))
            .id()
    };
    let button = |commands: &mut Commands, sheet: &Handle<SpriteSheet>, at, size, skin| {
        commands
            .spawn((
                crate::presentation::retail_controls::button_art(sheet.clone(), at, skin),
                absolute(at, size),
                ChildOf(root),
            ))
            .id()
    };
    let track = step_scrollbar(
        commands,
        root,
        art.scroll.clone(),
        Vec2::new(if items { 457.0 } else { 400.0 }, 366.0),
        45.0,
        0.0,
    );
    commands.entity(root).insert(ScrollWheel(track)).observe(scroll_wheel);
    let left = bevy::text::Justify::Left;
    let rows_at = if items { Vec2::new(168.0, 366.0) } else { Vec2::new(234.0, 366.0) };
    let rows_width = if items { 284.0 } else { 162.0 };
    // The view's first focus: its cancel button, which every view has.
    if items {
        commands
            .spawn((
                UiButton,
                TabIndex(0),
                FocusRing,
                Hovered::default(),
                absolute(Vec2::new(27.0, 430.0), Vec2::new(130.0, 16.0)),
                BackgroundColor(Color::srgb(0.15, 0.12, 0.08)),
                ChildOf(root),
            ))
            .observe(toggle_pool)
            .with_child((
                BitmapText {
                    value: "Carried / Party pool".into(),
                    ..text(art, Vec2::ZERO, 130.0, bevy::text::Justify::Center)
                },
                Pickable::IGNORE,
            ));
        for (frame, x) in [(0, 23.0), (1, 164.0), (2, 476.0)] {
            picture(commands, &art.item_panels, frame, Vec2::new(x, 358.0));
        }
        commands.spawn((
            Caption::ItemSource,
            text(art, Vec2::new(27.0, 365.0), 133.0, bevy::text::Justify::Center),
            ChildOf(root),
        ));
        commands.spawn((
            ItemIcon,
            Picture {
                sheet: Handle::default(),
                frame: 0,
                at: Vec2::new(481.0, 363.0),
                bounds: None,
            },
            Visibility::Hidden,
            ChildOf(root),
        ));
    } else {
        for (frame, x) in [(0, 23.0), (1, 230.0), (2, 420.0)] {
            picture(commands, &art.spell_panels, frame, Vec2::new(x, 358.0));
        }
        for (i, realm) in EnumSet::<Realm>::all().iter().enumerate() {
            let (at, text_left, text_width, icon, right) = REALM_BUTTONS[i];
            let skin = if right {
                ControlSkin::new(4, 5, 7, 7, 6)
            } else {
                ControlSkin::new(0, 1, 3, 3, 2)
            };
            let realm_button =
                button(commands, &art.realm_buttons, at, Vec2::new(75.0, 22.0), skin);
            commands.entity(realm_button).insert(RealmButton(realm)).observe(choose_realm);
            commands.spawn((
                Caption::Realm(realm),
                text(
                    art,
                    Vec2::new(text_left, at.y + 6.0),
                    text_width,
                    bevy::text::Justify::Center,
                ),
                ChildOf(root),
            ));
            let icon = picture(
                commands,
                &art.realms[i],
                crate::presentation::screen_art::REALM_ART[i].1,
                icon,
            );
            commands.entity(icon).insert(RealmIcon(realm));
        }
        for pip in 0..9u32 {
            let (at, size) = PIPS[pip as usize];
            commands
                .spawn((
                    Pip(pip),
                    UiButton,
                    TabIndex(0),
                    FocusRing,
                    Hovered::default(),
                    Picture {
                        sheet: art.pips.clone(),
                        frame: pip as usize * 6 + 3,
                        at,
                        bounds: None,
                    },
                    absolute(at, Vec2::splat(size)),
                    Pickable::default(),
                    ChildOf(root),
                ))
                .observe(choose_power);
        }
        commands.spawn((
            Caption::Cost,
            text(art, Vec2::new(434.0, 371.0), 34.0, bevy::text::Justify::Center),
            ChildOf(root),
        ));
    }
    let cancel = button(
        commands,
        &art.cancel,
        Vec2::new(if items { 584.0 } else { 570.0 }, 364.0),
        Vec2::splat(27.0),
        ControlSkin::new(4, 5, 6, 6, 7),
    );
    commands.entity(cancel).observe(cancel_view);
    for i in 0..ROWS {
        let at = rows_at + Vec2::Y * ROW_HEIGHT * i as f32;
        let row = commands
            .spawn((
                Row(i, None),
                UiButton,
                TabIndex(0),
                FocusRing,
                Hovered::default(),
                absolute(at, Vec2::new(rows_width, ROW_HEIGHT)),
                Pickable::default(),
                ChildOf(root),
            ))
            .observe(choose_row)
            .id();
        for (cost, justify) in [(false, left), (true, bevy::text::Justify::Right)] {
            commands.spawn((
                Caption::Row { cost },
                text(art, Vec2::ZERO, rows_width, justify),
                ChildOf(row),
            ));
        }
    }
    cancel
}

/// A row's offer: the source, its spell, its label and cost, and whether
/// it can be chosen now.
struct Offer<'a> {
    source: Source,
    spell: &'a SpellDefinition,
    item: Option<crate::game::magic::castable::CastingItem<'a>>,
    state: OfferState,
    affordable: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OfferState {
    Ready,
    Silenced,
    Unavailable,
}

impl OfferState {
    fn for_cast(silenced: bool, possible: bool) -> Self {
        if silenced {
            Self::Silenced
        } else if possible {
            Self::Ready
        } else {
            Self::Unavailable
        }
    }
}

/// Whether the party's moment still suits what the view was opened for:
/// one opened at the one being talked with needs them waiting for the
/// party's word; one opened at a lock or trap needs that attempt still under
fn fits(target: Option<&CastsAt>, occasion: &Occasion) -> bool {
    match target {
        None => true,
        Some(target) => {
            occasion.at_device(target.0)
                || (occasion.context() == UseContext::Conversation
                    && occasion.in_conversation(target.0))
        }
    }
}

/// The target-type glyph retail puts before a spell's name.
fn glyph(targeting: Targeting) -> char {
    let index = match targeting {
        Targeting::Caster | Targeting::Ally | Targeting::Enemy => 2,
        Targeting::Party | Targeting::EnemyGroup => 3,
        Targeting::Cone => 1,
        Targeting::Radius | Targeting::Point => 0,
        _ => 4,
    };
    char::from_u32(0xfff0 + index).unwrap_or(' ')
}

type MagicMember = (
    (&'static Calling, &'static Birth),
    &'static Conditions,
    &'static Attributes,
    &'static Skills,
    &'static SpellPoints,
    &'static Learned,
);

#[derive(SystemParam)]
pub(super) struct Sources<'w, 's> {
    members: Query<'w, 's, MagicMember>,
    spells: SpellSources<'w, 's>,
    party: Single<'w, 's, Entity, With<PartyRoster>>,
    held: Items<'w, 's>,
}

impl Sources<'_, '_> {
    fn candidates<'a>(
        &'a self,
        view: &MagicView,
        known: &'a Learned,
    ) -> impl Iterator<Item = Source> + 'a {
        let member = view.caster;
        let carried = view.source_list == SourceList::Carried;
        let pooled = view.source_list == SourceList::Pool;
        let learned = !view.items();
        carried
            .then(|| self.held.carried(member))
            .into_iter()
            .flatten()
            .chain(
                pooled.then(|| self.held.pool(*self.party).iter().copied()).into_iter().flatten(),
            )
            .map(Source::Item)
            .chain(
                learned
                    .then_some(known)
                    .into_iter()
                    .flat_map(|known| known.0.iter().copied().map(Source::Learned)),
            )
    }

    fn offer(
        &self,
        view: &MagicView,
        source: Source,
        context: UseContext,
        (user, conditions, attributes, skills, points, _): bevy::ecs::query::QueryItem<
            '_,
            '_,
            MagicMember,
        >,
    ) -> Option<Offer<'_>> {
        let (spell, definition) = self.spells.resolve(source)?;
        let mut item_state = None;
        let mut until = 0;
        let suits = usable_now(spell, context);
        let restricted =
            matches!(context, UseContext::Lock | UseContext::Trap | UseContext::Conversation);
        let state = match source {
            Source::Item(item) if view.items() => {
                let (definition, known, count, charges) = definition?;
                let worn = self.held.slot(item).is_some_and(|slot| slot.is_active());
                if !usable_item((user, attributes, skills), (definition, worn, charges), spell) {
                    return None;
                }
                item_state = Some((definition, known, count, charges));
                let silenced = conditions.has(Condition::Silenced)
                    && definition.use_type == crate::content::items::UseType::Instrument;
                let state = OfferState::for_cast(silenced, suits);
                if (restricted || context == UseContext::Camp) && state != OfferState::Ready {
                    return None;
                }
                state
            }
            Source::Learned(_)
                if matches!(view.source_list, SourceList::Learned(Some(realm)) if spell.realm == Some(realm))
                    && (!restricted || suits) =>
            {
                let silenced = silenced(
                    spell,
                    conditions,
                    skills[crate::content::characters::Skill::Alchemy] > 0,
                );
                until = affordable(spell, points);
                OfferState::for_cast(silenced, suits && until > 0 && resolvable(spell))
            }
            _ => return None,
        };
        Some(Offer { source, spell, item: item_state, state, affordable: until })
    }

    fn label(offer: &Offer, label: &mut Mut<BitmapText>, scratch: &mut String) {
        if let Some((definition, known, count, uses)) = offer.item {
            let name = definition.known_name(known.identified);
            match (uses, count, known.identified) {
                (Some(uses), _, true) => {
                    format_text(label, scratch, format_args!("{name} ({uses})"))
                }
                (Some(_), _, false) => format_text(label, scratch, format_args!("{name} (?)")),
                (None, Some(count), _) if count > 1 => {
                    format_text(label, scratch, format_args!("{name} ({count})"));
                }
                _ => set_text(label, name),
            }
        } else {
            format_text(
                label,
                scratch,
                format_args!("{} {}", glyph(offer.spell.targeting), offer.spell.name),
            );
        }
    }
}

/// Retail `GetSpellCastRating`: the pip art by failure chance.
fn rating(chance: u32) -> usize {
    match chance {
        0 => 5,
        1..=5 => 4,
        6..=15 => 3,
        16..=40 => 2,
        _ => 1,
    }
}

/// The selected member casts; choosing another starts over for them. The
/// view closes once its caster can no longer act on a device, or what it
/// was opened for is gone.
pub(super) fn follow_caster(
    mut commands: Commands,
    view: Single<(Entity, &mut MagicView, Option<&CastsAt>)>,
    (selected, roster): (Res<super::SelectedMember>, Single<&PartyRoster>),
    able: Query<(), With<crate::game::actors::CanAct>>,
    occasion: Occasion,
) {
    let (root, mut view, target) = view.into_inner();
    let attempt = target.map(|target| target.0).filter(|&entity| occasion.at_device(entity));
    if let Some(member) = selected.member(&roster)
        && member != view.caster
    {
        if let Some(attempt) = attempt {
            use crate::game::world::interaction::{Action, DeviceAction};
            commands.trigger(DeviceAction { attempt, action: Action::ReleasePins(member) });
        }
        *view = MagicView {
            caster: member,
            source_list: match view.source_list {
                SourceList::Learned(_) => SourceList::Learned(None),
                items => items,
            },
            choice: None,
        };
    }
    let unable = attempt.is_some() && !able.contains(view.caster);
    if unable || !fits(target, &occasion) {
        commands.entity(root).despawn();
    }
}

/// Draw the view from the current state: realms and their points, the
/// offers, the power pips and cost, or the chosen item.
pub(super) fn draw_magic_view(
    mut commands: Commands,
    view: Single<(&mut MagicView, &ScrollWheel, Option<&CastsAt>)>,
    sliders: Query<(&SliderValue, &SliderRange)>,
    sources: Sources,
    figures: Query<LearnedCaster>,
    occasion: Occasion,
    _content: If<Res<Catalogs>>,
    (art, assets, strings): (
        Res<MagicViewArt>,
        Res<AssetServer>,
        crate::presentation::screen_art::GameStrings,
    ),
    mut captions: Query<(&Caption, &ChildOf, &mut BitmapText)>,
    realms: Query<(&RealmButton, Has<Selected>, Entity, Has<bevy::ui::InteractionDisabled>)>,
    mut rows: Query<(&mut Row, &mut Visibility, &Hovered)>,
    mut pips: Query<
        (&Pip, &Hovered, &mut Picture, &mut Visibility),
        (Without<ItemIcon>, Without<RealmIcon>),
    >,
    mut items_shown: Query<
        (&mut Picture, &mut Visibility),
        (With<ItemIcon>, Without<Pip>, Without<RealmIcon>),
    >,
    mut icons: Query<(&RealmIcon, &mut Picture), (Without<ItemIcon>, Without<Pip>)>,
    time: Res<Time<Real>>,
    mut scratch: Local<String>,
) -> Result {
    let (mut view, scroll, target) = view.into_inner();
    let context = occasion.context();
    if !fits(target, &occasion) {
        return Ok(());
    }
    let member = sources.members.get(view.caster)?;
    let (_, _, _, _, points, known) = member;
    // Realms: their points, the chosen one latched; the first with points
    // chosen when none is.
    if let SourceList::Learned(mut realm) = view.source_list {
        if realm.is_none() {
            realm = EnumSet::<Realm>::all().iter().find(|&r| points.most(r) > 0);
            if realm.is_some() {
                view.source_list = SourceList::Learned(realm);
            }
        }
        for (button, selected, entity, disabled) in &realms {
            let wanted = realm == Some(button.0);
            crate::presentation::retail_controls::set_selected(
                &mut commands,
                entity,
                wanted,
                selected,
            );
            crate::presentation::retail_controls::set_enabled(
                &mut commands,
                entity,
                points.most(button.0) > 0,
                disabled,
            );
        }
        let step = (time.elapsed_secs() / 0.05) as usize;
        for (icon, mut picture) in &mut icons {
            let (_, rest, cycle) = crate::presentation::screen_art::REALM_ART[icon.0 as usize];
            let frame = if realm == Some(icon.0) { step % cycle } else { rest };
            if picture.frame != frame {
                picture.frame = frame;
            }
        }
    }
    let mut ready = Vec::new();
    let mut unavailable = Vec::new();
    let using_items = view.items();
    for offer in sources
        .candidates(&view, known)
        .filter_map(|source| sources.offer(&view, source, context, member))
    {
        if using_items || offer.state == OfferState::Ready {
            ready.push(offer);
        } else {
            unavailable.push(offer);
        }
    }
    let count = ready.len() + unavailable.len();
    let at = |index: usize| {
        if index < ready.len() { ready.get(index) } else { unavailable.get(index - ready.len()) }
    };
    let (scroll_value, scroll_range) = sliders.get(scroll.0)?;
    let maximum = count.saturating_sub(ROWS);
    set_scroll_maximum(&mut commands, scroll.0, scroll_value, scroll_range, maximum as f32);
    let offset = (scroll_value.0 as usize).min(maximum);

    for (mut row, mut visibility, _) in &mut rows {
        let shown = at(row.0 + offset).map(|offer| offer.source);
        if row.1 != shown {
            row.1 = shown;
        }
        visibility.set_if_neq(visible_if(shown.is_some()));
    }
    let chosen = |offer: &Offer| view.choice.is_some_and(|choice| choice.source == offer.source);
    let palette = |hovered: bool, offer: &Offer| {
        if chosen(offer) {
            Some(&art.blue)
        } else if offer.state == OfferState::Silenced {
            Some(&art.orange)
        } else if offer.state != OfferState::Ready {
            Some(&art.red)
        } else if hovered {
            Some(&art.yellow)
        } else {
            None
        }
    };
    let selected = view.choice.and_then(|_| ready.iter().chain(&unavailable).find(|o| chosen(o)));
    let spell = selected.map(|o| o.spell);
    let power = view.choice.and_then(|choice| choice.power);
    for (&caption, parent, mut label) in &mut captions {
        let colour = match caption {
            Caption::Realm(realm) => {
                format_text(
                    &mut label,
                    &mut scratch,
                    format_args!("{}/{}", points.current(realm), points.most(realm)),
                );
                None
            }
            Caption::Cost => {
                match (spell, power) {
                    (Some(_), Some(AUTO_POWER)) => set_text(&mut label, "?"),
                    (Some(spell), Some(power)) => format_text(
                        &mut label,
                        &mut scratch,
                        format_args!("{}", spell.cost_at(power)),
                    ),
                    _ => set_text(&mut label, ""),
                }
                None
            }
            Caption::ItemSource => {
                set_text(
                    &mut label,
                    if view.source_list == SourceList::Pool {
                        "Party pool"
                    } else {
                        strings.get(0x77a)
                    },
                );
                None
            }
            Caption::Row { cost } => {
                if let Some((offer, hovered)) = rows
                    .get(parent.parent())
                    .ok()
                    .and_then(|(row, _, hovered)| Some((at(row.0 + offset)?, hovered.get())))
                {
                    if !cost {
                        Sources::label(offer, &mut label, &mut scratch);
                    } else if !using_items {
                        format_text(&mut label, &mut scratch, format_args!("{}", offer.spell.cost));
                    } else {
                        set_text(&mut label, "");
                    }
                    palette(hovered, offer)
                } else {
                    set_text(&mut label, "");
                    None
                }
            }
        };
        if label.palette.as_ref() != colour {
            label.palette = colour.cloned();
        }
    }
    // Pips: as many lit as the chosen power, rated by failure chance;
    // auto pips only where retail offers them.
    if !using_items {
        let failure = spell
            .and_then(|spell| figures.get(view.caster).ok().map(|trained| (trained, spell)))
            .map(|(trained, spell)| trained.failure_for(spell, trained.level(spell)));
        let affordable = selected.map_or(0, |offer| offer.affordable);
        let mode = spell.map(|spell| spell.power);
        for (pip, hovered, mut picture, mut visibility) in &mut pips {
            let index = pip.0 as usize;
            let shown = match (pip.0, mode) {
                (7, Some(PowerChoice::ChosenOrRepeat)) => context != UseContext::Combat,
                (8, Some(PowerChoice::Maximum)) => true,
                (7 | 8, _) => false,
                _ => true,
            };
            visibility.set_if_neq(visible_if(shown));
            let frame = match spell {
                Some(_) if pip.0 >= 7 || pip.0 < affordable => {
                    let rated = if pip.0 >= 7 {
                        0
                    } else {
                        rating(failure.as_ref().map_or(0, |failure| failure(pip.0 + 1)))
                    };
                    let lit = match power {
                        Some(AUTO_POWER) => pip.0 >= 7,
                        Some(power) => pip.0 < 7 && pip.0 < power,
                        None => false,
                    };
                    let base = (index + rated * 9) * 6;
                    match (lit, hovered.get()) {
                        (true, true) => base + 4,
                        (true, false) => base + 2,
                        (false, true) => base + 1,
                        (false, false) => base,
                    }
                }
                _ => index * 6 + 3,
            };
            if picture.frame != frame {
                picture.frame = frame;
            }
        }
    } else {
        let icon = selected
            .and_then(|offer| offer.item.map(|(definition, ..)| definition))
            .or_else(|| {
                view.choice
                    .and_then(|choice| choice.source.item())
                    .and_then(|item| sources.held.definition(item))
            });
        for (mut picture, mut visibility) in &mut items_shown {
            visibility.set_if_neq(visible_if(icon.is_some()));
            if let Some(definition) = icon {
                show_retail_sheet(&mut picture, &assets, &definition.image);
            }
        }
    }
    Ok(())
}

/// Commit once the source, its power and its target are all chosen. A
/// spell that casts only at its maximum, or at one fixed power, takes that
/// power as soon as it is chosen (retail `SC:990-1002`).
pub(super) fn commit_magic_choice(
    mut commands: Commands,
    view: Single<(Entity, &MagicView, Option<&CastsAt>)>,
    (party, held): (
        Single<(Entity, &avian3d::prelude::Position, &PartyBody), With<PartyRoster>>,
        Items,
    ),
    learned: SpellSources,
    conversations: Query<crate::game::npcs::conversation::DialogueReadOnly>,
    actors: crate::game::npcs::access::NpcActors,
    occasion: Occasion,
    mut requests: MessageWriter<MagicRequest>,
) -> Result {
    let (root, view, target) = *view;
    let Some(DraftCast { source, power, member }) = view.choice else { return Ok(()) };
    let Some(spell) = learned.spell(source) else { return Ok(()) };
    let power = match (view.items(), power, spell.power) {
        (true, ..) | (false, None, PowerChoice::Fixed) => 1,
        (false, None, PowerChoice::Maximum) => AUTO_POWER,
        (false, Some(power), _) => power,
        _ => return Ok(()),
    };
    if !fits(target, &occasion) {
        return Ok(());
    }
    let aim = if let Some(&CastsAt(entity)) = target {
        if occasion.at_device(entity) {
            Aim::Device(entity)
        } else {
            let conversation = conversations.get(entity)?;
            let Some(body) = actors.active_body(conversation.conversation.actor) else {
                return Ok(());
            };
            Aim::Body(body)
        }
    } else {
        match spell.targeting {
            Targeting::Point => {
                // On the ground ahead of the party, as far as the spell
                // reaches (ten metres at most).
                let (_, position, body) = *party;
                let feet = PartyBody::feet(position);
                Aim::Point(feet + body.forward() * spell.reach.metres().min(10.0))
            }
            Targeting::Item => match held.held(party.0) {
                Some(item) => Aim::Item(item),
                None => return Ok(()),
            },
            Targeting::Ally => match member {
                Some(member) => Aim::Body(member),
                None => return Ok(()),
            },
            // The game picks the monster ahead when the spell is cast.
            Targeting::Enemy | Targeting::EnemyGroup | Targeting::Cone | Targeting::Radius => {
                Aim::Ahead
            }
            _ => Aim::Body(view.caster),
        }
    };
    let choice = MagicChoice { castable: source, power, aim };
    requests.write(MagicRequest { caster: view.caster, choice });
    commands.entity(root).despawn();
    Ok(())
}

fn toggle_pool(_: On<Activate>, mut view: Single<&mut MagicView>) {
    view.source_list = match view.source_list {
        SourceList::Carried => SourceList::Pool,
        SourceList::Pool => SourceList::Carried,
        SourceList::Learned(_) => return,
    };
    view.choice = None;
}

fn choose_realm(
    click: On<Activate>,
    realms: Query<&RealmButton>,
    mut view: Single<&mut MagicView>,
) -> Result {
    let realm = realms.get(click.entity)?;
    if let SourceList::Learned(selected) = &mut view.source_list {
        *selected = Some(realm.0);
        view.choice = None;
    }
    Ok(())
}

fn choose_row(
    click: On<Activate>,
    rows: Query<&Row>,
    view: Single<(&mut MagicView, Option<&CastsAt>)>,
    sources: Sources,
    occasion: Occasion,
) -> Result {
    let Some(shown) = rows.get(click.entity)?.1 else { return Ok(()) };
    let (mut view, target) = view.into_inner();
    let context = occasion.context();
    let member = sources.members.get(view.caster)?;
    let there = match (view.source_list, shown) {
        (SourceList::Pool, Source::Item(item)) => sources.held.pool(*sources.party).contains(&item),
        (SourceList::Carried, Source::Item(item)) => sources.held.bearer(item) == Some(view.caster),
        (SourceList::Learned(_), Source::Learned(id)) => member.5.0.contains(&id),
        _ => false,
    };
    if there
        && fits(target, &occasion)
        && sources
            .offer(&view, shown, context, member)
            .is_some_and(|offer| offer.state == OfferState::Ready)
    {
        view.choice = Some(DraftCast { source: shown, power: None, member: None });
    }
    Ok(())
}

fn choose_power(
    click: On<Activate>,
    pips: Query<&Pip>,
    mut view: Single<&mut MagicView>,
) -> Result {
    let pip = pips.get(click.entity)?;
    let Some(choice) = &mut view.choice else { return Ok(()) };
    let power = if pip.0 >= 7 { AUTO_POWER } else { (pip.0 + 1).min(MAX_POWER) };
    // Clicking the lit pip again takes the choice back.
    choice.power = if choice.power == Some(power) { None } else { Some(power) };
    Ok(())
}

fn cancel_view(_: On<Activate>, views: Query<Entity, With<MagicView>>, mut commands: Commands) {
    for view in &views {
        commands.entity(view).despawn();
    }
}
