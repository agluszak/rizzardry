//! The button row (retail `pc.cpp` positions and frames): the button bank,
//! the combat round button and the round's progress along the roof, the
//! previous and next character arrows, and the selected member's caption.
//! Journal and options open full screens through the shared gameplay gate.

use crate::presentation::retail_controls::{ControlSkin, set_enabled};
use bevy::prelude::*;
use bevy::ui::Selected;
use bevy::ui_widgets::Activate;

use super::{MainScreenArt, Panel, ScreenLayout, SelectedMember, layer};
use crate::content::ui::SpriteSheet;
use crate::game::camp::CampRequest;
use crate::game::characters::Vitals;
use crate::game::combat::{Battle, CombatSettings, Round};
use crate::game::inventory::EquipSlot;
use crate::game::items::Items;
use crate::game::party::Order;
use crate::game::party::roster::PartyRoster;
use crate::game::world::search::{Search, ToggleSearch};
use crate::presentation::screen_art::visible_if;
use crate::presentation::screen_art::{BitmapText, Picture, PictureCrop, label, picture};

/// Native nodes retain the buttons' input and display lifetimes.
#[derive(Component, Clone, Default)]
pub struct ButtonBank;

#[derive(Component, Clone, Default)]
pub struct CaptionLine(usize);

#[derive(Component, Clone, Default)]
pub struct RoundProgress;

#[derive(Component, Clone, Copy, Default, PartialEq)]
pub(super) enum Bank {
    #[default]
    Camp,
    Journal,
    Options,
    Search,
    Formation,
    Order(Order),
    Round,
    EndCombat,
    /// Use Item / Cast Spell: open the magic menu.
    Magic {
        items: bool,
    },
    /// Party Move: no move, walk, run, in turn.
    PartyMove,
}

fn bank_button(sheet: Handle<SpriteSheet>, at: Vec2, frames: [usize; 5], kind: Bank) -> impl Scene {
    let [disabled, normal, hovered, pressed, pressed_hovered] = frames;
    let skin = ControlSkin::new(normal, hovered, pressed, pressed_hovered, disabled);
    bsn! {
        @crate::presentation::retail_controls::image_button(sheet.clone(),at,skin)
        template(move |_| Ok(kind))
        on(press)
    }
}

pub fn row(art: &MainScreenArt) -> impl SceneList {
    let progress = picture(art.progress.clone(), 0, Vec2::new(177.0, 2.0));
    let steps:Vec<_>=[(0,300.0,-1_i32),(4,323.0,1)].into_iter().map(|(frame,x,step)|bsn!{
        @crate::presentation::retail_controls::image_button(art.scroll_arrows.clone(),Vec2::new(x,456.0),ControlSkin::new(frame,frame+1,frame+2,frame+2,frame+3))
        on(move |_:On<Activate>,roster:Single<&PartyRoster>,mut selected:ResMut<SelectedMember>|{
            let members=roster.len() as i32;
            if members>0{let current=selected.member(&roster).and_then(|m|roster.get_index_of(&m)).unwrap_or(0);
                selected.0=roster.get_index((current as i32+step).rem_euclid(members) as usize).copied();}
        })
    }).collect();
    let icon = |x, frames, kind| bank_button(art.icons.clone(), Vec2::new(x, 452.0), frames, kind);
    let buttons = bsn_list! {
        @bank_button(art.options.clone(),Vec2::new(0.0,450.0),[3,0,1,2,2],Bank::Options)
        -- @icon(40.0,[0x2b,0x28,0x29,0x2a,0x2c],Bank::Journal)
        -- @icon(70.0,[3,0,1,2,4],Bank::Camp)
        -- @icon(100.0,[8,5,6,7,9],Bank::Search)
        -- @icon(130.0,[0x17,0x14,0x15,0x16,0x18],Bank::Magic { items: true })
        -- @icon(160.0,[0x1c,0x19,0x1a,0x1b,0x1d],Bank::Magic { items: false })
        -- @icon(541.0,[0x21,0x1e,0x1f,0x20,0x22],Bank::PartyMove)
        -- @icon(571.0,[0x26,0x23,0x24,0x25,0x27],Bank::Formation)
        -- @bank_button(art.combat_toggle.clone(),Vec2::new(199.0,452.0),[3,0,1,2,2],Bank::EndCombat)
        -- @icon(232.0,[0x12,0xf,0x10,0x11,0x13],Bank::Order(Order::Defend))
        -- @icon(262.0,[0xd,0xa,0xb,0xc,0xe],Bank::Order(Order::Attack))
        -- @bank_button(art.attack_confirm.clone(),Vec2::new(610.0,450.0),[0;5],Bank::Round)
    };
    bsn_list! {
        @layer() ButtonBank Children [{buttons}]
        -- @label(art.small_font.clone(),Vec2::new(343.0,454.0),185.0) CaptionLine(0)
        -- @label(art.small_font.clone(),Vec2::new(343.0,465.0),185.0) CaptionLine(1)
        -- @{progress} RoundProgress template(|_| Ok(PictureCrop::horizontal(0.0, 0.0))) Visibility::Hidden
        -- {steps}
    }
}

pub fn draw_bank(
    art: Res<MainScreenArt>,
    layout: Res<ScreenLayout>,
    selected: Res<SelectedMember>,
    roster: Single<&PartyRoster>,
    battle: Option<Single<(&Battle, &Round)>>,
    orders: Query<&Order>,
    settings: Res<CombatSettings>,
    search: Res<Search>,
    mut commands: Commands,
    mut buttons: Query<(
        Entity,
        &Bank,
        &ControlSkin,
        Has<Selected>,
        Has<bevy::ui::InteractionDisabled>,
        &mut Picture,
        &mut Visibility,
    )>,
) {
    let fighting = battle.is_some();
    let order = selected.member(&roster).map_or_else(Order::default, |m| *orders.get(m).unwrap());
    for (entity, face, skin, selected, disabled, mut picture, mut visible) in &mut buttons {
        let combat_only = matches!(face, Bank::Order(_) | Bank::Round | Bank::PartyMove);
        visible.set_if_neq(visible_if(!combat_only || fighting));
        let enabled = match face {
            Bank::EndCombat => false,
            Bank::Camp | Bank::Search => !fighting,
            Bank::Magic { .. } => !battle.as_ref().is_some_and(|fight| fight.1.executing()),
            Bank::PartyMove => battle.as_ref().is_some_and(|fight| !fight.1.executing()),
            _ => !combat_only || fighting,
        };
        set_enabled(&mut commands, entity, enabled, disabled);
        let selected_state = match *face {
            Bank::Search => search.on(fighting),
            Bank::Formation => layout.shows(Panel::Formation),
            Bank::Order(wanted) => wanted == order,
            Bank::PartyMove => battle.as_ref().is_some_and(|fight| fight.0.party_pace.is_some()),
            _ => false,
        };
        crate::presentation::retail_controls::set_selected(
            &mut commands,
            entity,
            selected_state,
            selected,
        );
        if *face == Bank::Round {
            let sheet = match (
                settings.continuous,
                battle.as_ref().is_some_and(|fight| fight.1.executing()),
            ) {
                (false, false) => &art.attack_confirm,
                (false, true) => &art.cont_toggle,
                (true, true) => &art.combat_stop,
                (true, false) => &art.cont_start,
            };
            picture.reborrow().map_unchanged(|p| &mut p.sheet).set_if_neq(sheet.clone());
        }
        let bounds = if *face == Bank::EndCombat {
            let (x, frame) = if fighting { (200.0, 7) } else { (199.0, 3) };
            picture.reborrow().map_unchanged(|p| &mut p.at.x).set_if_neq(x);
            let end_skin = ControlSkin::new(0, 0, 0, 0, frame);
            if *skin != end_skin {
                commands.entity(entity).insert(end_skin);
            }
            frame
        } else if !enabled {
            skin.disabled
        } else if selected_state {
            skin.pressed
        } else {
            skin.normal
        };
        picture.reborrow().map_unchanged(|p| &mut p.bounds).set_if_neq(Some(bounds));
    }
}

fn press(
    click: On<Activate>,
    buttons: Query<&Bank, Without<bevy::ui::InteractionDisabled>>,
    mut camp: MessageWriter<CampRequest>,
    mut journal: MessageWriter<crate::presentation::journal::OpenJournal>,
    mut options: MessageWriter<crate::presentation::options::OpenOptions>,
    mut search: MessageWriter<ToggleSearch>,
    mut layout: ResMut<ScreenLayout>,
    mut orders: MessageWriter<crate::game::combat::GiveOrder>,
    roster: Single<&PartyRoster>,
    selected: Res<SelectedMember>,
    mut controls: MessageWriter<crate::game::combat::CombatControl>,
    battle: Option<Res<Battle>>,
    mut commands: Commands,
    views: Query<Entity, With<super::magic_view::MagicView>>,
    magic_art: Res<super::magic_view::MagicViewArt>,
    mut party_moves: MessageWriter<crate::game::combat::CyclePartyMove>,
) {
    let Ok(button) = buttons.get(click.entity) else { return };
    match *button {
        Bank::Order(order) if battle.is_some() => {
            if let Some(member) = selected.member(&roster) {
                orders.write(crate::game::combat::GiveOrder { member, order });
            }
        }
        Bank::Round => {
            controls.write(crate::game::combat::CombatControl::RoundButton);
        }
        Bank::Journal => {
            journal.write(crate::presentation::journal::OpenJournal);
        }
        Bank::Options => {
            options.write(crate::presentation::options::OpenOptions);
        }
        Bank::Camp => {
            camp.write(CampRequest);
        }
        Bank::Search => {
            search.write(ToggleSearch);
        }
        // The Party Formation button opens and closes the formation panel.
        Bank::Formation => layout.toggle(Panel::Formation),
        Bank::PartyMove if battle.is_some() => {
            party_moves.write(crate::game::combat::CyclePartyMove);
        }
        Bank::Magic { items } => {
            // The same button closes its view (retail toggles it).
            let open = !views.is_empty();
            for view in &views {
                commands.entity(view).despawn();
            }
            if !open && let Some(member) = selected.member(&roster) {
                super::magic_view::open(&mut commands, &magic_art, member, items, None);
            }
        }
        _ => {}
    }
}

/// Show the round's progress along the roof while one plays.
pub fn show_round_progress(
    battle: Option<Single<&Round, With<Battle>>>,
    mut bars: Query<(&mut PictureCrop, &mut Visibility), With<RoundProgress>>,
) {
    let progress = battle.and_then(|round| round.progress());
    for (mut crop, mut visibility) in &mut bars {
        match progress {
            Some(progress) => {
                crop.set_if_neq(PictureCrop::horizontal(0.0, 286.0 * progress));
                visibility.set_if_neq(Visibility::Inherited);
            }
            None => {
                visibility.set_if_neq(Visibility::Hidden);
            }
        }
    }
}

/// Captions are two stable text controls, independent of button input.
pub fn draw_caption(
    held: Items,
    selected: Res<SelectedMember>,
    roster: Single<&PartyRoster>,
    members: Query<(
        Entity,
        (&crate::game::characters::Identity, &crate::game::characters::Calling),
        (&Vitals, &crate::game::characters::Conditions),
    )>,
    content: If<Res<crate::game::data::Catalogs>>,
    battle: Option<Single<&Round, With<Battle>>>,
    orders: Query<&Order>,
    learned: crate::game::magic::castable::SpellSources,
    mut captions: Query<(&CaptionLine, &mut BitmapText)>,
    strings: crate::presentation::screen_art::GameStrings,
) {
    let catalog = &content.items;
    let (first, second) = match selected.member(&roster).map(|m| members.get(m).unwrap()) {
        None => (String::new(), String::new()),
        Some((member, (identity, calling), vitals)) => {
            let first = format!(
                "{} - {}",
                identity.name,
                strings.get(crate::content::ui::PROFESSION_NAMES + calling.profession as usize)
            );
            let mut second = if battle.is_some() {
                match selected
                    .member(&roster)
                    .map_or_else(Order::default, |m| *orders.get(m).unwrap())
                {
                    Order::Defend => "Defend".into(),
                    Order::Breathe(_) => "Breathe".into(),
                    order @ (Order::Attack | Order::Berserk) => {
                        let weapon = held
                            .worn(member, EquipSlot::Primary)
                            .and_then(|i| held.id(i))
                            .map(|id| &catalog[id])
                            .map_or("Unarmed", |d| d.name.as_str());
                        let verb = if order == Order::Berserk { "Berserk" } else { "Attack" };
                        format!("{verb} - {weapon}")
                    }
                    Order::Magic(choice) => match choice.castable.item() {
                        None => {
                            let castable = learned.spell(choice.castable);
                            let name = castable.map_or("", |spell| spell.name.as_str());
                            format!("Cast {name} ({})", choice.power)
                        }
                        Some(item) => {
                            let name = held
                                .id(item)
                                .and_then(|id| catalog.get(id))
                                .map_or("", |item| item.name.as_str());
                            if held.pooled(item) {
                                format!("Use {name} from party pool")
                            } else {
                                format!("Use {name}")
                            }
                        }
                    },
                }
            } else {
                crate::presentation::screen_art::condition_icon(vitals.0, vitals.1)
                    .map(|mut c| {
                        c[..1].make_ascii_uppercase();
                        c
                    })
                    .unwrap_or_default()
            };
            if battle.as_ref().is_some_and(|round| round.executing()) && !second.is_empty() {
                second = format!("Next: {second}");
            }
            (first, second)
        }
    };
    for (line, mut label) in &mut captions {
        let value = if line.0 == 0 { &first } else { &second };
        if label.value != *value {
            label.value = value.clone();
        }
    }
}
