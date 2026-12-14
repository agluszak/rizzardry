//! Retail split-item presentation. This edits a quote, never inventory itself.
use super::*;
use crate::game::npcs::trade;
use bevy::text::TextEdit;
use bevy::ui_widgets::ModalDialog;

#[derive(Component)]
#[relationship(relationship_target = SplitDialog)]
pub(super) struct SplitFrom(Entity);

#[derive(Component)]
#[relationship_target(relationship = SplitFrom, linked_spawn)]
pub(super) struct SplitDialog(Entity);

#[derive(Component)]
pub(super) struct Draft {
    source: TradeSource,
    input: Entity,
}
#[derive(Component)]
pub(super) enum Figure {
    Remaining,
    Price(bool),
    Weight(bool),
}
#[derive(Component, Clone, Copy)]
pub(super) enum Control {
    Accept,
    Cancel,
    Adjust(i32),
}

fn count(input: &EditableText) -> Option<u32> {
    if input.is_composing() {
        return None;
    }
    let mut parts = input.value().into_iter();
    let a = parts.next()?;
    let b = parts.next()?;
    if b.is_empty() {
        return a.parse().ok();
    }
    if a.is_empty() {
        return b.parse().ok();
    }
    // The editor can expose two borrowed segments. A sign, if any, is only legal at
    // the start of the combined input, and leading zeroes can span both segments.
    a.strip_prefix('+').unwrap_or(a).bytes().chain(b.bytes()).try_fold(0u32, |n, byte| {
        if !byte.is_ascii_digit() {
            return None;
        }
        n.checked_mul(10)?.checked_add(u32::from(byte - b'0'))
    })
}

fn split_quote(
    In((conversation, source, quantity)): In<(Entity, TradeSource, u32)>,
    talks: Query<DialogueReadOnly>,
    market: trade::Pricing,
) -> Option<TradeQuote> {
    let talk = talks.get(conversation).ok()?;
    let offer = talk.trade_terms(&market, source).ok()?.quote(quantity).ok()?;
    Some(TradeQuote { conversation, offer })
}

struct SplitArt {
    image: Handle<SpriteSheet>,
    name: String,
    description: String,
}

fn split_art(
    In(quote): In<TradeQuote>,
    talks: Query<DialogueReadOnly>,
    market: trade::Pricing,
    content: Res<crate::game::data::Catalogs>,
    assets: Res<AssetServer>,
) -> Option<SplitArt> {
    let talk = talks.get(quote.conversation).ok()?;
    let terms = talk.trade_terms(&market, quote.offer.source).ok()?;
    let item = terms.item;
    if terms.units < 2
        || item.class == EquipClass::Ammunition
        || !terms.allows_quantity(quote.offer.quantity)
    {
        return None;
    }
    let class = content.strings.get(1087 + u8::from(item.class) as usize).unwrap_or("");
    Some(SplitArt {
        image: assets.load(crate::content::paths::retail(&item.image)),
        name: item.name.clone(),
        description: format!("{class} ({})", item.kind_name),
    })
}

pub(super) fn open(world: &mut World, view: Entity, canvas: Entity) {
    if world.get::<SplitDialog>(view).is_some() {
        return;
    }
    let Some(q) = world.get::<DialogueState>(view).and_then(|s| s.quote()) else { return };
    let Some(SplitArt { image, name, description }) =
        world.run_system_cached_with(split_art, q).ok().flatten()
    else {
        return;
    };
    let assets = world.resource::<AssetServer>().clone();
    let font = assets.load::<SpriteSheet>("retail://data/fonts/wiz_text_font.sti");
    let sheet = assets.load::<SpriteSheet>("retail://data/dialogs/popup_splititem.sti");
    let mut description = description;
    if let Some(font) = world.resource::<Assets<SpriteSheet>>().get(&font) {
        description.truncate(font.fitting_prefix(&description, 169).len());
    }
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
            SplitFrom(view),
        ))
        .id();
    let panel = world
        .spawn((absolute(Vec2::new(161., 148.), Vec2::new(322., 189.)), ChildOf(overlay)))
        .id();
    for (sheet, at) in [(sheet.clone(), Vec2::ZERO), (image, Vec2::new(24., 14.))] {
        world.spawn((Picture { sheet, frame: 0, at, bounds: None }, ChildOf(panel)));
    }
    let buying = matches!(q.offer.source, TradeSource::Stock(_));
    for (value, x, y, width) in [
        (std::borrow::Cow::Owned(name), 72., 15., 226.),
        (std::borrow::Cow::Borrowed("Type"), 72., 35., 53.),
        (std::borrow::Cow::Owned(description), 129., 35., 169.),
        (std::borrow::Cow::Borrowed("Weight"), 72., 53., 53.),
        (std::borrow::Cow::Borrowed("Value"), 187., 53., 53.),
        (std::borrow::Cow::Borrowed("Weight"), 72., 131., 53.),
        (std::borrow::Cow::Borrowed("Value"), 187., 131., 53.),
        (
            std::borrow::Cow::Borrowed(if buying { "Items in Stock" } else { "Items To Keep" }),
            72.,
            73.,
            110.,
        ),
        (
            std::borrow::Cow::Borrowed(if buying { "Items to Buy" } else { "Items to Sell" }),
            72.,
            111.,
            110.,
        ),
    ] {
        let text = BitmapText {
            value: value.into_owned(),
            ..BitmapText::centred(font.clone(), Vec2::new(x, y), width)
        };
        world.spawn((text, ChildOf(panel), ZIndex(1)));
    }
    for (x, y, width, figure) in [
        (188., 73., 51., Figure::Remaining),
        (129., 53., 54., Figure::Weight(true)),
        (244., 53., 54., Figure::Price(true)),
        (129., 131., 54., Figure::Weight(false)),
        (244., 131., 54., Figure::Price(false)),
    ] {
        world.spawn((
            BitmapText {
                font: font.clone(),
                at: Vec2::new(x, y),
                width,
                justify: bevy::text::Justify::Right,
                ..default()
            },
            ChildOf(panel),
            figure,
            ZIndex(1),
        ));
    }
    for at in [
        Vec2::new(188., 73.),
        Vec2::new(188., 111.),
        Vec2::new(244., 131.),
        Vec2::new(244., 53.),
        Vec2::new(129., 53.),
        Vec2::new(129., 131.),
    ] {
        world.spawn((Picture { sheet: sheet.clone(), frame: 3, at, bounds: None }, ChildOf(panel)));
    }
    let input = world
        .spawn((
            layout::number_field(
                &assets,
                q.offer.quantity.to_string(),
                5,
                absolute(Vec2::new(189., 112.), Vec2::new(49., 12.)),
            ),
            TextLayout::no_wrap(),
            ZIndex(1),
            ChildOf(panel),
        ))
        .id();
    world.entity_mut(panel).insert(Draft { source: q.offer.source, input });
    let confirmation = assets.load("retail://data/dialogs/popup_confirmationbuttons.sti");
    for (at, first, control) in [
        (Vec2::new(217., 90.), 9, Control::Adjust(-1)),
        (Vec2::new(190., 90.), 4, Control::Adjust(1)),
        (Vec2::new(237., 149.), 0, Control::Accept),
        (Vec2::new(273., 149.), 5, Control::Cancel),
    ] {
        let art = match control {
            Control::Adjust(_) => &sheet,
            _ => &confirmation,
        };
        world
            .spawn((
                control,
                crate::presentation::retail_controls::button_art(
                    art.clone(),
                    at,
                    ControlSkin::new(first, first + 1, first + 4, first + 2, first + 3),
                ),
                ChildOf(panel),
            ))
            .observe(press);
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

fn press(
    event: On<Activate>,
    buttons: Query<(&Control, &ChildOf), Without<InteractionDisabled>>,
    drafts: Query<&Draft>,
    mut inputs: Query<&mut EditableText>,
    mut commands: Commands,
) -> Result {
    let (&control, parent) = buttons.get(event.entity)?;
    let panel = parent.parent();
    match control {
        Control::Accept | Control::Cancel => {
            commands.queue(move |world: &mut World| {
                finish(world, panel, matches!(control, Control::Accept))
            });
        }
        Control::Adjust(delta) => {
            let mut input = inputs.get_mut(drafts.get(panel)?.input)?;
            let n = (i64::from(count(&input).unwrap_or(1)) + i64::from(delta)).max(1);
            input.clear();
            input.queue_edit(TextEdit::Insert(n.to_string().into()));
        }
    }
    Ok(())
}

fn finish(world: &mut World, panel: Entity, accept: bool) {
    let Some(d) = world.get::<Draft>(panel) else { return };
    let Some(overlay) = world.get::<ChildOf>(panel).map(ChildOf::parent) else { return };
    if accept {
        let Some(&SplitFrom(view)) = world.get::<SplitFrom>(overlay) else { return };
        let source = d.source;
        let Some(&ConversationView(conversation)) = world.get::<ConversationView>(view) else {
            return;
        };
        let Some(n) = world.get::<EditableText>(d.input).and_then(count) else { return };
        let Some(quote) =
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
    views: (Query<&SplitFrom>, Query<&ConversationView>),
    inputs: Query<&EditableText>,
    children: Query<&Children>,
    buttons: Query<(&Control, Has<InteractionDisabled>)>,
    purse: Option<Single<&PartyInventory, With<crate::game::party::roster::Party>>>,
    market: trade::Pricing,
    mut labels: Query<(&mut BitmapText, &Figure)>,
    mut scratch: Local<String>,
) {
    use crate::presentation::screen_art::format_text;
    for (panel, d, parent) in &drafts {
        let talk = views
            .0
            .get(parent.parent())
            .ok()
            .and_then(|owner| views.1.get(owner.0).ok())
            .and_then(|view| sessions.get(view.0).ok());
        let Some(talk) = talk.filter(|talk| talk.idle()) else {
            commands.entity(parent.parent()).despawn();
            continue;
        };
        let Ok(children) = children.get(panel) else { continue };
        let entered = inputs.get(d.input).ok().and_then(count);
        let terms = talk.trade_terms(&market, d.source).ok();
        let split = entered.and_then(|n| Some((n, terms.as_ref()?.price(n).ok()?)));
        let shown = if entered == Some(1) {
            split
        } else {
            split.or_else(|| Some((1, terms.as_ref()?.price(1).ok()?)))
        };
        let buying = matches!(d.source, TradeSource::Stock(_));
        for &button in children {
            let Ok((kind, disabled)) = buttons.get(button) else { continue };
            let enabled = match kind {
                Control::Cancel => true,
                Control::Accept => split.is_some_and(|(_, price)| {
                    !buying || purse.as_ref().is_some_and(|p| p.gold >= price)
                }),
                Control::Adjust(delta) if *delta < 0 => entered.is_some_and(|n| n > 1),
                Control::Adjust(_) => {
                    shown.is_some()
                        && terms.as_ref().is_some_and(|t| entered.unwrap_or(0) < t.units)
                }
            };
            set_enabled(&mut commands, button, enabled, disabled);
        }
        let (Some((quantity, price)), Some(terms)) = (shown, terms) else { continue };
        let remaining = terms.units - quantity;
        let remaining_price = terms.price(remaining).unwrap_or(0);
        let unit_weight = f64::from(terms.item.weight) / 10.;
        for &child in children {
            let Ok((mut text, figure)) = labels.get_mut(child) else { continue };
            match *figure {
                Figure::Remaining => {
                    format_text(&mut text, &mut scratch, format_args!("{remaining}"))
                }
                Figure::Price(left) => {
                    let gold = if left { remaining_price } else { price };
                    format_text(&mut text, &mut scratch, format_args!("{gold}"));
                }
                Figure::Weight(left) => {
                    let count = if left { remaining } else { quantity };
                    format_text(
                        &mut text,
                        &mut scratch,
                        format_args!("{:.1}", unit_weight * f64::from(count)),
                    );
                }
            }
        }
    }
}
