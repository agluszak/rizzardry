//! Native dialogue widgets. All selected rows and quotes are drafts; gameplay
//! resolves item/stock identities again when a confirmation executes.
mod layout;
mod quantity;
mod speech;
mod trade_view;
mod transcript;
use super::main_screen::SelectedMember;
use super::retail_controls::{ControlSkin, FocusRing, set_enabled};
use super::screen_art::{BitmapInk, BitmapText, BitmapWrap, Picture, absolute};
use crate::content::npcs::TopicCategory;
use crate::content::{items::EquipClass, ui::SpriteSheet};
use crate::game::data::Catalogs;
use crate::game::npcs::{
    Npc,
    conversation::*,
    story::StoryFacts,
    trade::{self, TradeSource},
};
use crate::game::{inventory::PartyInventory, party::roster::PartyRoster};
use bevy::ui::{InteractionDisabled, ScrollPosition};
use bevy::{
    input::keyboard::{Key, KeyboardInput},
    input_focus::{
        FocusCause, FocusedInput, InputFocus,
        tab_navigation::{TabGroup, TabIndex},
    },
    prelude::*,
    text::EditableText,
    ui_widgets::{Activate, Button, ScrollArea, TextInput},
};
use layout::{build, label, paint_wells};
use trade_view::{GiftGold, gift_amount, sync_trade_rows};
use transcript::{scroll_to_newest, sync_transcript};
#[derive(Component)]
#[relationship(relationship_target = ConversationViews)]
struct ConversationView(pub Entity);
#[derive(Component)]
#[relationship_target(relationship = ConversationView, linked_spawn)]
struct ConversationViews(Vec<Entity>);
#[derive(Component, Default)]
struct DialogueState {
    selection: Option<Selection>,
    mode: Mode,
    pool: bool,
    category: Option<TopicCategory>,
    alphabetical: bool,
    item_group: Option<ItemGroup>,
    usability: Option<bool>,
}
impl DialogueState {
    fn quote(&self) -> Option<TradeQuote> {
        match self.selection? {
            Selection::Priced(quote) => Some(quote),
            Selection::Gift(_) | Selection::Refused(_) => None,
        }
    }

    fn set_mode(&mut self, mode: Mode) {
        if self.mode != mode {
            self.mode = mode;
            self.selection = None;
        }
    }
}
/// The item picked in the trade layout, not yet committed.
#[derive(Clone, Copy)]
enum Selection {
    /// One of the item, to give: a gift has no price.
    Gift(Entity),
    Priced(TradeQuote),
    /// The trade the pick asked for is unavailable.
    Refused(trade::TradeError),
}
impl Selection {
    fn source(self) -> Option<TradeSource> {
        match self {
            Selection::Gift(item) => Some(TradeSource::Party(item)),
            Selection::Priced(quote) => Some(quote.offer.source),
            Selection::Refused(_) => None,
        }
    }
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Talk,
    Buy,
    Sell,
    /// Hand the NPC an item from a member's pack or the party's items.
    Give,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemGroup {
    Hand,
    Body,
    Accessory,
    Other,
}
impl ItemGroup {
    fn of(class: EquipClass) -> Self {
        match class {
            EquipClass::ShortWeapon
            | EquipClass::ExtendedWeapon
            | EquipClass::ThrownWeapon
            | EquipClass::RangedWeapon
            | EquipClass::Ammunition
            | EquipClass::Shield
            | EquipClass::Dagger
            | EquipClass::LongSword
            | EquipClass::Bipennis
            | EquipClass::BattleAxe
            | EquipClass::Flail
            | EquipClass::Mace => Self::Hand,
            EquipClass::Head
            | EquipClass::Torso
            | EquipClass::Hands
            | EquipClass::Legs
            | EquipClass::Feet => Self::Body,
            EquipClass::Misc | EquipClass::Cloak => Self::Accessory,
            _ => Self::Other,
        }
    }
}
#[derive(Component, Clone, Copy)]
enum DialogueButton {
    Approach(Approach),
    Trade,
    Mode(Mode),
    Pool(bool),
    Category(Option<TopicCategory>),
    Sort,
    Group(ItemGroup),
    Usable(bool),
    Magic,
    Invite,
    Attack,
    Leave,
    Placeholder,
}
#[derive(Component)]
struct ModePanel(bool);
/// The topic menu of an NPC not yet friendly, shown instead of the talk panel.
#[derive(Component)]
struct MenuPanel;
#[derive(Component)]
struct ModeFocus(bool);
#[derive(Component)]
struct BubbleEdge;
#[derive(Component)]
struct TopicChrome;
#[derive(Component)]
enum Caption {
    Name,
    Gold,
    Quote,
    TradeAction,
}
#[derive(Component)]
struct TopicList;
/// A topic available for the textbox.
#[derive(Component)]
struct TopicRow(String);

#[derive(Component)]
struct QuoteBubble;
#[derive(Component)]
struct ItemPreview;
#[derive(Component)]
struct Confirm;
#[derive(Component)]
struct QuantityControl;
#[derive(Component)]
struct TradePrice;
#[derive(Component)]
struct TradeCount;
#[derive(Component)]
struct RadioMark;
/// A text button's authored chrome is separate from its hit rectangle.
#[derive(Component)]
struct WellChrome {
    size: Vec2,
    hover: usize,
    pressed: usize,
    pressed_hover: usize,
}

#[derive(Component)]
struct Summary;
#[derive(Component)]
struct TranscriptRow;
#[derive(Component)]
struct ScrollToNewest;
#[derive(Component)]
struct Offer;
#[derive(Component, PartialEq)]
struct Choices {
    font: Handle<SpriteSheet>,
}
#[derive(Component, Default)]
struct ChoiceOverlay;
#[derive(Component)]
struct ChoiceCaption(bool);
#[derive(Component)]
struct Choice(usize);

#[derive(Component)]
pub(crate) struct TopicInput;
#[derive(Component)]
enum SubmitTopic {
    Ask,
    /// Ask where what was typed is.
    Where,
    Edit(NotebookEdit),
}
#[derive(Component)]
struct TradeList;
/// The stock or party item offered in a trade row.
#[derive(Component, Clone, Copy, PartialEq)]
struct TradeRow {
    source: TradeSource,
    quantity: u32,
}

pub struct ConversationViewPlugin;
impl Plugin for ConversationViewPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(speech::plugin)
            .add_observer(create_view)
            .add_observer(close_views)
            .add_observer(activate_row)
            .add_observer(activate_control)
            .add_systems(
                Update,
                (
                    (
                        project_text,
                        project_modes,
                        sync_choices,
                        sync_trade_rows,
                        sync_topic_rows,
                        sync_transcript,
                    ),
                    (sync_bubble_geometry, sync_topic_geometry, route_mode_focus, paint_wells),
                )
                    .chain(),
            )
            .add_systems(
                PostUpdate,
                (
                    submit_topic.after(bevy::text::EditableTextSystems),
                    colour_selections,
                    paint_topic_text.before(super::screen_art::render_text),
                    scroll_to_newest.after(bevy::ui::UiSystems::Layout),
                    quantity::sync.after(bevy::text::EditableTextSystems),
                ),
            );
    }
}
#[derive(Component)]
struct TopicRows;

fn select(world: &mut World, view: Entity, source: TradeSource, quantity: u32) {
    let session = world.get::<ConversationView>(view).unwrap().0;
    let selection = match source {
        TradeSource::Party(item)
            if world.get::<DialogueState>(view).unwrap().mode == Mode::Give =>
        {
            Selection::Gift(item)
        }
        source => {
            match world.run_system_cached_with(quote_trade, (session, source, quantity)).unwrap() {
                Ok(quote) => Selection::Priced(quote),
                Err(error) => Selection::Refused(error),
            }
        }
    };
    world.get_mut::<DialogueState>(view).unwrap().selection = Some(selection);
}
/// The dialogue view of the open conversation.
#[derive(bevy::ecs::system::SystemParam)]
struct ViewScope<'w, 's> {
    view: Single<'w, 's, (Entity, &'static ConversationView, &'static DialogueState)>,
    parents: Query<'w, 's, &'static ChildOf>,
}
impl ViewScope<'_, '_> {
    /// Whether the entity is part of the view.
    fn contains(&self, entity: Entity) -> bool {
        entity == self.root() || self.parents.iter_ancestors(entity).any(|a| a == self.root())
    }
    fn root(&self) -> Entity {
        self.view.0
    }
    fn session(&self) -> Entity {
        self.view.1.0
    }
    fn state(&self) -> &DialogueState {
        self.view.2
    }
}
/// A dialogue the party has left plays out without its view.
fn close_views(event: On<Add<Closing>>, mut commands: Commands, views: Query<&ConversationViews>) {
    if let Ok(views) = views.get(event.entity) {
        for &view in &views.0 {
            commands.entity(view).despawn();
        }
    }
}
fn create_view(event: On<Add<Conversation>>, mut commands: Commands) {
    let session = event.entity;
    commands.queue(move |world: &mut World| {
        if world.get::<Conversation>(session).is_some()
            && world.get::<crate::game::npcs::conversation::Closing>(session).is_none()
        {
            build(world, session);
        }
    });
}
fn advance_bubble(
    _: On<Activate>,
    views: ViewScope,
    speaking: Query<&Speaking>,
    mut commands: Commands,
) {
    if let Ok(speaking) = speaking.get(views.session()) {
        commands.trigger(Spoken { speech: speaking.line() });
    }
}

fn project_text(
    views: ViewScope,
    sessions: Query<&Conversation>,
    (speaking, speech): (Query<&Speaking>, Query<&ConversationSpeech>),
    npcs: Query<&crate::game::npcs::ActorId>,
    catalogs: If<Res<Catalogs>>,
    purse: Option<Single<&PartyInventory, With<crate::game::party::roster::Party>>>,
    mut labels: Query<(&Caption, &mut BitmapText)>,
) {
    for (caption, mut text) in &mut labels {
        let session = views.session();
        let (state, c) = (views.state(), sessions.get(session).unwrap());
        let value = match caption {
            Caption::Name => match state.mode {
                Mode::Talk => catalogs.npcs[npcs.get(c.actor).unwrap().npc()].source_name.clone(),
                Mode::Buy => "Buy".into(),
                Mode::Sell => "Sell".into(),
                Mode::Give => "Give".into(),
            },
            Caption::Gold => purse.as_ref().map(|p| format!("{}g", p.gold)).unwrap_or_default(),
            Caption::TradeAction => match state.mode {
                Mode::Buy => "Buy",
                Mode::Give => "Give",
                _ => "Sell",
            }
            .into(),
            Caption::Quote => {
                let line = speaking.get(session).ok().and_then(|s| speech.get(s.line()).ok());
                line.map(|line| line.text.clone()).unwrap_or_default()
            }
        };
        if text.value != value {
            text.value = value;
        }
    }
}
fn project_modes(
    views: ViewScope,
    mut commands: Commands,
    (sessions, speaking): (Query<&Conversation>, Query<(), With<Speaking>>),
    npcs: Query<(&crate::game::npcs::ActorId, &Npc)>,
    catalogs: If<Res<Catalogs>>,
    clock: Res<crate::game::time::GameClock>,
    mut panels: Query<
        (&mut Node, Option<&ModePanel>, Has<QuoteBubble>, Has<MenuPanel>),
        Or<(With<ModePanel>, With<QuoteBubble>, With<MenuPanel>)>,
    >,
    controls: Query<(Entity, &DialogueButton, Has<InteractionDisabled>, Has<bevy::ui::Selected>)>,
) {
    let session = views.session();
    let (state, c) = (views.state(), sessions.get(session).unwrap());
    for (mut node, panel, bubble, menu) in &mut panels {
        let visible = if bubble {
            state.mode == Mode::Talk && speaking.contains(session)
        } else if menu {
            state.mode == Mode::Talk && c.menu
        } else {
            panel.is_some_and(|p| p.0 == (state.mode != Mode::Talk))
                && !(c.menu && state.mode == Mode::Talk)
        };
        crate::presentation::screen_art::display_if(&mut node, visible);
    }
    let Ok((id, npc)) = npcs.get(c.actor) else { return };
    let merchant = catalogs.npcs[id.npc()].owns_stock;
    for (entity, button, disabled, was_selected) in &controls {
        use DialogueButton::*;
        let enabled = match *button {
            Approach(approach) => approach_ready(
                match approach {
                    self::Approach::Charm => npc.charmed_at,
                    self::Approach::SmallTalk => npc.small_talk_at,
                },
                clock.ms,
            ),
            Mode(self::Mode::Buy | self::Mode::Sell) => merchant,
            Pool(_) => matches!(state.mode, self::Mode::Sell | self::Mode::Give),
            Placeholder => false,
            _ => true,
        };
        let selected = match *button {
            Mode(mode) => state.mode == mode,
            Pool(pool) => state.pool == pool,
            Category(category) => state.category == category,
            Sort => state.alphabetical,
            Group(group) => state.item_group == Some(group),
            Usable(party) => state.usability == Some(party),
            _ => false,
        };
        set_enabled(&mut commands, entity, enabled, disabled);
        crate::presentation::retail_controls::set_selected(
            &mut commands,
            entity,
            selected,
            was_selected,
        );
    }
}

fn activate_control(
    event: On<Activate>,
    buttons: Query<&DialogueButton, Without<InteractionDisabled>>,
    view: Single<(&ConversationView, &mut DialogueState)>,
    sessions: Query<crate::game::npcs::conversation::DialogueReadOnly>,
    npcs: Query<&crate::game::npcs::ActorId>,
    catalogs: Res<Catalogs>,
    selected: Res<SelectedMember>,
    roster: Single<&PartyRoster>,
    art: Res<crate::presentation::main_screen::magic_view::MagicViewArt>,
    mut commands: Commands,
) -> Result {
    let Ok(&button) = buttons.get(event.entity) else { return Ok(()) };
    let (&ConversationView(conversation), mut state) = view.into_inner();
    match button {
        DialogueButton::Approach(approach) => commands.trigger(Sway { conversation, approach }),
        DialogueButton::Trade => {
            let talk = sessions.get(conversation)?;
            let merchant = catalogs.npcs[npcs.get(talk.conversation.actor)?.npc()].owns_stock;
            state.set_mode(if merchant { Mode::Buy } else { Mode::Give });
        }
        DialogueButton::Mode(mode) => state.set_mode(mode),
        DialogueButton::Pool(pool) => {
            if state.pool != pool {
                state.pool = pool;
                state.selection = None;
            }
        }
        DialogueButton::Category(category) => state.category = category,
        DialogueButton::Sort => state.alphabetical = !state.alphabetical,
        DialogueButton::Group(group) => {
            state.item_group = (state.item_group != Some(group)).then_some(group);
            state.selection = None;
        }
        DialogueButton::Usable(party) => {
            state.usability = (state.usability != Some(party)).then_some(party);
            state.selection = None;
        }
        DialogueButton::Magic => {
            if sessions.get(conversation)?.idle()
                && let Some(caster) = selected.member(&roster)
            {
                use crate::presentation::main_screen::magic_view::{self, ViewTarget};
                magic_view::open(
                    &mut commands,
                    &art,
                    caster,
                    false,
                    Some(ViewTarget::Conversation(conversation)),
                );
            }
        }
        DialogueButton::Invite => commands.trigger(Invite { conversation }),
        DialogueButton::Attack => commands.trigger(Attack { conversation }),
        DialogueButton::Leave => commands.trigger(Leave { conversation }),
        DialogueButton::Placeholder => {}
    }
    Ok(())
}

fn colour_selections(
    views: ViewScope,
    controls: Query<(Has<bevy::ui::Selected>, Has<InteractionDisabled>), With<Button>>,
    mut labels: Query<(Entity, &ChildOf, &mut ImageNode), With<BitmapText>>,
) {
    for (entity, parent, mut image) in &mut labels {
        if !views.contains(entity) {
            continue;
        }
        if let Ok((selected, disabled)) = controls.get(parent.parent()) {
            let color = if disabled {
                Color::srgb(0.5, 0.5, 0.5)
            } else if selected {
                Color::srgb(1., 0.9, 0.4)
            } else {
                Color::WHITE
            };
            let color = color.with_alpha(image.color.alpha());
            if image.color != color {
                image.color = color;
            }
        }
    }
}
/// DialogTextEntry uses brown keywords, white selection and yellow hover.
fn paint_topic_text(
    views: ViewScope,
    assets: Res<AssetServer>,
    rows: Query<(&TopicRow, &bevy::picking::hover::Hovered, &Children)>,
    sessions: Query<&Conversation>,
    inputs: Query<(Entity, &EditableText), With<TopicInput>>,
    mut texts: Query<&mut BitmapText>,
) {
    for (row, hovered, children) in &rows {
        let session = views.session();
        let selected = inputs
            .iter()
            .any(|(_input, text)| text.value().to_string().eq_ignore_ascii_case(&row.0));
        let name = if hovered.0 {
            "paletteyellow"
        } else if sessions
            .get(session)
            .is_ok_and(|c| c.learned_topics.contains(&row.0.to_ascii_lowercase()))
        {
            "palettegreen"
        } else if selected {
            "palettewhite"
        } else {
            "palettebrown"
        };
        let palette = Some(assets.load(format!("retail://data/fonts/{name}.sti")));
        for child in children.iter() {
            if let Ok(mut text) = texts.get_mut(child)
                && text.palette != palette
            {
                text.palette = palette.clone();
            }
        }
    }
}
fn route_mode_focus(
    views: ViewScope,
    panels: Query<&ModePanel>,
    targets: Query<(Entity, &ModeFocus)>,
    mut focus: ResMut<InputFocus>,
) {
    let Some(focused) = focus.get() else { return };
    let state = views.state();
    if views
        .parents
        .iter_ancestors(focused)
        .any(|p| panels.get(p).is_ok_and(|p| p.0 != (state.mode != Mode::Talk)))
        && let Some((target, _)) = targets.iter().find(|(_, f)| f.0 == (state.mode != Mode::Talk))
    {
        focus.set(target, FocusCause::Navigated);
    }
}

fn row_button(
    commands: &mut Commands,
    parent: Entity,
    font: Handle<SpriteSheet>,
    value: String,
) -> (Entity, Entity) {
    let entity = commands
        .spawn((
            Button,
            FocusRing,
            TabIndex(0),
            Node { min_height: px(12), flex_shrink: 0., ..default() },
            ChildOf(parent),
        ))
        .id();
    let text = commands
        .spawn((
            BitmapText { font, value, ..default() },
            Node { position_type: PositionType::Relative, flex_shrink: 0., ..default() },
            Pickable::IGNORE,
            ChildOf(entity),
        ))
        .id();
    (entity, text)
}
fn activate_row(
    event: On<Activate>,
    choices: Query<&Choice>,
    questions: Query<&Asked>,
    rows: Query<&TradeRow>,
    topics: Query<&TopicRow>,
    views: Query<(Entity, &ConversationView)>,
    mut inputs: Query<&mut EditableText, With<TopicInput>>,
    mut commands: Commands,
) {
    let Ok((root, view)) = views.single() else { return };
    if let Ok(choice) = choices.get(event.entity) {
        let reply = match questions.get(view.0) {
            Ok(Asked::Options { words, typed: false, .. }) => {
                let Some(word) = words.get(choice.0) else { return };
                Reply::Word(word.clone())
            }
            Ok(Asked::Price { .. } | Asked::GiveAll { .. } | Asked::Attack) if choice.0 < 2 => {
                Reply::Accept(choice.0 == 0)
            }
            _ => return,
        };
        commands.trigger(crate::game::npcs::conversation::Answer { conversation: view.0, reply });
    } else if let Ok(&TradeRow { source, quantity }) = rows.get(event.entity) {
        commands.queue(move |world: &mut World| select(world, root, source, quantity));
    } else if let Ok(TopicRow(topic)) = topics.get(event.entity) {
        for mut input in &mut inputs {
            input.clear();
            input.queue_edit(bevy::text::TextEdit::Insert(topic.clone().into()));
        }
    }
}

fn sync_choices(
    views: ViewScope,
    mut commands: Commands,
    sheets: Res<Assets<SpriteSheet>>,
    strings: super::screen_art::GameStrings,
    questions: Query<&Asked>,
    purse: Option<Single<&PartyInventory, With<crate::game::party::roster::Party>>>,
    focus: Res<InputFocus>,
    mut overlays: Query<(Entity, &mut Node), (With<ChoiceOverlay>, Without<Choices>)>,
    mut lists: Query<
        (Entity, &Choices, &ChildOf, &mut Node, Option<&Children>),
        (With<Choices>, Without<ChoiceOverlay>, Without<Choice>),
    >,
    mut choices: Query<(&Choice, &Children, &mut Node), (Without<Choices>, Without<ChoiceOverlay>)>,
    mut labels: Query<(&mut BitmapText, Option<&ChoiceCaption>)>,
) {
    for (list, art, parent, mut node, children) in &mut lists {
        let font = &art.font;
        let string = |id, fallback: &str| {
            strings.table().and_then(|s| s.get(id)).unwrap_or(fallback).to_owned()
        };
        let (_, session) = (views.root(), views.session());
        let asked = questions.get(session).ok();
        let yes_no = match asked {
            Some(Asked::Price { .. }) => [string(0x7df, "Pay"), string(0x7e0, "Decline")],
            _ => ["OK".to_owned(), "Cancel".to_owned()],
        };
        let answers: &[String] = match asked {
            Some(Asked::Options { words, typed: false, .. }) => words,
            Some(Asked::Price { .. } | Asked::GiveAll { .. } | Asked::Attack) => &yes_no,
            _ => &[],
        };
        let Ok((overlay, mut overlay_node)) = overlays.get_mut(parent.parent()) else {
            continue;
        };
        let visible = !answers.is_empty();
        let was_visible = overlay_node.display != Display::None;
        if visible != was_visible {
            overlay_node.display = if visible { Display::Flex } else { Display::None };
            if visible {
                commands.entity(overlay).insert((
                    TabGroup::modal(),
                    bevy::ui_widgets::ModalDialog,
                    crate::presentation::retail_controls::RestoreFocus(focus.get()),
                ));
            } else {
                commands.entity(overlay).remove::<(
                    TabGroup,
                    bevy::ui_widgets::ModalDialog,
                    crate::presentation::retail_controls::RestoreFocus,
                )>();
            }
        }
        let price = matches!(asked, Some(Asked::Price { .. }));
        let button_width = sheets.get(font).map_or(70., |f| {
            answers.iter().map(|t| f.text_width(t)).max().unwrap_or(0) as f32 + 6.
        });
        let width = if price {
            (button_width * 2. + 50.).max(200.)
        } else {
            let width = (button_width + 10.) * answers.len() as f32 + 30.;
            if answers.len() == 2 { width.max(200.) } else { width }
        };
        let layout = absolute(
            Vec2::new((640. - width) / 2., 184.),
            Vec2::new(width, if price { 80. } else { 70. }),
        );
        node.set_if_neq(layout);
        if let Some(children) = children {
            for child in children.iter() {
                if let Ok((mut text, Some(caption))) = labels.get_mut(child) {
                    let value = if caption.0 {
                        if price {
                            format!(
                                "{} {}g",
                                string(0x7e6, "Party gold:"),
                                purse.as_ref().map_or(0, |p| p.gold)
                            )
                        } else {
                            String::new()
                        }
                    } else if let Some(Asked::Price { gold, .. }) = asked {
                        string(0x7e5, "Price: %d gold").replace("%d", &gold.to_string())
                    } else if matches!(asked, Some(Asked::GiveAll { .. })) {
                        string(0x7d6, "Give all your gold?")
                    } else if matches!(asked, Some(Asked::Attack)) {
                        string(0x798, "Attack NPC?")
                    } else {
                        string(0x7e4, "Choose a response")
                    };
                    if text.value != value {
                        text.value = value;
                    }
                    if text.width != width - 20. {
                        text.width = width - 20.;
                    }
                }
            }
        }
        let old: Vec<_> = children
            .into_iter()
            .flatten()
            .filter_map(|e| choices.get(*e).ok().map(|(c, _, _)| (*e, c.0)))
            .collect();
        for (entity, index) in &old {
            if *index >= answers.len() {
                commands.entity(*entity).despawn();
            }
        }
        let left = (width - ((button_width + 10.) * answers.len() as f32 - 10.)) / 2.;
        for (index, label) in answers.iter().enumerate() {
            let mut layout = absolute(
                Vec2::new(
                    left + index as f32 * (button_width + 10.),
                    if price { 30. } else { 35. },
                ),
                Vec2::new(button_width, 20.),
            );
            layout.justify_content = JustifyContent::Center;
            layout.align_items = AlignItems::Center;
            if let Some((entity, _)) = old.iter().find(|(_, i)| *i == index) {
                if let Ok((_, children, mut node)) = choices.get_mut(*entity) {
                    node.set_if_neq(layout);
                    if let Some(child) = children.first()
                        && let Ok((mut text, _)) = labels.get_mut(*child)
                        && text.value != *label
                    {
                        text.value.clone_from(label);
                    }
                }
            } else {
                let (entity, text) = row_button(&mut commands, list, font.clone(), label.clone());
                commands.entity(text).insert(BitmapInk { foreground: 4, shadow: Some(5) });
                commands.entity(entity).insert((Choice(index), layout));
            }
        }
    }
}

/// Keep existing rows (and their focus) by key; the child order follows the projection.
fn reconcile_rows<K: PartialEq, T>(
    commands: &mut Commands,
    parent: Entity,
    children: Option<&Children>,
    rows: &[(K, T)],
    old: impl Fn(Entity) -> Option<K>,
    mut render: impl FnMut(&mut Commands, Option<Entity>, &(K, T)) -> Entity,
) {
    let old: Vec<_> = children.into_iter().flatten().filter_map(|&e| Some((e, old(e)?))).collect();
    for (entity, key) in &old {
        if !rows.iter().any(|(wanted, _)| wanted == key) {
            commands.entity(*entity).despawn();
        }
    }
    let ordered: Vec<_> = rows
        .iter()
        .map(|row| {
            let entity = old.iter().find(|(_, key)| *key == row.0).map(|&(e, _)| e);
            render(commands, entity, row)
        })
        .collect();
    if children.is_none_or(|c| c.iter().ne(ordered.iter().copied())) {
        commands.entity(parent).replace_children(&ordered);
    }
}

fn sync_topic_rows(
    views: ViewScope,
    mut commands: Commands,
    assets: Res<AssetServer>,
    facts: Res<StoryFacts>,
    lists: Query<(Entity, Option<&Children>), With<TopicRows>>,
    rows: Query<&TopicRow>,
) {
    for (list, children) in &lists {
        let state = views.state();
        let mut topics: Vec<_> = facts
            .topics
            .iter()
            .filter(|(c, _)| state.category.is_none_or(|wanted| wanted == *c))
            .map(|(_, t)| (t.as_str(), ()))
            .collect();
        if state.alphabetical {
            topics.sort_by_key(|(t, _)| t.to_lowercase());
        }
        reconcile_rows(
            &mut commands,
            list,
            children,
            &topics,
            |e| rows.get(e).ok().map(|row| row.0.as_str()),
            |commands, existing, &(text, ())| {
                existing.unwrap_or_else(|| {
                    let (entity, _) = row_button(
                        commands,
                        list,
                        assets.load("retail://data/fonts/wiz_text_font.sti"),
                        text.to_owned(),
                    );
                    commands.entity(entity).insert((
                        Node {
                            height: px(12),
                            min_height: px(12),
                            flex_shrink: 0.,
                            align_items: AlignItems::Center,
                            ..default()
                        },
                        TopicRow(text.to_owned()),
                        bevy::picking::hover::Hovered::default(),
                    ));
                    entity
                })
            },
        );
    }
}
fn sync_bubble_geometry(
    mut commands: Commands,
    assets: Res<AssetServer>,
    sheets: Res<Assets<SpriteSheet>>,
    mut bubbles: Query<(Entity, &mut Node, &mut ImageNode, &Children), With<QuoteBubble>>,
    mut labels: Query<(&BitmapText, &mut BitmapWrap, &Caption)>,
    edges: Query<(), With<BubbleEdge>>,
) {
    for (bubble, mut node, mut image, children) in &mut bubbles {
        let Some(text_entity) = children
            .iter()
            .find(|e| labels.get(*e).is_ok_and(|(_, _, c)| matches!(c, Caption::Quote)))
        else {
            continue;
        };
        let Ok((text, mut wrap, _)) = labels.get_mut(text_entity) else { continue };
        let Some(font) = sheets.get(&text.font) else { continue };
        let width = (font.text_width(&text.value) + 24).clamp(25, 280);
        let lines = crate::content::ui::wrapped_lines(&font.frames, &text.value, width - 24, true);
        let height = (lines.len() as u32 * (font.line_height() as u32 + 2) + 22).min(198);
        if node.width == px(width as f32) && node.height == px(height as f32) {
            continue;
        }
        node.left = px(320. - width as f32 / 2.);
        node.width = px(width as f32);
        node.height = px(height as f32);
        node.max_height = px(198);
        image.rect = Some(Rect::new(0., 0., width as f32, height as f32));
        wrap.width = width - 24;
        for child in children {
            if edges.contains(*child) {
                commands.entity(*child).despawn();
            }
        }
        let mut parts = vec![
            (0, Vec2::ZERO),
            (2, Vec2::new(width as f32 - 16., 0.)),
            (5, Vec2::new(0., height as f32 - 16.)),
            (7, Vec2::new(width as f32 - 16., height as f32 - 16.)),
        ];
        for x in (16..width.max(16) - 16).step_by(16) {
            parts.push((1, Vec2::new(x as f32, 0.)));
            parts.push((6, Vec2::new(x as f32, height as f32 - 16.)));
        }
        for y in (16..height.max(16) - 16).step_by(16) {
            parts.push((3, Vec2::new(0., y as f32)));
            parts.push((4, Vec2::new(width as f32 - 8., y as f32)));
        }
        for (frame, at) in parts {
            commands.spawn((
                BubbleEdge,
                Picture {
                    sheet: assets.load("retail://data/npc interaction/npc_popup_edge.sti"),
                    frame,
                    at,
                    bounds: None,
                },
                ChildOf(bubble),
            ));
        }
    }
}
fn sync_topic_geometry(
    mut commands: Commands,
    assets: Res<AssetServer>,
    sheets: Res<Assets<SpriteSheet>>,
    mut panels: Query<(Entity, &mut Node, &Children), (With<TopicList>, Without<TopicRows>)>,
    mut lists: Query<(&mut Node, Option<&Children>), (With<TopicRows>, Without<TopicList>)>,
    chrome: Query<(), With<TopicChrome>>,
    mut arrows: Query<(&ControlSkin, &mut Picture)>,
) {
    let sheet = assets.load::<SpriteSheet>("retail://data/npc interaction/npc_bottompanel.sti");
    let Some((line, margin)) =
        sheets.get(&sheet).and_then(|s| Some((s.frames.get(3)?.height, s.frames.get(4)?.height)))
    else {
        return;
    };
    if line == 0 {
        return;
    }
    for (panel, mut node, children) in &mut panels {
        let Some(list) = children.iter().find(|e| lists.contains(*e)) else { continue };
        let Ok((mut list_node, rows)) = lists.get_mut(list) else { continue };
        let height = (rows.map_or(0, |c| c.len()) as u32 * line).clamp(line.min(255), 255);
        if node.height == px(height as f32) {
            continue;
        }
        node.top = px(301. - height as f32);
        node.height = px(height as f32);
        list_node.top = px(0);
        list_node.width = px(118);
        list_node.height = px(height as f32);
        for child in children {
            if let Ok((skin, mut picture)) = arrows.get_mut(*child) {
                picture.at =
                    Vec2::new(126., height as f32 - 18. + if skin.normal == 20 { 3. } else { 11. });
            }
            if chrome.contains(*child) {
                commands.entity(*child).despawn();
            }
        }
        let mut parts =
            vec![(2, Vec2::new(0., height as f32 - 18.)), (4, Vec2::new(0., -(margin as f32)))];
        for y in (0..height.max(line) - line).step_by(line as usize) {
            parts.push((3, Vec2::new(0., y as f32)));
        }
        for (frame, at) in parts {
            commands.spawn((
                TopicChrome,
                Picture { sheet: sheet.clone(), frame, at, bounds: None },
                ChildOf(panel),
            ));
        }
    }
}

/// Only committed editor text becomes a gameplay request: a topic, the
/// answer to a typed question, or a notebook edit. Normalization and
/// notebook matching belong to the game.
fn submit_topic(
    views: ViewScope,
    mut commands: Commands,
    inputs: Query<(Entity, &EditableText, &SubmitTopic)>,
    questions: Query<&Asked>,
) {
    for (entity, text, submit) in &inputs {
        if !text.pending_edits.is_empty() || text.pending_paste.is_some() {
            continue;
        }
        if !text.is_composing() {
            let session = views.session();
            let text = text.value().to_string();
            match *submit {
                SubmitTopic::Where => {
                    commands.trigger(Ask { conversation: session, text, where_is: true });
                }
                SubmitTopic::Ask => {
                    // A typed answer to a question, or a topic.
                    if let Ok(Asked::Options { typed: true, .. }) = questions.get(session) {
                        let reply = Reply::Word(text);
                        commands.trigger(crate::game::npcs::conversation::Answer {
                            conversation: session,
                            reply,
                        });
                    } else {
                        commands.trigger(Ask { conversation: session, text, where_is: false });
                    }
                }
                SubmitTopic::Edit(edit) => {
                    commands.trigger(EditNotebook { edit, text });
                }
            }
        }
        commands.entity(entity).remove::<SubmitTopic>();
    }
}
