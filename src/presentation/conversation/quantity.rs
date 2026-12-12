//! Retail split-item presentation. This edits a quote, never inventory itself.
use super::*;
use crate::content::ui::TextTable;
use crate::game::npcs::trade;
use crate::presentation::screen_art::StringTable;
use bevy::text::{EditableTextFilter, TextEdit};
use bevy::ui_widgets::ModalDialog;

#[derive(Component)]
pub(super) struct Draft {
    view: Entity,
    quote: TradeQuote,
    maximum: u32,
    unit_weight: u16,
    remaining_price: u32,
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

fn split_quote(
    In((conversation, source, units)): In<(Entity, TradeSource, u32)>,
    talks: Query<DialogueReadOnly>,
    market: trade::Pricing,
) -> Option<(TradeQuote, crate::content::items::ItemId, u32, u32)> {
    let talk = talks.get(conversation).ok()?;
    if !talk.idle() {
        return None;
    }
    let (offer, item, maximum, remaining) =
        market.quote_split(talk.conversation.actor, source, units).ok()?;
    Some((TradeQuote { conversation, offer }, item, maximum, remaining))
}

pub(super) fn open(world: &mut World, view: Entity, canvas: Entity) {
    if world.query::<&Draft>().iter(world).any(|d| d.view == view) {
        return;
    }
    let Some(q) = world.get::<DialogueState>(view).and_then(|s| s.quote()) else { return };
    let Some((q, item, maximum, remaining_price)) = world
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
    let (name, image, unit_weight, class, generic) =
        (item.name.clone(), item.image.clone(), item.weight, item.class, item.kind_name.clone());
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
            Draft { view, quote: q, maximum, unit_weight, remaining_price },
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
        .get_resource::<StringTable>()
        .and_then(|strings| world.get_resource::<Assets<TextTable>>()?.get(&strings.0))
        .and_then(|s| s.get(1087 + u8::from(class) as usize))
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
                    } else if let Some(draft) = world.get::<Draft>(panel) {
                        let n = (draft.quote.offer.quantity as i64 + i64::from(delta))
                            .clamp(1, i64::from(draft.maximum))
                            as u32;
                        change(world, panel, n, true);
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

fn change(world: &mut World, panel: Entity, n: u32, rewrite: bool) {
    let Some(d) = world.get::<Draft>(panel) else { return };
    let q = d.quote;
    if let Some((quote, _, maximum, remaining)) = world
        .run_system_cached_with(split_quote, (q.conversation, q.offer.source, n))
        .ok()
        .flatten()
    {
        let mut draft = world.get_mut::<Draft>(panel).unwrap();
        draft.quote = quote;
        draft.maximum = maximum;
        draft.remaining_price = remaining;
        if rewrite {
            let children: Vec<_> =
                world.get::<Children>(panel).into_iter().flatten().copied().collect();
            for child in children {
                if let Some(mut input) = world.get_mut::<EditableText>(child) {
                    input.clear();
                    input.queue_edit(TextEdit::Insert(n.to_string().into()));
                }
            }
        }
    }
}
fn finish(world: &mut World, panel: Entity, accept: bool) {
    let Some(d) = world.get::<Draft>(panel) else { return };
    let (view, mut q, maximum) = (d.view, d.quote, d.maximum);
    if accept {
        let Some(count) = world
            .get::<Children>(panel)
            .into_iter()
            .flatten()
            .find_map(|e| world.get::<EditableText>(*e))
        else {
            return;
        };
        if count.is_composing() {
            return;
        }
        let Ok(n) = count.value().to_string().parse::<u32>() else { return };
        if n == 0 || n > maximum {
            return;
        }
        q.offer.quantity = n;
    }
    let Some(overlay) = world.get::<ChildOf>(panel).map(ChildOf::parent) else { return };
    if accept
        && world
            .query::<DialogueReadOnly>()
            .get(world, q.conversation)
            .is_ok_and(|talk| talk.idle())
    {
        let Ok(verified) = world
            .run_system_cached_with(quote_trade, (q.conversation, q.offer.source, q.offer.quantity))
            .unwrap()
        else {
            return;
        };
        if matches!(q.offer.source, TradeSource::Stock(_)) {
            let party = crate::game::party::roster::the_party(world);
            let gold = world.get::<PartyInventory>(party).unwrap().gold;
            if gold < verified.offer.gold {
                return;
            }
        }
        if let Some(mut state) = world.get_mut::<DialogueState>(view) {
            state.selection = Some(Selection::Priced(verified));
        }
    }
    world.despawn(overlay);
}
pub(super) fn sync(
    mut commands: Commands,
    drafts: Query<(Entity, &Draft, &ChildOf)>,
    sessions: Query<DialogueReadOnly>,
    inputs: Query<(Ref<EditableText>, &ChildOf), With<Count>>,
    buttons: Query<(Entity, &ChildOf, &Control, Has<InteractionDisabled>)>,
    purse: Option<Single<&PartyInventory, With<crate::game::party::roster::Party>>>,
    mut labels: Query<(&mut BitmapText, &ChildOf, &Figure)>,
) {
    for (panel, d, parent) in &drafts {
        if !sessions.get(d.quote.conversation).is_ok_and(|talk| talk.idle()) {
            commands.entity(parent.parent()).despawn();
            continue;
        }
        let input =
            inputs.iter().find(|(_, owner)| owner.parent() == panel).map(|(input, _)| input);
        let entered = input.as_ref().and_then(|input| {
            (!input.is_composing()).then(|| input.value().to_string().parse::<u32>().ok()).flatten()
        });
        let quantity = d.quote.offer.quantity;
        if input.is_some_and(|input| input.is_changed())
            && let Some(n) = entered.filter(|&n| n != quantity)
        {
            commands.queue(move |world: &mut World| change(world, panel, n, false));
        }
        let valid = entered == Some(quantity) && quantity > 0 && quantity <= d.maximum;
        for (button, _, kind, disabled) in buttons.iter().filter(|(_, p, ..)| p.parent() == panel) {
            let enabled = match kind {
                Control::Accept => {
                    valid
                        && (!matches!(d.quote.offer.source, TradeSource::Stock(_))
                            || purse.as_ref().is_some_and(|p| p.gold >= d.quote.offer.gold))
                }
                Control::Adjust(delta) if *delta < 0 => quantity > 1,
                Control::Adjust(_) => quantity < d.maximum,
            };
            set_enabled(&mut commands, button, enabled, disabled);
        }
        let remaining = d.maximum - quantity;
        for (mut text, _, figure) in labels.iter_mut().filter(|(_, p, _)| p.parent() == panel) {
            let value = match *figure {
                Figure::Remaining => remaining.to_string(),
                Figure::Price(left) => {
                    if left { d.remaining_price } else { d.quote.offer.gold }.to_string()
                }
                Figure::Weight(left) => {
                    let count = if left { remaining } else { quantity };
                    format!("{:.1}", d.unit_weight as f64 * count as f64 / 10.)
                }
            };
            if text.value != value {
                text.value = value;
            }
        }
    }
}
