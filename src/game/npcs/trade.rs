//! Merchant inventory and atomic transfers. No dialogue state is read here.
use super::ActorId;
use crate::{
    content::{
        items::{AMMUNITION_BUNDLE, EquipClass, ItemCatalog, ItemDefinition, ItemId, QuantityKind},
        npcs::NpcDefinition,
    },
    game::{
        characters::Calling,
        data::Catalogs,
        inventory::PartyInventory,
        items::{self, Items, Lose, Place, Put, make},
        party::roster::{Party, PartyRoster},
        rng::GameRng,
        time::{DAY_MS, GameClock},
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};
/// On a merchant: when its stock was last filled up and last turned over.
/// What it has to sell is the items stowed with it.
#[derive(Component, Debug, Default)]
pub struct MerchantStock {
    restocked: u64,
    maintained: u64,
}

/// A shelf is either a whole ammunition bundle, or all the stock of one
/// item. Listing, pricing and transfer group stock by the same key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Shelf {
    Bundle(Entity),
    Kind(ItemId),
}

impl Shelf {
    fn of(item: Entity, definition: &ItemDefinition) -> Self {
        if definition.class == EquipClass::Ammunition {
            Self::Bundle(item)
        } else {
            Self::Kind(definition.id)
        }
    }
}

/// A merchant's shelves, in the order its stock came in. Each row points
/// to the first actual item it represents.
pub fn shelves<'a>(held: &'a Items, merchant: Entity) -> Vec<(Entity, &'a ItemDefinition, u32)> {
    let mut positions = std::collections::HashMap::new();
    let mut shelves = Vec::new();
    for &item in held.stowed(merchant) {
        let Some((id, units)) = held.id_and_units(item) else { continue };
        let Some(definition) = held.definition_for(id) else { continue };
        let row = *positions.entry(Shelf::of(item, definition)).or_insert_with(|| {
            shelves.push((item, definition, 0));
            shelves.len() - 1
        });
        shelves[row].2 += units;
    }
    shelves
}

/// Put `units` of an item on a merchant's shelves: ammunition come from the
/// maker in bundles of 25, anything that stacks as one stack, anything else
/// one by one.
fn stock(commands: &mut Commands, merchant: Entity, definition: &ItemDefinition, units: u32) {
    let mut put = |amount: u16| {
        let item = make(commands, definition, amount, true);
        commands.trigger(Put { item, at: Place::Container(merchant) });
    };
    if definition.class == EquipClass::Ammunition {
        (0..units).for_each(|_| put(AMMUNITION_BUNDLE as u16));
    } else if definition.quantity == QuantityKind::Stack {
        if units > 0 {
            put(units as u16);
        }
    } else {
        let charges = definition.full_quantity();
        (0..units).for_each(|_| put(charges));
    }
}

/// A merchant opens: its stock as its record says, each thing it does not
/// always keep there with the chance the party's level gives it.
pub fn open(
    commands: &mut Commands,
    merchant: Entity,
    d: &NpcDefinition,
    items: &ItemCatalog,
    level: u32,
    now: u64,
    rng: &mut GameRng,
) {
    commands.entity(merchant).insert(MerchantStock { restocked: now, maintained: now });
    for rule in &d.stock {
        let item = &items[rule.item];
        let probability = if rule.persistent { 100 } else { chance(item, level) };
        let count = (0..rule.quantity).filter(|_| rng.below(100) < probability).count() as u32;
        stock(commands, merchant, item, count);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TradeError {
    StaleSelection,
    Unavailable,
    InvalidQuantity,
    PriceChanged,
    Funds,
    Capacity,
    Rejected,
    Busy,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TradeSource {
    /// Something of the merchant's stock, which names its shelf.
    Stock(Entity),
    /// An item the party has: in the pool, or packed (not worn) by a member.
    Party(Entity),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quote {
    pub merchant: Entity,
    pub source: TradeSource,
    pub quantity: u32,
    pub gold: u32,
}
/// Stock due on a future visit to this merchant.
#[derive(Component, Clone, Copy, Debug)]
#[relationship(relationship_target = Deliveries)]
pub(super) struct Delivery {
    #[relationship]
    pub merchant: Entity,
    pub item: ItemId,
    pub units: u32,
    pub due: u64,
}

#[derive(Component, Debug)]
#[relationship_target(relationship = Delivery, linked_spawn)]
pub(super) struct Deliveries(Vec<Entity>);

impl Deliveries {
    pub fn iter(&self) -> impl Iterator<Item = Entity> + '_ {
        self.0.iter().copied()
    }
}

/// The party visits someone, who keeps shop if a merchant.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Visit {
    #[event_target]
    pub merchant: Entity,
}
pub fn install(app: &mut App) {
    app.add_observer(maintain);
}
fn chance(item: &ItemDefinition, level: u32) -> u32 {
    let centre = level * 2 / 3;
    let low = centre.clamp(1, 16);
    let high = (centre + 4).clamp(4, 20);
    let d = u32::from(item.identify_difficulty);
    if d > high {
        0
    } else if d < low {
        if d + 4 >= low { 50 } else { 25 }
    } else {
        75
    }
}
/// What a merchant is short of, by the rules of its record that are
/// `persistent` or not, comes in: nothing while it has more than half of
/// what a rule wants (of a thing that stacks, any at all), a thing it does
/// not always keep only with its chance, and then what it lacks, half as
/// much again or half as much less a third of the time each. `have` says how
/// many of an item it has.
fn replenish(
    commands: &mut Commands,
    merchant: Entity,
    d: &NpcDefinition,
    items: &ItemCatalog,
    (level, persistent, templar): (u32, bool, bool),
    have: impl Fn(ItemId) -> u32,
    rng: &mut GameRng,
) {
    for r in d.stock.iter().filter(|r| r.persistent == persistent) {
        if !persistent && r.item == ItemId(0x1fc) && !templar {
            continue;
        }
        let item = &items[r.item];
        let have = have(r.item);
        let have = if item.quantity == QuantityKind::Stack { have.min(1) } else { have };
        let wanted = u32::from(r.quantity);
        if wanted == 0 || have > wanted / 2 {
            continue;
        }
        if !persistent && rng.below(100) >= chance(item, level) {
            continue;
        }
        let n = wanted - have;
        let n = match rng.below(3) {
            0 => n + n / 2,
            1 => n - n / 2,
            _ => n,
        };
        stock(commands, merchant, item, n);
    }
}
/// Retail values ammunition per bundle, rounding the value of loose rounds up.
pub(super) fn ammunition_value(value: u32, units: u32) -> u64 {
    (u64::from(value) * u64::from(units)).div_ceil(u64::from(AMMUNITION_BUNDLE))
}

fn price_factor(d: &NpcDefinition, buying: bool, skill: u32) -> f32 {
    let mut adjustment = skill as f32 * 0.002;
    if adjustment > (d.sell_factor - d.buy_factor).abs() / 2.0 {
        adjustment /= 2.0;
    }
    let factor = if buying { d.sell_factor - adjustment } else { d.buy_factor + adjustment };
    if factor <= 0.0 { 0.1 } else { factor }
}
/// Whether the party has the item to sell or give: in its pool, or in a
/// pack of one of its members (worn items are not for sale).
pub fn for_sale(item: Entity, roster: &PartyRoster, held: &Items) -> bool {
    held.pooled(item)
        || held.carried_at(item).is_some_and(|(member, at)| {
            matches!(at, crate::game::items::CarriedAt::Packed(_)) && roster.contains(&member)
        })
}
/// Read-only economic inputs. Pricing does not reserve stock or mutate inventories.
#[derive(SystemParam)]
pub struct Pricing<'w, 's> {
    stocks: Query<'w, 's, (&'static ActorId, &'static MerchantStock)>,
    speakers: crate::game::party::roster::Communication<'w, 's>,
    held: Items<'w, 's>,
    content: Res<'w, Catalogs>,
}
impl Pricing<'_, '_> {
    pub fn terms(&self, merchant: Entity, source: TradeSource) -> Result<Terms<'_>, TradeError> {
        self.terms_with(merchant, source, |_, _| {})
    }

    fn terms_with(
        &self,
        merchant: Entity,
        source: TradeSource,
        mut stock: impl FnMut(Entity, u32),
    ) -> Result<Terms<'_>, TradeError> {
        let (id, _) = self.stocks.get(merchant).map_err(|_| TradeError::Unavailable)?;
        let roster = *self.speakers.roster;
        let keeper = &self.content.npcs[id.0];
        let (item, units, identified) = match source {
            TradeSource::Stock(of) => {
                let (id, selected_units) = self
                    .held
                    .id_and_units(of)
                    .filter(|_| self.held.stowed_at(of) == Some(merchant))
                    .ok_or(TradeError::StaleSelection)?;
                let item = &self.content.items[id];
                if item.merchant_cannot_sell {
                    return Err(TradeError::Unavailable);
                }
                let units = if item.class == EquipClass::Ammunition {
                    stock(of, selected_units);
                    selected_units
                } else {
                    self.held
                        .stowed(merchant)
                        .iter()
                        .copied()
                        .filter_map(|entity| {
                            let units = self.held.units_of(entity, id)?;
                            stock(entity, units);
                            Some(units)
                        })
                        .sum()
                };
                (item, units, true)
            }
            TradeSource::Party(source) => {
                if !for_sale(source, roster, &self.held) {
                    return Err(TradeError::StaleSelection);
                }
                let (item, known, count, _) =
                    self.held.details(source).ok_or(TradeError::StaleSelection)?;
                if item.crucial
                    || !item.class.merchant_class()
                    || !keeper.accepted_classes.contains(item.class)
                {
                    return Err(TradeError::Rejected);
                }
                (item, u32::from(count.unwrap_or(1)), known.identified)
            }
        };
        let skill = self.speakers.best().map_or(0, |(_, skill)| skill);
        let factor = price_factor(keeper, matches!(source, TradeSource::Stock(_)), skill);
        Ok(Terms { merchant, source, item, units, identified, factor })
    }
}

pub(super) fn settle(world: &mut World, party: Entity, quote: Quote) -> Result<(), TradeError> {
    let transfer =
        world.run_system_cached_with(transfer, quote).map_err(|_| TradeError::Unavailable)??;
    match transfer {
        Transfer::Buy(sources) => {
            if world.get::<PartyInventory>(party).expect("the party").gold < quote.gold {
                return Err(TradeError::Funds);
            }
            if !items::buy(world, party, &sources) {
                return Err(TradeError::Capacity);
            }
            world.get_mut::<PartyInventory>(party).expect("the party").gold -= quote.gold;
        }
        Transfer::Sell(source) => {
            items::sell(world, source, quote.quantity as u16, quote.merchant);
            world.get_mut::<PartyInventory>(party).expect("the party").gold += quote.gold;
        }
    }
    Ok(())
}

enum Transfer {
    Buy(Vec<(Entity, u16)>),
    Sell(Entity),
}

fn transfer(In(q): In<Quote>, pricing: Pricing) -> Result<Transfer, TradeError> {
    let mut left = q.quantity;
    let mut sources = Vec::new();
    let terms = pricing.terms_with(q.merchant, q.source, |source, units| {
        let amount = left.min(units);
        if amount > 0 {
            left -= amount;
            sources.push((source, amount as u16));
        }
    })?;
    if terms.price(q.quantity)? != q.gold {
        return Err(TradeError::PriceChanged);
    }
    Ok(match q.source {
        TradeSource::Stock(_) => Transfer::Buy(sources),
        TradeSource::Party(source) => Transfer::Sell(source),
    })
}

pub struct Terms<'a> {
    merchant: Entity,
    source: TradeSource,
    pub item: &'a ItemDefinition,
    pub units: u32,
    identified: bool,
    factor: f32,
}

impl Terms<'_> {
    pub fn initial_quote(&self) -> Result<Quote, TradeError> {
        self.quote(if self.item.class == EquipClass::Ammunition { self.units } else { 1 })
    }

    pub fn allows_quantity(&self, units: u32) -> bool {
        units > 0
            && units <= self.units
            && (self.item.class != EquipClass::Ammunition || units == self.units)
    }

    pub fn quote(&self, units: u32) -> Result<Quote, TradeError> {
        let gold = self.price(units)?;
        Ok(Quote { merchant: self.merchant, source: self.source, quantity: units, gold })
    }

    pub fn price(&self, units: u32) -> Result<u32, TradeError> {
        if !self.allows_quantity(units) {
            return Err(TradeError::InvalidQuantity);
        }
        let amount = if self.item.class == EquipClass::Ammunition {
            (self.factor * ammunition_value(self.item.value, units) as f32) as u64
        } else {
            u64::from((self.factor * self.item.value as f32) as u32) * u64::from(units)
        };
        Ok((if self.identified { amount } else { amount / 4 }).clamp(1, u64::from(u32::MAX)) as u32)
    }
}

/// A merchant visited keeps shop: after half a day what it always keeps is
/// made up; after a day what it does not always keep turns over (one of each
/// stack goes, and all of anything else, but for what is crucial or not for
/// sale) and what it lacks may come in.
fn maintain(
    visit: On<Visit>,
    deliveries: Query<&Delivery>,
    mut stocks: Query<(&ActorId, Option<&mut MerchantStock>, Option<&Deliveries>)>,
    held: Items,
    content: If<Res<Catalogs>>,
    clock: Res<GameClock>,
    story: Res<super::story::StoryFacts>,
    roster: Single<&PartyRoster, With<Party>>,
    members: Query<&Calling>,
    mut rng: ResMut<GameRng>,
    mut commands: Commands,
) -> Result {
    let items = &content.items;
    {
        let merchant = visit.merchant;
        // One who keeps no stock has none to see to.
        let (id, Some(mut stock), pending) = stocks.get_mut(merchant)? else { return Ok(()) };
        // What was to come has come.
        for delivery in pending.into_iter().flat_map(Deliveries::iter) {
            let due = deliveries.get(delivery)?;
            if due.due <= clock.ms {
                self::stock(&mut commands, merchant, &items[due.item], due.units);
                commands.entity(delivery).despawn();
            }
        }
        let restock = clock.ms - stock.restocked > DAY_MS / 2;
        let turn_over = clock.ms - stock.maintained >= DAY_MS;
        if !restock && !turn_over {
            return Ok(());
        }
        let average = crate::game::party::average_level(
            roster.iter().map(|m| members.get(m).expect("a member")).map(Calling::level),
        );
        let d = &content.npcs[id.0];
        let protected = turn_over.then(|| {
            d.stock
                .iter()
                .filter(|r| r.persistent)
                .map(|r| r.item)
                .collect::<bevy::platform::collections::HashSet<_>>()
        });
        let mut have = bevy::platform::collections::HashMap::<ItemId, u32>::default();
        let mut turnover_items = Vec::new();
        for &entity in held.stowed(merchant) {
            let Some((id, units)) = held.id_and_units(entity) else { continue };
            *have.entry(id).or_default() += units;
            if let Some(protected) = &protected {
                let item = &items[id];
                if !item.crucial && !item.merchant_cannot_sell && !protected.contains(&id) {
                    turnover_items.push((entity, item));
                }
            }
        }
        let count = |id| have.get(&id).copied().unwrap_or_default();
        if restock {
            replenish(&mut commands, merchant, d, items, (average, true, false), count, &mut rng);
            stock.restocked = clock.ms;
        }
        if turn_over {
            let mut shortened = bevy::platform::collections::HashSet::<ItemId>::default();
            for (e, item) in turnover_items {
                let id = item.id;
                if item.quantity == QuantityKind::Stack {
                    if item.class == EquipClass::Ammunition || shortened.insert(id) {
                        commands.trigger(Lose { item: e, amount: 1 });
                        *have.get_mut(&id).unwrap() -= 1;
                    }
                } else {
                    commands.entity(e).despawn();
                    have.remove(&id);
                }
            }
            let templar = super::story::fact_named(&story, &content.facts, "FACT_TEMPLAR")
                .is_ok_and(|v| v != 0);
            let left = |id| have.get(&id).copied().unwrap_or_default();
            replenish(&mut commands, merchant, d, items, (average, false, templar), left, &mut rng);
            stock.maintained = clock.ms;
            stock.restocked = clock.ms;
        }
    }
    Ok(())
}
