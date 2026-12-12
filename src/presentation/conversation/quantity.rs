//! Retail split-item presentation. This edits a quote, never inventory itself.
use super::*;
use crate::game::npcs::trade;
use bevy::text::{EditableTextFilter, TextEdit};
use bevy::ui_widgets::ModalDialog;

#[derive(Component)]
pub(super) struct Draft {
    view: Entity,
    conversation: Entity,
    source: TradeSource,
}
#[derive(Component)]
pub(super) struct Count;
#[derive(Component)]
pub(super) enum Figure {
    Remaining,
    Price(bool),
    Weight(bool),
}
#[derive(Component)]
pub(super) enum Control {
    Accept,
    Adjust(i32),
}

fn count(input: &EditableText) -> Option<u32> {
    (!input.is_composing()).then(|| input.value().to_string().parse().ok()).flatten()
}

fn input(world: &World, panel: Entity) -> Option<Entity> {
    world.get::<Children>(panel)?.iter().find(|&e| world.get::<Count>(e).is_some())
}

fn split_quote(
    In((conversation, source, quantity)): In<(Entity, TradeSource, u32)>,
    talks: Query<DialogueReadOnly>,
    market: trade::Pricing,
) -> Option<(TradeQuote, crate::content::items::ItemId, u32)> {
    let talk = talks.get(conversation).ok()?;
    if !talk.idle() {
        return None;
    }
    let (offer, item, maximum, _) =
        market.quote_split(talk.conversation.actor, source, quantity).ok()?;
    Some((TradeQuote { conversation, offer }, item, maximum))
}

pub(super) fn open(world: &mut World, view: Entity, canvas: Entity) {
    if world.query::<&Draft>().iter(world).any(|d| d.view == view) {
        return;
    }
    let Some(q) = world.get::<DialogueState>(view).and_then(|s| s.quote()) else { return };
    let Some((_, item, maximum)) = world
        .run_system_cached_with(split_quote, (q.conversation, q.offer.source, q.offer.quantity))
        .ok()
        .flatten()
    else {
        return;
    };
    let item = &world.resource::<crate::game::data::Catalogs>().items[item];
    if maximum < 2 || item.class == EquipClass::Ammunition {
        return;
    }
    let (name, image, class, generic) =
        (item.name.clone(), item.image.clone(), item.class, item.kind_name.clone());
    let assets = world.resource::<AssetServer>().clone();
    let previous_focus = world.resource::<InputFocus>().get();
    let overlay = world
        .spawn((
            absolute(Vec2::ZERO, Vec2::new(640., 480.)),
            GlobalZIndex(100),
            Pickable::default(),
            TabGroup::modal(),
            ModalDialog,
            crate::presentation::retail_controls::RestoreFocus(previous_focus),
            ChildOf(canvas),
        ))
        .id();
    let panel = world
        .spawn((
            Draft { view, conversation: q.conversation, source: q.offer.source },
            absolute(Vec2::new(161., 148.), Vec2::new(322., 189.)),
            ChildOf(overlay),
        ))
        .id();
    world.spawn((
        Picture {
            sheet: assets.load("retail://data/dialogs/popup_splititem.sti"),
            frame: 0,
            at: Vec2::ZERO,
            bounds: None,
        },
        ChildOf(panel),
    ));
    world.spawn((
        Picture {
            sheet: assets.load(crate::content::paths::retail(&image)),
            frame: 0,
            at: Vec2::new(24., 14.),
            bounds: None,
        },
        ChildOf(panel),
    ));
    label(world, panel, &name, Vec2::new(72., 15.), 226.);
    let class_name = world
        .get_resource::<crate::game::data::Catalogs>()
        .and_then(|c| c.strings.get(1087 + u8::from(class) as usize))
        .unwrap_or("")
        .to_owned();
    label(world, panel, "Type", Vec2::new(72., 35.), 53.);
    let mut description = format!("{class_name} ({generic})");
    let font = assets.load::<SpriteSheet>("retail://data/fonts/wiz_text_font.sti");
    if let Some(font) = world.resource::<Assets<SpriteSheet>>().get(&font) {
        while font.text_width(&description) > 169 {
            description.pop();
        }
    }
    label(world, panel, &description, Vec2::new(129., 35.), 169.);
    for (y, remaining) in [(53., true), (131., false)] {
        label(world, panel, "Weight", Vec2::new(72., y), 53.);
        label(world, panel, "Value", Vec2::new(187., y), 53.);
        for (x, figure) in [(129., Figure::Weight(remaining)), (244., Figure::Price(remaining))] {
            let text = label(world, panel, "", Vec2::new(x, y), 54.);
            world.entity_mut(text).insert(figure);
        }
    }
    let buying = matches!(q.offer.source, TradeSource::Stock(_));
    label(
        world,
        panel,
        if buying { "Items in Stock" } else { "Items To Keep" },
        Vec2::new(72., 73.),
        110.,
    );
    label(
        world,
        panel,
        if buying { "Items to Buy" } else { "Items to Sell" },
        Vec2::new(72., 111.),
        110.,
    );
    let remaining = label(world, panel, "", Vec2::new(188., 73.), 51.);
    world.entity_mut(remaining).insert(Figure::Remaining);
    for at in [
        Vec2::new(188., 73.),
        Vec2::new(188., 111.),
        Vec2::new(244., 131.),
        Vec2::new(244., 53.),
        Vec2::new(129., 53.),
        Vec2::new(129., 131.),
    ] {
        world.spawn((
            Picture {
                sheet: assets.load("retail://data/dialogs/popup_splititem.sti"),
                frame: 3,
                at,
                bounds: None,
            },
            ChildOf(panel),
        ));
    }
    world.spawn((
        Count,
        TextInput,
        TextLayout::no_wrap(),
        TabIndex(0),
        EditableText {
            max_characters: Some(5),
            allow_newlines: false,
            ..EditableText::new(q.offer.quantity.to_string())
        },
        EditableTextFilter::new(|c| c.is_ascii_digit()),
        TextFont {
            font: assets.load("retail://data/fonts/wiz_text_font.sti#font").into(),
            font_size: 11.0.into(),
            ..default()
        },
        TextColor(Color::WHITE),
        absolute(Vec2::new(189., 112.), Vec2::new(49., 12.)),
        ZIndex(1),
        ChildOf(panel),
    ));
    for (at, first, delta, answer) in [
        (Vec2::new(217., 90.), 9, -1, None),
        (Vec2::new(190., 90.), 4, 1, None),
        (Vec2::new(237., 149.), 0, 0, Some(true)),
        (Vec2::new(273., 149.), 5, 0, Some(false)),
    ] {
        let path = if answer.is_some() { "popup_confirmationbuttons" } else { "popup_splititem" };
        let button = world
            .spawn((
                Button,
                FocusRing,
                TabIndex(0),
                Pickable::default(),
                Picture {
                    sheet: assets.load(format!("retail://data/dialogs/{path}.sti")),
                    frame: first,
                    at,
                    bounds: Some(first),
                },
                ControlSkin::new(first, first + 1, first + 4, first + 2, first + 3),
                ChildOf(panel),
            ))
            .observe(move |_: On<Activate>, mut commands: Commands| {
                commands.queue(move |world: &mut World| {
                    if let Some(accept) = answer {
                        finish(world, panel, accept);
                    } else if let Some(mut input) =
                        input(world, panel).and_then(|e| world.get_mut::<EditableText>(e))
                    {
                        let n = (i64::from(count(&input).unwrap_or(1)) + i64::from(delta)).max(1);
                        input.clear();
                        input.queue_edit(TextEdit::Insert(n.to_string().into()));
                    }
                });
            })
            .id();
        if answer == Some(true) {
            world.entity_mut(button).insert(Control::Accept);
        } else if answer.is_none() {
            world.entity_mut(button).insert(Control::Adjust(delta));
        }
    }
    let children: Vec<_> = world.get::<Children>(panel).into_iter().flatten().copied().collect();
    for child in children {
        let right = world.get::<Figure>(child).is_some();
        if let Some(mut text) = world.get_mut::<BitmapText>(child) {
            text.justify =
                if right { bevy::text::Justify::Right } else { bevy::text::Justify::Center };
            world.entity_mut(child).insert(ZIndex(1));
        }
    }
    world.entity_mut(overlay).observe(
        move |mut event: On<FocusedInput<KeyboardInput>>, mut commands: Commands| {
            if event.input.state.is_pressed()
                && matches!(event.input.logical_key, Key::Escape | Key::Enter)
            {
                event.propagate(false);
                let accept = event.input.logical_key == Key::Enter;
                commands.queue(move |world: &mut World| finish(world, panel, accept));
            }
        },
    );
}

fn finish(world: &mut World, panel: Entity, accept: bool) {
    let Some(d) = world.get::<Draft>(panel) else { return };
    let Some(overlay) = world.get::<ChildOf>(panel).map(ChildOf::parent) else { return };
    if accept {
        let (view, conversation, source) = (d.view, d.conversation, d.source);
        let Some(n) = input(world, panel).and_then(|e| count(world.get::<EditableText>(e)?)) else {
            return;
        };
        let Some((quote, ..)) =
            world.run_system_cached_with(split_quote, (conversation, source, n)).ok().flatten()
        else {
            return;
        };
        if matches!(source, TradeSource::Stock(_)) {
            let party = crate::game::party::roster::the_party(world);
            if world.get::<PartyInventory>(party).is_none_or(|p| p.gold < quote.offer.gold) {
                return;
            }
        }
        if let Some(mut state) = world.get_mut::<DialogueState>(view) {
            state.selection = Some(Selection::Priced(quote));
        }
    }
    world.despawn(overlay);
}
pub(super) fn sync(
    mut commands: Commands,
    drafts: Query<(Entity, &Draft, &ChildOf)>,
    sessions: Query<DialogueReadOnly>,
    inputs: Query<&EditableText, With<Count>>,
    children: Query<&Children>,
    buttons: Query<(&Control, Has<InteractionDisabled>)>,
    purse: Option<Single<&PartyInventory, With<crate::game::party::roster::Party>>>,
    market: trade::Pricing,
    content: Res<crate::game::data::Catalogs>,
    mut labels: Query<(&mut BitmapText, &Figure)>,
) {
    for (panel, d, parent) in &drafts {
        let Some(talk) = sessions.get(d.conversation).ok().filter(|talk| talk.idle()) else {
            commands.entity(parent.parent()).despawn();
            continue;
        };
        let Ok(children) = children.get(panel) else { continue };
        let entered = children.iter().find_map(|e| inputs.get(e).ok()).and_then(count);
        let result = |n| market.quote_split(talk.conversation.actor, d.source, n).ok();
        let split = entered.and_then(result);
        let shown = split.or_else(|| result(1));
        for &button in children {
            let Ok((kind, disabled)) = buttons.get(button) else { continue };
            let enabled = match kind {
                Control::Accept => split.is_some_and(|(offer, ..)| {
                    !matches!(d.source, TradeSource::Stock(_))
                        || purse.as_ref().is_some_and(|p| p.gold >= offer.gold)
                }),
                Control::Adjust(delta) if *delta < 0 => entered.is_some_and(|n| n > 1),
                Control::Adjust(_) => {
                    shown.is_some_and(|(_, _, maximum, _)| entered.unwrap_or(0) < maximum)
                }
            };
            set_enabled(&mut commands, button, enabled, disabled);
        }
        let Some((offer, item, maximum, remaining_price)) = shown else { continue };
        let quantity = offer.quantity;
        let remaining = maximum - quantity;
        let unit_weight = f64::from(content.items[item].weight) / 10.;
        for &child in children {
            let Ok((mut text, figure)) = labels.get_mut(child) else { continue };
            let value = match *figure {
                Figure::Remaining => remaining.to_string(),
                Figure::Price(left) => if left { remaining_price } else { offer.gold }.to_string(),
                Figure::Weight(left) => {
                    let count = if left { remaining } else { quantity };
                    format!("{:.1}", unit_weight * f64::from(count))
                }
            };
            if text.value != value {
                text.value = value;
            }
        }
    }
}
