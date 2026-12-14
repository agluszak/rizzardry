//! Items (`docs/rules/items.md`).
//!
//! An item entity owns its quantity, knowledge and location. Its definition
//! supplies the rules shared with all items of that kind.

use bevy::ecs::relationship::RelationshipTarget;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::content::characters::{Attribute, Gender, Skill};
use crate::content::items::{
    EquipClass, ItemCatalog, ItemDefinition, ItemId, ItemKind, QuantityKind, Recipe, WEAPONS,
};
use crate::game::actors::{Attributes, Nature, Skills};
use crate::game::characters::{Birth, Calling, Identity, Practise, Training, Vitals};
use crate::game::combat::Battle;
use crate::game::data::Catalogs;
use crate::game::inventory::EquipSlot;
use crate::game::party::roster::{Party, PartyMember, PartyRoster};
use crate::game::rng::GameRng;
use crate::game::world::level::{InPlay, LevelOwned};

/// How many things a member's pack holds.
pub const PACK_SLOTS: usize = 8;
/// How many the party's pool holds.
pub const POOL_LIMIT: usize = 500;

/// An item, and the definition it was made from, which it is named and
/// shown by.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[require(Known)]
pub struct Item(pub ItemId);

impl ItemDefinition {
    pub fn admits(
        &self,
        (calling, birth): (&Calling, &Birth),
        attributes: &Attributes,
        skills: &Skills,
    ) -> bool {
        self.professions.contains(calling.profession)
            && self.races.contains(birth.race)
            && self.genders.contains(birth.gender)
            && self.lack(attributes, skills).is_none()
    }

    fn lack(&self, attributes: &Attributes, skills: &Skills) -> Option<Lack> {
        self.attribute_minimums
            .iter()
            .find_map(|(a, &least)| (attributes[a] < least as u32).then_some(Lack::Attribute(a)))
            .or_else(|| {
                self.skill_minimums
                    .iter()
                    .find_map(|(s, &least)| (skills[s] < least as u32).then_some(Lack::Skill(s)))
            })
    }
}

/// What a member wears that they can no longer use goes to their pack, or
/// to the pool when the pack is full, and the party is told what they lack
/// for it (retail `UnequipUnusableItems`, run whenever a character's
/// attributes or skills are rebuilt).
fn shed_unusable(
    members: Query<
        (Entity, (&Calling, &Birth, &Identity), &Attributes, &Skills),
        (With<PartyMember>, Or<(Changed<Attributes>, Changed<Skills>)>),
    >,
    items: Items,
    mut news: MessageWriter<ItemNews>,
    mut commands: Commands,
) {
    for (member, (calling, birth, identity), attributes, skills) in &members {
        for (_, item) in items.wearing(member) {
            let Some(wear) = items.wearable(item) else { continue };
            if wear.admits((calling, birth), attributes, skills) {
                continue;
            }
            if let Some(known) = items.known(item) {
                news.write(ItemNews::Unusable {
                    member: identity.name.clone(),
                    gender: birth.gender,
                    item: wear.known_name(known.identified).to_owned(),
                    lacks: wear.lack(attributes, skills),
                });
            }
            commands.trigger(Give::to_member(item, member));
        }
    }
}

/// What a character has too little of for an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lack {
    Attribute(Attribute),
    Skill(Skill),
}

/// How many alike this one entity stands for. Only stacks have a count.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Count {
    pub of: u16,
}

impl Count {
    /// An existing entity without a stack count represents one item.
    pub fn units(count: Option<&Self>) -> u16 {
        count.map_or(1, |count| count.of)
    }
}

/// Uses or shots left. Capacity comes from the item definition.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Charges {
    pub left: u16,
}

/// The part of an item record that determines which stacks it joins.
#[derive(Clone, Copy, PartialEq, Eq)]
struct StackKey {
    id: Item,
    identified: bool,
}

impl StackKey {
    fn new(id: Item, known: Known) -> Self {
        Self { id, identified: known.identified }
    }
}

/// What the party knows of an item.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Known {
    pub identified: bool,
    pub spell: bool,
    pub curse: bool,
}

/// Worn in use, it cannot be taken off until its curse is released.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursed {
    pub released: bool,
}

/// How much a wielder's strength helps a weapon's blows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strength {
    Full,
    Half,
    /// Guns and the like.
    None,
}

/// How this item fights, if it is a weapon. The rest is on its definition.
pub(crate) fn weapon_skill(item: &ItemDefinition) -> Option<(Skill, bool)> {
    use EquipClass::*;
    if !matches!(item.class, ShortWeapon | ExtendedWeapon | RangedWeapon | ThrownWeapon) {
        return None;
    }
    let skill = item.weapon_skill?;
    if skill as usize <= Skill::Shield as usize || skill == Skill::MartialArts {
        Some((skill, false))
    } else if matches!(skill, Skill::ModernWeapon | Skill::Bow | Skill::ThrowingAndSling) {
        Some((skill, true))
    } else {
        None
    }
}

pub(crate) fn missile(item: &ItemDefinition) -> bool {
    matches!(item.class, EquipClass::Ammunition | EquipClass::ThrownWeapon)
}

/// The one relationship from an item to the member carrying it.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[relationship(relationship_target = Carries)]
pub(crate) struct CarriedBy {
    #[relationship]
    pub(crate) member: Entity,
    pub(crate) at: CarriedAt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CarriedAt {
    Worn(EquipSlot),
    Packed(usize),
}

impl Default for CarriedAt {
    fn default() -> Self {
        Self::Packed(0)
    }
}

#[derive(Component, Debug, Default)]
#[relationship_target(relationship = CarriedBy, linked_spawn)]
pub(crate) struct Carries(Vec<Entity>);

impl Carries {
    fn pack(&self, location: impl Fn(Entity) -> CarriedAt) -> [Option<Entity>; PACK_SLOTS] {
        let mut slots = [None; PACK_SLOTS];
        for item in self.iter() {
            if let CarriedAt::Packed(slot) = location(item) {
                slots[slot] = Some(item);
            }
        }
        slots
    }
}

/// An item in the party's pool.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[relationship(relationship_target = Pool)]
pub struct Pooled(pub Entity);

/// The party's pool, in the order it is listed.
#[derive(Component, Debug, Default)]
#[relationship_target(relationship = Pooled, linked_spawn)]
pub struct Pool(Vec<Entity>);

/// The item the party has in hand.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[relationship(relationship_target = Hand)]
pub struct InHand(pub Entity);

/// What the party has in hand: one thing at most.
#[derive(Component, Debug, Default)]
#[relationship_target(relationship = InHand, linked_spawn)]
pub struct Hand(Vec<Entity>);

/// An item inside a container in the world.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[relationship(relationship_target = Stows)]
pub struct Stowed(pub Entity);

/// What a container holds.
#[derive(Component, Debug, Default)]
#[relationship_target(relationship = Stowed, linked_spawn)]
pub struct Stows(Vec<Entity>);

/// An item lying in the world, where anyone can take it. Its position is its
/// `Transform`, and it belongs to the level it lies in.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lying;

/// A lying item the party has not found yet: it cannot be seen, pointed at or
/// taken until a search spots it.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hidden;

/// It holds other things, and taking it takes what is in it instead (retail
/// `W8Item::container`): a bag lying in the world.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bag;

/// Somewhere an item can be put.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    Carried { member: Entity, at: CarriedAt },
    Pool { row: usize },
    Hand,
    Container(Entity),
    Ground { level: Entity, at: Vec3 },
}

impl Place {
    pub fn worn(member: Entity, slot: EquipSlot) -> Self {
        Self::Carried { member, at: CarriedAt::Worn(slot) }
    }

    pub fn packed(member: Entity, slot: usize) -> Self {
        Self::Carried { member, at: CarriedAt::Packed(slot) }
    }
}

/// Make an item from its definition: `amount` of it, or that many charges,
/// as its kind counts them. A count of nothing means one (retail's legacy
/// zero counts); no charges is a valid state. It is nowhere until it is
/// [`Put`] somewhere.
pub fn make(
    commands: &mut Commands,
    definition: &ItemDefinition,
    amount: u16,
    identified: bool,
) -> Entity {
    let counted = definition.quantity == QuantityKind::Stack;
    let mut item = commands.spawn((
        Item(definition.id),
        Known { identified: identified || definition.auto_identify, ..default() },
    ));
    if counted {
        item.insert(Count { of: amount.max(1) });
    } else if definition.quantity != QuantityKind::None {
        item.insert(Charges { left: amount });
    }
    if definition.container {
        item.insert(Bag);
    }
    if definition.cursed {
        item.insert(Cursed { released: false });
    }
    item.id()
}

/// How many of an item are rolled when it is found or made.
pub fn roll_amount(definition: &ItemDefinition, rng: &mut GameRng) -> u16 {
    if definition.quantity == QuantityKind::None {
        1
    } else {
        rng.roll(definition.initial_quantity) as u16
    }
}

/// The items there are and where they are, to read.
/// Those whose wearing changed since the system asking last looked:
/// something put on or taken off, or something worn that is not what it was
/// (out of shots, grown into a better one).
#[derive(SystemParam)]
pub struct Redressed<'w, 's> {
    wearing: Query<'w, 's, Entity, Changed<Carries>>,
    undressed: RemovedComponents<'w, 's, Carries>,
    changed: Query<
        'w,
        's,
        &'static CarriedBy,
        Or<(Changed<CarriedBy>, Changed<Item>, Changed<Charges>)>,
    >,
}

impl Redressed<'_, '_> {
    pub fn wearers(&mut self) -> bevy::ecs::entity::EntityHashSet {
        let mut wearers: bevy::ecs::entity::EntityHashSet = self.wearing.iter().collect();
        wearers.extend(self.undressed.read());
        wearers.extend(
            self.changed
                .iter()
                .filter(|held| matches!(held.at, CarriedAt::Worn(_)))
                .map(|held| held.member),
        );
        wearers
    }
}

#[derive(SystemParam)]
pub struct Items<'w, 's> {
    items: Query<
        'w,
        's,
        (&'static Item, Option<&'static Count>, Option<&'static Charges>, &'static Known),
    >,
    catalog: Option<Res<'w, Catalogs>>,
    carried: Query<'w, 's, &'static CarriedBy>,
    pooled: Query<'w, 's, &'static Pooled>,
    in_hand: Query<'w, 's, &'static InHand>,
    carriers: Query<'w, 's, &'static Carries>,
    pools: Query<'w, 's, &'static Pool>,
    hands: Query<'w, 's, &'static Hand>,
    stows: Query<'w, 's, &'static Stows>,
    stowed: Query<'w, 's, &'static Stowed>,
    hidden: Query<'w, 's, (), With<Hidden>>,
}

pub(crate) fn item_name(
    definition: &ItemDefinition,
    identified: bool,
    units: Option<u16>,
) -> String {
    let name = definition.known_name(identified);
    match units {
        Some(units) if units > 1 => format!("{name} ({units})"),
        _ => name.to_owned(),
    }
}

impl Items<'_, '_> {
    /// What a member wears in a slot.
    pub fn worn(&self, member: Entity, slot: EquipSlot) -> Option<Entity> {
        self.wearing(member).find(|&(worn, _)| worn == slot).map(|(_, item)| item)
    }

    pub fn worn_definition(&self, member: Entity, slot: EquipSlot) -> Option<&ItemDefinition> {
        self.definition(self.worn(member, slot)?)
    }

    fn wearable(&self, item: Entity) -> Option<&ItemDefinition> {
        self.definition(item).filter(|definition| definition.requires_worn())
    }

    /// Everything a member wears, with its slot.
    pub fn wearing(&self, member: Entity) -> impl Iterator<Item = (EquipSlot, Entity)> + '_ {
        self.carriers
            .get(member)
            .into_iter()
            .flat_map(Carries::iter)
            .filter_map(|item| Some((self.slot(item)?, item)))
    }

    /// What a member wears in the slots in use (the stored weapon set is
    /// not worn).
    pub fn in_use(&self, member: Entity) -> impl Iterator<Item = (EquipSlot, Entity)> + '_ {
        self.wearing(member).filter(|(slot, _)| slot.is_active())
    }

    /// A member's pack, slot by slot.
    pub fn pack(&self, member: Entity) -> [Option<Entity>; PACK_SLOTS] {
        self.carriers.get(member).map_or([None; PACK_SLOTS], |items| {
            items.pack(|item| self.carried.get(item).expect("a carried item").at)
        })
    }

    /// The items a member carries, when slot order does not matter.
    pub(crate) fn possessions(&self, member: Entity) -> impl Iterator<Item = Entity> + '_ {
        self.carriers.get(member).into_iter().flat_map(Carries::iter)
    }

    /// One traversal for consumers that need both sets of display slots.
    pub(crate) fn slots(
        &self,
        member: Entity,
    ) -> ([Option<Entity>; PACK_SLOTS], enum_map::EnumMap<EquipSlot, Option<Entity>>) {
        let mut pack = [None; PACK_SLOTS];
        let mut worn = enum_map::EnumMap::<EquipSlot, Option<Entity>>::default();
        for item in self.possessions(member) {
            match self.carried.get(item).expect("a carried item").at {
                CarriedAt::Packed(slot) => pack[slot] = Some(item),
                CarriedAt::Worn(slot) => {
                    worn[slot].get_or_insert(item);
                }
            }
        }
        (pack, worn)
    }

    /// Everything a member carries: what they wear, then their pack in order.
    pub fn carried(&self, member: Entity) -> impl Iterator<Item = Entity> + '_ {
        let worn = self.wearing(member).map(|(_, item)| item);
        worn.chain(self.pack(member).into_iter().flatten())
    }

    /// A party's pool, top row first.
    pub fn pool(&self, party: Entity) -> &[Entity] {
        self.pools.get(party).map_or(&[], |pool| pool.0.as_slice())
    }

    /// What a container, or a bag lying in the world, holds.
    pub fn stowed(&self, container: Entity) -> &[Entity] {
        self.stows.get(container).map_or(&[], |stows| stows.0.as_slice())
    }

    pub fn stowed_at(&self, item: Entity) -> Option<Entity> {
        self.stowed.get(item).ok().map(|owner| owner.0)
    }

    /// Whether a lying item has not been found yet.
    pub fn hidden(&self, item: Entity) -> bool {
        self.hidden.contains(item)
    }

    /// What a party has in hand.
    pub fn held(&self, party: Entity) -> Option<Entity> {
        self.hands.get(party).ok()?.0.first().copied()
    }

    /// The carried position, without searching through anyone's inventory.
    pub fn carried_at(&self, item: Entity) -> Option<(Entity, CarriedAt)> {
        self.carried.get(item).ok().map(|held| (held.member, held.at))
    }

    /// The item occupying a party inventory destination.
    pub fn at(&self, party: Entity, place: Place) -> Option<Entity> {
        match place {
            Place::Carried { member, at: CarriedAt::Worn(slot) } => self.worn(member, slot),
            Place::Carried { member, at: CarriedAt::Packed(slot) } => {
                self.pack(member).get(slot).copied().flatten()
            }
            Place::Pool { row } => self.pool(party).get(row).copied(),
            Place::Hand => self.held(party),
            _ => None,
        }
    }

    /// The UI position of an item held by the party.
    pub fn place(&self, item: Entity) -> Option<Place> {
        if let Some((member, at)) = self.carried_at(item) {
            return Some(Place::Carried { member, at });
        }
        if let Ok(&Pooled(party)) = self.pooled.get(item) {
            let row = self.pool(party).iter().position(|&row| row == item)?;
            return Some(Place::Pool { row });
        }
        self.in_hand.contains(item).then_some(Place::Hand)
    }

    /// Whom an item is worn or packed by.
    pub fn bearer(&self, item: Entity) -> Option<Entity> {
        Some(self.carried.get(item).ok()?.member)
    }

    /// The slot an item is worn in.
    pub fn slot(&self, item: Entity) -> Option<EquipSlot> {
        match self.carried.get(item).ok()?.at {
            CarriedAt::Worn(slot) => Some(slot),
            CarriedAt::Packed(_) => None,
        }
    }

    /// Whether an item is in a party's pool.
    pub fn pooled(&self, item: Entity) -> bool {
        self.pooled.contains(item)
    }

    /// Which definition an item was made from.
    pub fn id(&self, item: Entity) -> Option<ItemId> {
        self.items.get(item).ok().map(|(&Item(id), ..)| id)
    }

    /// The spell using an item casts, if it casts one.
    pub fn casts(&self, item: Entity) -> Option<&ItemDefinition> {
        self.definition(item).filter(|item| item.spell.is_some())
    }

    pub fn definition(&self, item: Entity) -> Option<&ItemDefinition> {
        self.definition_for(self.id(item)?)
    }

    pub fn obscurity(&self, item: Entity) -> Option<u8> {
        Some(self.definition(item)?.identify_difficulty)
    }

    pub fn flammable(&self, item: Entity) -> Option<(EquipClass, u32)> {
        let (id, units) = self.id_and_units(item)?;
        let class = self.definition_for(id)?.class;
        matches!(class, EquipClass::Potion | EquipClass::Scroll | EquipClass::Spellbook)
            .then_some((class, units))
    }

    /// What the party knows of an item.
    pub fn known(&self, item: Entity) -> Option<Known> {
        self.items.get(item).ok().map(|(.., known)| *known)
    }

    /// How many an item stands for, if it stacks.
    pub fn count(&self, item: Entity) -> Option<u16> {
        self.items.get(item).ok()?.1.map(|count| count.of)
    }

    /// The uses or shots an item has left, if it counts them.
    pub fn charges(&self, item: Entity) -> Option<u16> {
        self.items.get(item).ok()?.2.map(|charges| charges.left)
    }

    /// How many an item stands for.
    pub fn units(&self, item: Entity) -> u32 {
        self.items.get(item).map_or(0, |(_, count, ..)| u32::from(Count::units(count)))
    }

    pub(crate) fn id_and_units(&self, item: Entity) -> Option<(ItemId, u32)> {
        let (&Item(id), count, ..) = self.items.get(item).ok()?;
        Some((id, u32::from(Count::units(count))))
    }

    pub(crate) fn units_of(&self, item: Entity, id: ItemId) -> Option<u32> {
        let (actual, units) = self.id_and_units(item)?;
        (actual == id).then_some(units)
    }

    pub(crate) fn definition_and_charges(
        &self,
        item: Entity,
    ) -> Option<(&ItemDefinition, Option<u16>)> {
        let (&Item(id), _, charges, _) = self.items.get(item).ok()?;
        Some((self.definition_for(id)?, charges.map(|charges| charges.left)))
    }

    pub(crate) fn catalog_changed(&self) -> bool {
        self.catalog.as_ref().is_some_and(|catalog| catalog.is_changed())
    }

    pub(crate) fn definition_for(&self, id: ItemId) -> Option<&ItemDefinition> {
        self.catalog.as_ref()?.items.get(id)
    }

    /// What an item weighs, all of it.
    pub fn weight(&self, item: Entity) -> u32 {
        let Ok((&Item(id), count, ..)) = self.items.get(item) else { return 0 };
        self.catalog
            .as_ref()
            .and_then(|c| c.items.get(id))
            .map_or(0, |item| u32::from(item.weight) * u32::from(Count::units(count)))
    }

    /// What an item is called, as far as the party knows it.
    pub fn name(&self, item: Entity, count: bool) -> Option<String> {
        let (&Item(id), count_of, _, known) = self.items.get(item).ok()?;
        Some(item_name(
            self.definition_for(id)?,
            known.identified,
            count.then_some(count_of).flatten().map(|count| count.of),
        ))
    }

    pub(crate) fn definition_and_count(
        &self,
        item: Entity,
    ) -> Option<(&ItemDefinition, Option<u16>)> {
        let (&Item(id), count, ..) = self.items.get(item).ok()?;
        Some((self.definition_for(id)?, count.map(|count| count.of)))
    }

    pub(crate) fn details(
        &self,
        item: Entity,
    ) -> Option<(&ItemDefinition, Known, Option<u16>, Option<u16>)> {
        let (&Item(id), count, charges, known) = self.items.get(item).ok()?;
        Some((
            self.definition_for(id)?,
            *known,
            count.map(|count| count.of),
            charges.map(|charges| charges.left),
        ))
    }

    /// Whether two are stacks of the same thing, which meet by joining (if
    /// the party knows them alike) and never by changing places.
    pub fn alike(&self, a: Entity, b: Entity) -> bool {
        let (item, count, ..) = self.items.get(a).expect("an item");
        let (other, theirs, ..) = self.items.get(b).expect("an item");
        a != b && count.is_some() && theirs.is_some() && item == other
    }

    /// How many of `source` could join `target`: they are alike (made from
    /// the same definition, known the same) and stack, up to the limit.
    pub fn room(&self, target: Entity, source: Entity) -> u16 {
        self.stack_space(source).1(target)
    }

    /// Reuse a source stack's identity, count and limit across a destination scan.
    fn stack_space(&self, source: Entity) -> (u32, impl Fn(Entity) -> u16 + '_) {
        let (item, count, _, known) = self.items.get(source).expect("an item");
        let key = StackKey::new(*item, *known);
        let limit =
            count.and_then(|_| self.definition_for(item.0)).map_or(0, |item| item.stack_limit);
        let room = move |target| {
            if limit == 0 || target == source {
                return 0;
            }
            let (item, count, _, known) = self.items.get(target).expect("an item");
            count
                .filter(|_| StackKey::new(*item, *known) == key)
                .map_or(0, |count| space(u16::from(limit), count.of))
        };
        (u32::from(Count::units(count)), room)
    }

    pub fn free_pack_slot(&self, member: Entity) -> Option<usize> {
        self.pack(member).iter().position(Option::is_none)
    }
}

/// Whether an item's shape fits a slot (retail `GetItemEquipSlotMask`),
/// accounting for the slots that this move empties.
fn fits<'a>(
    item: &ItemDefinition,
    slot: EquipSlot,
    worn: impl Fn(EquipSlot) -> Option<&'a ItemDefinition>,
    vacating: &[EquipSlot],
) -> bool {
    use EquipClass::*;
    use EquipSlot as Slot;
    let worn = |slot| if vacating.contains(&slot) { None } else { worn(slot) };
    let main = matches!(slot, Slot::Primary | Slot::AlternatePrimary);
    let off = matches!(slot, Slot::Secondary | Slot::AlternateSecondary);
    let off_free = || off && worn(slot.partner().unwrap()).is_none_or(|main| !main.two_handed);
    match item.class {
        ShortWeapon | ExtendedWeapon | ThrownWeapon | RangedWeapon => {
            item.weapon_skill.is_some()
                && if item.two_handed {
                    main && worn(slot.partner().unwrap()).is_none()
                } else {
                    main || (item.off_hand && off_free())
                }
        }
        Ammunition | Shield => off_free(),
        Torso => slot == Slot::Torso,
        Legs => slot == Slot::Legs,
        Head => slot == Slot::Head,
        Hands => slot == Slot::Hands,
        Feet => slot == Slot::Feet,
        Cloak => slot == Slot::Cloak,
        Misc => matches!(slot, Slot::Misc1 | Slot::Misc2),
        _ => false,
    }
}

/// Whether `other` may be held with the ranged weapon `ranged` as what it
/// shoots (retail `CompatiblePartnerItems`): one of the kinds it takes.
pub fn partners(ranged: &ItemDefinition, other: &ItemDefinition) -> bool {
    takes(ranged.id, ranged.kind, other.kind, other.class)
}

pub(crate) fn takes(id: ItemId, kind: ItemKind, ammo: ItemKind, class: EquipClass) -> bool {
    WEAPONS
        .takes(id, kind)
        .iter()
        .any(|entry| entry.kind == ammo && entry.class.is_none_or(|needed| needed == class))
}

/// Whether two items can share a weapon set (retail `CanHoldItemsTogether`):
/// nothing pairs with a two-handed item, a ranged weapon or ammunition by
/// what each takes, and two weapons by their reach.
pub fn hold_together(a: &ItemDefinition, b: &ItemDefinition) -> bool {
    use EquipClass::*;
    if a.two_handed || b.two_handed {
        return false;
    }
    if a.class == RangedWeapon || b.class == Ammunition {
        return partners(a, b);
    }
    if b.class == RangedWeapon || a.class == Ammunition {
        return partners(b, a);
    }
    u8::from(a.class) >= u8::from(Ammunition)
        || u8::from(b.class) >= u8::from(Ammunition)
        || a.reach == b.reach
}

/// Put some of one stack onto another alike: as many as it has room for.
/// The source emptied is gone. How many moved.
fn space(capacity: u16, held: u16) -> u16 {
    capacity.saturating_sub(held)
}

fn stack(commands: &mut Commands, onto: Entity, from: Entity) {
    commands.queue(move |world: &mut World| {
        receive(world, None, from, u16::MAX, [onto], None);
    });
}

/// An item goes to a place, leaving wherever it was. Whoever asks has
/// checked that it may (see [`fits`]); this only moves it.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Put {
    #[event_target]
    pub item: Entity,
    pub at: Place,
}

fn put(event: On<Put>, mut commands: Commands) {
    let Put { item, at } = *event;
    commands.queue(move |world: &mut World| {
        let party = match at {
            Place::Pool { .. } | Place::Hand => {
                world.query_filtered::<Entity, With<Party>>().single(world).ok()
            }
            _ => None,
        };
        put_at(world, item, at, party, false);
    });
}

/// Move only the current location. Keep Bevy's relationship indices and
/// ordered pool up to date at the point the item changes hands.
fn party_owns(item: &EntityWorldMut) -> bool {
    item.contains::<Pooled>()
        || item.contains::<InHand>()
        || item
            .get::<CarriedBy>()
            .is_some_and(|carry| item.world().get::<PartyMember>(carry.member).is_some())
}

fn put_at(world: &mut World, item: Entity, at: Place, party: Option<Entity>, already_owned: bool) {
    let Ok(mut moved) = world.get_entity_mut(item) else { return };
    let was_mine = already_owned || party_owns(&moved);
    let mine = match at {
        Place::Carried { member, .. } => moved.world().get::<PartyMember>(member).is_some(),
        Place::Hand | Place::Pool { .. } => true,
        _ => false,
    };
    let acquired = (mine && !was_mine).then(|| moved.get::<Item>().map(|item| item.0)).flatten();
    if let Some(carried) = moved.get::<CarriedBy>() {
        if !matches!(at, Place::Carried { member, .. } if member == carried.member) {
            moved.remove::<CarriedBy>();
        }
    } else if moved.contains::<Pooled>() {
        if !matches!(at, Place::Pool { .. }) {
            moved.remove::<Pooled>();
        }
    } else if moved.contains::<InHand>() {
        if at != Place::Hand {
            moved.remove::<InHand>();
        }
    } else if moved.contains::<Stowed>() {
        if !matches!(at, Place::Container(_)) {
            moved.remove::<Stowed>();
        }
    } else if moved.contains::<Lying>() {
        if matches!(at, Place::Ground { .. }) {
            moved.remove::<Hidden>();
        } else {
            moved.remove::<(Lying, Hidden, LevelOwned, Transform)>();
        }
    }
    match at {
        Place::Carried { member, at } => {
            if matches!(at, CarriedAt::Worn(_))
                && let Some(mut curse) = moved.get_mut::<Cursed>()
            {
                curse.released = false;
            }
            moved.insert(CarriedBy { member, at });
        }
        Place::Pool { row } => {
            world.entity_mut(party.expect("the party")).insert_related::<Pooled>(row, &[item]);
        }
        Place::Hand => {
            moved.insert(InHand(party.expect("the party")));
        }
        Place::Container(container) => {
            moved.insert(Stowed(container));
        }
        Place::Ground { level, at } => {
            moved.insert((Lying, LevelOwned(level), Transform::from_translation(at)));
        }
    }
    if let Some(id) = acquired {
        world.trigger(Acquired(id));
    }
}

/// Move a proper part without ever putting a copy into the source's slot.
fn split_at(
    world: &mut World,
    stack: Entity,
    amount: u16,
    at: Place,
    party: Option<Entity>,
) -> Entity {
    let mut source = world.entity_mut(stack);
    let was_mine = party_owns(&source);
    let id = *source.get::<Item>().expect("a stack");
    let known = *source.get::<Known>().expect("an item");
    let curse = source.get::<Cursed>().copied();
    source.get_mut::<Count>().expect("a stack").of -= amount;
    let mut piece = world.spawn((id, known, Count { of: amount }));
    if let Some(curse) = curse {
        piece.insert(curse);
    }
    let piece = piece.id();
    put_at(world, piece, at, party, was_mine);
    piece
}

fn matching_stack(world: &World, item: Entity, key: StackKey) -> Option<&Count> {
    let count = world.get::<Count>(item)?;
    (StackKey::new(*world.get::<Item>(item)?, *world.get::<Known>(item)?) == key).then_some(count)
}

/// Buy from these exact stacks or bundles. Capacity is checked before any
/// stock moves; each source remainder takes one row, even if overfull.
pub(crate) fn buy(world: &mut World, party: Entity, sources: &[(Entity, u16)]) -> bool {
    let Some(&(first, _)) = sources.first() else { return true };
    let id = *world.get::<Item>(first).expect("merchant stock");
    let definition = &world.resource::<Catalogs>().items[id.0];
    let limit = if definition.quantity == QuantityKind::Stack {
        u16::from(definition.stack_limit)
    } else {
        0
    };
    let rows = world.get::<Pool>(party).map_or(&[][..], |pool| &pool.0);
    let mut free = POOL_LIMIT.saturating_sub(rows.len());
    // Pool rows are tried from the top. Newly inserted rows go on top too.
    let mut room = Vec::new();
    if limit != 0 {
        let key = StackKey { id, identified: true };
        room.extend(rows.iter().rev().filter_map(|&row| {
            let count = matching_stack(world, row, key)?;
            let room = space(limit, count.of);
            (room > 0).then_some((Ok(row), room))
        }));
    }
    let mut merges = Vec::new();
    let mut placements = Vec::with_capacity(sources.len());
    for (index, &(_, amount)) in sources.iter().enumerate() {
        let start = merges.len();
        let mut left = amount;
        while left > 0 {
            let Some((target, available)) = room.last_mut() else { break };
            let moved = left.min(*available);
            merges.push((*target, moved));
            *available -= moved;
            left -= moved;
            if *available == 0 {
                room.pop();
            }
        }
        if left > 0 {
            if free == 0 {
                return false;
            }
            free -= 1;
            let available = space(limit, left);
            if available > 0 {
                room.push((Err(index), available));
            }
        }
        placements.push((start..merges.len(), left));
    }
    let mut moved_rows = Vec::with_capacity(placements.len());
    let at = Place::Pool { row: 0 };
    for (&(source, amount), (into, left)) in sources.iter().zip(placements) {
        if amount == 0 {
            moved_rows.push(source);
            continue;
        }
        for &(target, units) in &merges[into] {
            let target = target.unwrap_or_else(|index| moved_rows[index]);
            world.get_mut::<Count>(target).unwrap().of += units;
        }
        let row = if let Some(mut count) = world.get_mut::<Count>(source) {
            count.of -= amount - left;
            if count.of == 0 {
                world.despawn(source);
                source
            } else if left == 0 {
                source
            } else if left < count.of {
                split_at(world, source, left, at, Some(party))
            } else {
                put_at(world, source, at, Some(party), false);
                source
            }
        } else {
            put_at(world, source, at, Some(party), false);
            source
        };
        moved_rows.push(row);
    }
    true
}

pub(crate) fn sell(world: &mut World, item: Entity, amount: u16, merchant: Entity) {
    let at = Place::Container(merchant);
    let sold = if world.get::<Count>(item).is_some_and(|count| amount < count.of) {
        split_at(world, item, amount, at, None)
    } else {
        put_at(world, item, at, None, false);
        item
    };
    world.get_mut::<Known>(sold).expect("an item").identified = true;
    if world.get::<Charges>(sold).is_some() {
        let id = world.get::<Item>(sold).expect("an item").0;
        let capacity = world.resource::<Catalogs>().items[id].full_quantity();
        world
            .get_mut::<Charges>(sold)
            .expect("a charged item")
            .set_if_neq(Charges { left: capacity });
    }
}

/// A gun or a charged thing is loaded from what loads it (retail
/// `MergeItemUses`): as many charges as it has room for, spent from the
/// source one at a time. An overfull one takes none.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Load {
    #[event_target]
    pub into: Entity,
    pub from: Entity,
}

fn load(
    event: On<Load>,
    mut stock: Query<(&Item, Option<&mut Charges>, Option<&mut Count>)>,
    catalog: Res<Catalogs>,
    mut commands: Commands,
) -> Result {
    // Only what holds charges is loaded.
    let (&Item(target), Some(&taking), _) = stock.get(event.into)? else { return Ok(()) };
    let (&Item(id), charges, count) = stock.get(event.from)?;
    let stacked = count.map(|count| count.of);
    let Some(available) = stacked.or(charges.map(|from| from.left)) else { return Ok(()) };
    let capacity = catalog.items[target].full_quantity();
    let moved = available.min(space(capacity, taking.left));
    let left = available - moved;
    if moved > 0 {
        if let (_, Some(mut into), _) = stock.get_mut(event.into)? {
            into.left += moved;
        }
        match stock.get_mut(event.from)? {
            (_, _, Some(mut count)) => count.of = left,
            (_, Some(mut charges), None) => charges.left = left,
            _ => {}
        }
    }
    if left == 0
        && (stacked.is_some() || !catalog.items.get(id).is_some_and(ItemDefinition::keeps_empty))
    {
        commands.entity(event.from).despawn();
    }
    Ok(())
}

/// An item is used: a charge is spent, or one of a stack, or the thing
/// itself; or `amount` of them, as far as it has. Spent out, it is gone,
/// unless it keeps when empty.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Spend {
    #[event_target]
    pub item: Entity,
    pub amount: u16,
}

fn spend(
    event: On<Spend>,
    mut items: Query<(&Item, Option<&mut Charges>, Option<&mut Count>)>,
    catalog: Res<Catalogs>,
    mut commands: Commands,
) -> Result {
    let (&Item(id), charges, count) = items.get_mut(event.item)?;
    let definition = catalog.items.get(id);
    let gone = match (charges, count) {
        (Some(mut charges), _) => {
            let left = charges.left.saturating_sub(event.amount);
            charges.set_if_neq(Charges { left });
            left == 0 && !definition.is_some_and(ItemDefinition::keeps_empty)
        }
        (None, Some(mut count)) => {
            let of = count.of.saturating_sub(event.amount);
            count.set_if_neq(Count { of });
            of == 0
        }
        (None, None) => definition.is_some_and(|item| item.class == EquipClass::Drink),
    };
    if gone {
        commands.entity(event.item).despawn();
    }
    Ok(())
}

/// Some of an item leave the party for good, sold, given away or burnt: that
/// many of a stack, or all of anything else.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Lose {
    #[event_target]
    pub item: Entity,
    pub amount: u16,
}

fn lose(event: On<Lose>, mut counts: Query<&mut Count>, mut commands: Commands) {
    let gone = match counts.get_mut(event.item) {
        Ok(mut count) => {
            let of = count.of.saturating_sub(event.amount);
            count.set_if_neq(Count { of });
            of == 0
        }
        Err(_) => true,
    };
    if gone {
        commands.entity(event.item).despawn();
    }
}

/// An item comes to the party: to a member if one is named, into what they
/// carry alike and then their first free pack slot; and to the pool, into
/// rows alike and then a new row at its top. The pool is tried first when
/// it is to be preferred, otherwise after the member. What nobody has room
/// for stays where it was.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Give {
    /// A partial transfer moves at most this many units, leaving the rest in place.
    pub limit: Option<u16>,
    #[event_target]
    pub item: Entity,
    pub to: Option<Entity>,
    pub pool_first: bool,
    /// Whether the party is told who took it, or that nobody could.
    pub told: bool,
}

impl Give {
    pub fn to_pool(item: Entity) -> Self {
        Self { item, limit: None, to: None, pool_first: true, told: false }
    }

    pub fn to_member(item: Entity, member: Entity) -> Self {
        Self { to: Some(member), pool_first: false, ..Self::to_pool(item) }
    }
}

/// Fill matching stacks in order, then put the remainder in a free slot.
fn receive(
    world: &mut World,
    party: Option<Entity>,
    item: Entity,
    amount: u16,
    onto: impl IntoIterator<Item = Entity>,
    vacant: Option<Place>,
) -> u16 {
    let Some((&id, &known)) = world.get::<Item>(item).zip(world.get::<Known>(item)) else {
        return amount;
    };
    let stock = world.get::<Count>(item).map(|count| count.of);
    let mut left = amount.min(stock.unwrap_or(1));
    let offered = left;
    if let Some(stock) = stock {
        let limit = u16::from(world.resource::<Catalogs>().items[id.0].stack_limit);
        let key = StackKey::new(id, known);
        for target in onto {
            if left == 0 {
                break;
            }
            if target == item {
                continue;
            }
            let Some(count) = matching_stack(world, target, key) else {
                continue;
            };
            let moved = left.min(space(limit, count.of));
            if moved > 0 {
                world.get_mut::<Count>(target).unwrap().of += moved;
                left -= moved;
            }
        }
        let merged = offered - left;
        if merged == stock {
            world.despawn(item);
            return 0;
        }
        let remaining = stock - merged;
        if merged != 0 {
            world.get_mut::<Count>(item).unwrap().of = remaining;
        }
        if let Some(at) = vacant
            && (1..remaining).contains(&left)
        {
            split_at(world, item, left, at, party);
            return 0;
        }
    }
    if let Some(at) = vacant.filter(|_| left != 0) {
        put_at(world, item, at, party, false);
        return 0;
    }
    left
}

fn fill_pool(
    world: &mut World,
    party: Entity,
    item: Entity,
    amount: u16,
    row: Option<usize>,
) -> u16 {
    let rows = world.get::<Pool>(party).map_or_else(Vec::new, |pool| pool.0.clone());
    let first = row.and_then(|row| rows.get(row).copied());
    let row = row.unwrap_or(0).min(rows.len());
    let onto = first.into_iter().chain(rows.iter().copied().filter(|&e| Some(e) != first));
    let vacant = (rows.len() < POOL_LIMIT).then_some(Place::Pool { row });
    receive(world, Some(party), item, amount, onto, vacant)
}

fn fill_pack(
    world: &mut World,
    party: Option<Entity>,
    item: Entity,
    amount: u16,
    member: Entity,
    first: Option<Entity>,
) -> u16 {
    let Some(carries) = world.get::<Carries>(member) else {
        return receive(world, party, item, amount, [], Some(Place::packed(member, 0)));
    };
    let location = |item| world.get::<CarriedBy>(item).expect("a carried item").at;
    let mut packed = [None; PACK_SLOTS];
    let mut dressed = Vec::new();
    for item in carries.iter() {
        match location(item) {
            CarriedAt::Packed(slot) => packed[slot] = Some(item),
            CarriedAt::Worn(_) => dressed.push(item),
        }
    }
    let vacant = packed.iter().position(Option::is_none).map(|slot| Place::packed(member, slot));
    receive(
        world,
        party,
        item,
        amount,
        first.into_iter().chain(
            dressed.into_iter().chain(packed.into_iter().flatten()).filter(|e| Some(*e) != first),
        ),
        vacant,
    )
}

fn give(event: On<Give>, party: Single<Entity, With<Party>>, mut commands: Commands) {
    let Give { item, to, pool_first, told, limit } = *event;
    let party = *party;
    commands.queue(move |world: &mut World| {
        let Some((&Item(id), known)) = world.get::<Item>(item).zip(world.get::<Known>(item)) else {
            return;
        };
        let name = told.then(|| {
            world.resource::<Catalogs>().items[id].known_name(known.identified).to_owned()
        });
        let stock = Count::units(world.get::<Count>(item));
        let mut left = limit.unwrap_or(stock).min(stock);
        let mut taker = None;
        let destinations =
            if pool_first { [Some(None), to.map(Some)] } else { [to.map(Some), Some(None)] };
        for member in destinations.into_iter().flatten() {
            if left == 0 {
                break;
            }
            let remaining = if let Some(member) = member {
                fill_pack(world, Some(party), item, left, member, None)
            } else {
                fill_pool(world, party, item, left, None)
            };
            if remaining < left {
                taker = Some(member);
            }
            left = remaining;
        }
        if let Some(name) = name {
            if let Some(member) = taker {
                let member = member.and_then(|m| world.get::<Identity>(m)).map(|c| c.name.clone());
                world.write_message(ItemNews::Takes { member, item: name });
            }
            if left > 0 {
                world.write_message(ItemNews::NoRoom);
            }
        }
    });
}

/// The party's hand meets a place: what is held goes there and what was
/// there comes to hand. Alike things stack instead, and what loads a gun
/// loads it. A slot refuses what does not fit it, what its wearer may not
/// use and what the other hand rules out, and a cursed thing worn in use
/// refuses to leave.
#[derive(Event, Clone, Copy, Debug)]
pub struct Swap(pub Place);

/// A swap that was refused, and why.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused(pub Refusal);

fn swap(
    event: On<Swap>,
    party: Single<Entity, With<Party>>,
    items: Items,
    curses: Query<&Cursed>,
    members: Query<((&Calling, &Birth), &Attributes, &Skills, &Vitals), With<PartyMember>>,
    mut refused: MessageWriter<Refused>,
    mut commands: Commands,
) {
    let (Swap(at), party) = (*event, *party);
    let held = items.held(party);
    let outcome = match at {
        Place::Pool { row } => {
            match (held, items.at(party, at)) {
                (None, None) => Err(Refusal::Nothing),
                (None, Some(there)) => {
                    commands.trigger(Put { item: there, at: Place::Hand });
                    Ok(())
                }
                (Some(held), there) if there.is_some_and(|gun| loads(&items, gun, held)) => {
                    commands.trigger(Load { into: there.unwrap(), from: held });
                    Ok(())
                }
                // The row it is dropped on fills first, then the rest, then
                // it takes a row of its own there.
                (Some(held), _) => {
                    commands.queue(move |world: &mut World| {
                        let amount = Count::units(world.get::<Count>(held));
                        if fill_pool(world, party, held, amount, Some(row)) == amount {
                            world.write_message(Refused(Refusal::NoRoom));
                        }
                    });
                    Ok(())
                }
            }
        }
        Place::Carried { member, .. } => {
            carry(member, party, at, held, &items, &curses, &members, &mut commands)
        }
        Place::Hand | Place::Container(_) | Place::Ground { .. } => Err(Refusal::Nothing),
    };
    if let Err(refusal) = outcome {
        refused.write(Refused(refusal));
    }
}

/// Whether `ammunition` is what loads `gun`.
fn loads(items: &Items, gun: Entity, ammo: Entity) -> bool {
    items.definition_and_charges(gun).is_some_and(|(gun, charges)| {
        charges.is_some()
            && WEAPONS.kind(gun.kind).and_then(|row| row.loaded_by).is_some_and(|accepts| {
                items.definition(ammo).is_some_and(|ammo| ammo.kind == accepts)
            })
    })
}

/// The hand meets something a member carries: a slot they wear in, or one
/// of their pack.
fn carry(
    member: Entity,
    party: Entity,
    at: Place,
    held: Option<Entity>,
    items: &Items,
    curses: &Query<&Cursed>,
    members: &Query<((&Calling, &Birth), &Attributes, &Skills, &Vitals), With<PartyMember>>,
    commands: &mut Commands,
) -> Result<(), Refusal> {
    let (character, attributes, skills, vitals) =
        members.get(member).map_err(|_| Refusal::Nothing)?;
    let admits = |item: &ItemDefinition| item.admits(character, attributes, skills);
    let there = items.at(party, at);
    let slot =
        if let Place::Carried { at: CarriedAt::Worn(slot), .. } = at { Some(slot) } else { None };
    if held.is_none() && there.is_none() {
        return Err(Refusal::Nothing);
    }
    // Only what its wearer may use goes on, or onto what is worn.
    let usable = |item: Entity| slot.is_none() || items.wearable(item).is_some_and(admits);
    if let (Some(held), Some(there)) = (held, there)
        && items.alike(there, held)
    {
        return if usable(held) && items.room(there, held) > 0 {
            stack(commands, there, held);
            Ok(())
        } else {
            Err(Refusal::DoesNotFit)
        };
    }
    // A cursed thing worn in use holds on while its wearer lives, and the
    // party learns of it by trying.
    let held_fast = |worn: Entity, slot: EquipSlot, commands: &mut Commands| {
        let cursed = curses.get(worn).is_ok_and(|curse| !curse.released);
        if cursed && slot.is_active() && !vitals.is_dead() {
            commands.entity(worn).entry::<Known>().and_modify(|mut known| known.curse = true);
            return Err(Refusal::Cursed);
        }
        Ok(())
    };
    if let (Some(slot), Some(there)) = (slot, there) {
        held_fast(there, slot, commands)?;
    }
    let Some(held) = held else {
        commands.trigger(Put { item: there.unwrap(), at: Place::Hand });
        return Ok(());
    };
    if let Some(gun) = there.filter(|&gun| loads(items, gun, held)) {
        if !usable(held) {
            return Err(Refusal::DoesNotFit);
        }
        commands.trigger(Load { into: gun, from: held });
        return Ok(());
    }
    let displaced = if let Some(slot) = slot {
        let coming =
            items.wearable(held).filter(|coming| admits(coming)).ok_or(Refusal::DoesNotFit)?;
        let worn = |slot| items.worn_definition(member, slot);
        // What the other hand holds may have to go.
        let partner = slot.partner().and_then(|other| Some((other, items.worn(member, other)?)));
        let displaced = partner.filter(|&(_, other)| {
            items.wearable(other).is_some_and(|other| !hold_together(coming, other))
        });
        let vacating = [slot, displaced.map_or(slot, |(other, _)| other)];
        if let Some((other, leaving)) = displaced {
            held_fast(leaving, other, commands)?;
        }
        if !fits(coming, slot, worn, &vacating) {
            return Err(Refusal::DoesNotFit);
        }
        if let Some((_, leaving)) = displaced
            && items.free_pack_slot(member).is_none()
            && items.pool(party).len() >= POOL_LIMIT
        {
            // With nowhere to place the item, it must fit by joining stacks.
            let (mut left, room) = items.stack_space(leaving);
            for onto in items
                .possessions(member)
                .filter(|&other| Some(other) != there)
                .chain(items.pool(party).iter().copied())
            {
                left = left.saturating_sub(u32::from(room(onto)));
                if left == 0 {
                    break;
                }
            }
            if left > 0 {
                return Err(Refusal::NoRoom);
            }
        }
        displaced.map(|(_, item)| item)
    } else {
        None
    };
    commands.trigger(Put { item: held, at });
    if let Some(there) = there {
        commands.trigger(Put { item: there, at: Place::Hand });
    }
    if let Some(item) = displaced {
        commands.trigger(Give::to_member(item, member));
    }
    Ok(())
}

/// The portrait of a member is clicked with something in hand: it is given
/// to them. One who cannot act takes nothing, and in a fight the pool is
/// tried first.
#[derive(Event, Clone, Copy, Debug)]
pub struct Pass {
    pub to: Entity,
}

fn pass(
    event: On<Pass>,
    party: Single<Entity, With<Party>>,
    items: Items,
    able: Query<(), (With<PartyMember>, With<crate::game::actors::CanAct>)>,
    members: Query<(), With<PartyMember>>,
    battle: Option<Res<Battle>>,
    mut commands: Commands,
) {
    let Pass { to } = *event;
    let Some(item) = items.held(*party).filter(|_| members.contains(to)) else { return };
    let eligible = able.contains(to);
    let pool_first = !eligible || battle.is_some();
    commands.trigger(Give {
        item,
        to: eligible.then_some(to),
        pool_first,
        told: true,
        limit: None,
    });
}

/// The party throws what it has in hand, and it comes to rest at a point of
/// the level in play. A crucial item is never thrown away: it stays in hand,
/// and the party is told.
#[derive(Event, Clone, Copy, Debug)]
pub struct Throw {
    pub at: Vec3,
}

fn throw(
    event: On<Throw>,
    party: Single<Entity, With<Party>>,
    level: Single<Entity, With<InPlay>>,
    items: Items,
    mut news: MessageWriter<ItemNews>,
    mut commands: Commands,
) {
    let Some(item) = items.held(*party) else { return };
    if items.definition(item).is_some_and(|item| item.crucial) {
        news.write(ItemNews::CannotDrop);
        return;
    }
    commands.trigger(Put { item, at: Place::Ground { level: *level, at: event.at } });
}

/// What the party is told of items coming to it and being put together.
#[derive(Message, Clone, Debug, PartialEq)]
pub enum ItemNews {
    Takes {
        member: Option<String>,
        item: String,
    },
    NoRoom,
    /// An item the party may not part with stays in hand instead of being
    /// thrown away (retail string 0x4ef).
    CannotDrop,
    /// Merging needs both items identified.
    Unidentified,
    /// Nothing is made from the two.
    CannotMerge,
    /// Two items were stacked or something was made of them.
    Merged,
    /// The member lacks the skill making it takes.
    Unskilled {
        member: String,
    },
    /// What a member wore they can no longer use, for want of an attribute
    /// or a skill if it is one of those; it goes to their pack or the pool
    /// (retail `UnequipUnusableItems`).
    Unusable {
        member: String,
        gender: Gender,
        item: String,
        lacks: Option<Lack>,
    },
    /// In a fight, the weapon sets swap only while a round is played or the
    /// party moves (retail string `0x1f6`).
    SwapsBlocked,
    /// Every member swapped weapon sets (`0x1ed`).
    AllSwapped,
    /// What came of swapping a member's weapon sets.
    WeaponSets {
        member: String,
        what: crate::game::inventory::weapon_sets::SwapNews,
    },
    /// A Gadgeteer was given their omnigun (tier 0) or it reached a tier
    /// (1 to 11 above the first).
    Omnigun {
        member: String,
        gender: Gender,
        tier: usize,
    },
}

/// Why something was not done with an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Nothing,
    Crucial,
    Cursed,
    DoesNotFit,
    HandFull,
    NoRoom,
}

/// The first item made from these two, in item order (retail scans every
/// record and takes the first whose ingredients match in either order).
pub fn made_from(catalog: &ItemCatalog, a: ItemId, b: ItemId) -> Option<(&ItemDefinition, Recipe)> {
    catalog.0.iter().find_map(|definition| {
        let recipe = definition.recipe?;
        (recipe.ingredients == [a, b] || recipe.ingredients == [b, a])
            .then_some((definition, recipe))
    })
}

/// The hand's item is merged with one the party has (retail `MergeItems`).
/// Both must be identified. When an item is made from the two and the
/// member has the skill it takes (practising it), both give up as many units
/// as the smaller stack holds (one of anything else), and the made item
/// takes the place of whichever is used up. Otherwise two of one item stack
/// together.
///
/// Deviations, recorded: retail puts the made item into an equipment slot
/// whatever it is, and loses it when the used-up ingredient was the pool's
/// last row; here it goes to the hand when the slot cannot hold it (the
/// merge is refused, changing nothing, when the hand stays full), and it
/// takes the row's place in the pool.
#[derive(Event, Clone, Copy, Debug)]
pub struct Merge {
    pub member: Entity,
    pub onto: Entity,
}

fn merge(
    event: On<Merge>,
    party: Single<Entity, With<Party>>,
    items: Items,
    characters: Query<
        ((&Calling, &Birth), &Identity, &Attributes, &Skills, &Vitals),
        With<PartyMember>,
    >,
    content: Res<Catalogs>,
    mut rng: ResMut<GameRng>,
    mut news: MessageWriter<ItemNews>,
    mut refused: MessageWriter<Refused>,
    mut commands: Commands,
) {
    let Merge { member, onto } = *event;
    let (Some(held), Ok((character, identity, attributes, skills, _))) =
        (items.held(*party), characters.get(member))
    else {
        refused.write(Refused(Refusal::Nothing));
        return;
    };
    let place = items.place(onto);
    let (Some(held_id), Some(onto_id), Some(place @ (Place::Carried { .. } | Place::Pool { .. }))) =
        (items.id(held), items.id(onto), place)
    else {
        refused.write(Refused(Refusal::Nothing));
        return;
    };
    if !items.known(held).is_some_and(|known| known.identified)
        || !items.known(onto).is_some_and(|known| known.identified)
    {
        news.write(ItemNews::Unidentified);
        return;
    }
    let made = made_from(&content.items, held_id, onto_id);
    let skilled = made.is_some_and(|(_, recipe)| {
        recipe.skill.is_none_or(|(skill, level)| skills[skill] >= u32::from(level))
    });
    let Some((product, recipe)) = made.filter(|_| skilled) else {
        if held_id == onto_id {
            if items.room(onto, held) > 0 {
                stack(&mut commands, onto, held);
                news.write(ItemNews::Merged);
            }
        } else if made.is_some() {
            news.write(ItemNews::Unskilled { member: identity.name.clone() });
        } else {
            news.write(ItemNews::CannotMerge);
        }
        return;
    };
    // Two stacks give up the smaller's units, which then holds the made
    // item; anything else gives up one, and the made item goes where the
    // non-stack was (the hand when both are).
    let (held_count, onto_count) = (items.count(held), items.count(onto));
    let (units, mut into_hand) = match (held_count, onto_count) {
        (Some(held), Some(onto)) => (held.min(onto), onto > held),
        (Some(_), None) => (1, false),
        _ => (1, true),
    };
    let held_survives = held_count.is_some_and(|count| count > units);
    if !into_hand && let Place::Carried { at: CarriedAt::Worn(slot), .. } = place {
        let worn = |slot| items.worn_definition(member, slot);
        let fits = product.requires_worn()
            && product.admits(character, attributes, skills)
            && fits(product, slot, worn, &[slot]);
        if !fits && held_survives {
            refused.write(Refused(Refusal::DoesNotFit));
            return;
        }
        into_hand = !fits;
    }
    if let Some((skill, level)) = recipe.skill {
        commands.trigger(Practise { member, skill, usage: u32::from(level / 10) });
    }
    for item in [held, onto] {
        commands.trigger(Lose { item, amount: units });
    }
    let amount = if product.quantity == QuantityKind::Stack {
        units
    } else {
        roll_amount(product, &mut rng)
    };
    let made = make(&mut commands, product, amount, false);
    let at = if into_hand { Place::Hand } else { place };
    commands.trigger(Put { item: made, at });
    news.write(ItemNews::Merged);
}

/// The party tries to identify an item (retail `PartyAttemptsToIdentifyItem`):
/// everyone alive and sane tries in turn, by their Artifacts skill. If any
/// succeeds the party knows what it is and its spell, and whether it binds
/// if they were far enough above its difficulty.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Identify {
    #[event_target]
    pub item: Entity,
}

fn identify(
    event: On<Identify>,
    items: Items,
    roster: Single<&PartyRoster, With<Party>>,
    members: Query<(&Skills, &Vitals, &crate::game::characters::Conditions)>,
    mut commands: Commands,
) -> Result {
    let Some(known) = items.known(event.item).filter(|known| !known.identified) else {
        return Ok(());
    };
    let Some(difficulty) = items.obscurity(event.item) else { return Ok(()) };
    let (mut identified, mut binding) = (false, false);
    for attempting in roster.iter() {
        let (skills, vitals, conditions) = members.get(attempting)?;
        if !conditions.lucid(vitals) {
            continue;
        }
        let Some(attempt) = identify_attempt(skills, difficulty) else { continue };
        identified = true;
        binding |= attempt.binding;
        if attempt.practises {
            commands.trigger(Practise { member: attempting, skill: Skill::Artifacts, usage: 2 });
        }
    }
    if identified {
        commands.entity(event.item).insert(Known {
            identified: true,
            spell: true,
            curse: known.curse || binding,
        });
    }
    Ok(())
}

/// What one member's go at identifying an item came to.
struct Identified {
    /// Far enough above the item's difficulty to tell whether it binds.
    binding: bool,
    /// Only just made, which practises Artifacts.
    practises: bool,
}

/// One member's go at identifying an item of this difficulty (retail
/// `TryIdentifyItemFor`): someone lucid manages it when a sixth of their
/// Artifacts reaches it. Higher difficulty never becomes easier
/// by overflowing a signed byte.
fn identify_attempt(skills: &Skills, difficulty: u8) -> Option<Identified> {
    let strength = skills[Skill::Artifacts] / 6;
    let difficulty = difficulty as u32;
    if difficulty > strength {
        return None;
    }
    let margin = strength - difficulty;
    Some(Identified { binding: margin >= 3, practises: (0..3).contains(&margin) })
}

/// Starting equipment may equip; ordinary receipt never does. An item of a
/// new member's starting set is worn where it belongs if its wearer may use
/// it and it fits there, joins what is alike worn there, or else goes to
/// their pack (retail `AddCharacterStartingEquipment`).
#[derive(Event, Clone, Copy, Debug)]
pub struct Outfit {
    pub member: Entity,
    pub item: Entity,
}

fn outfit(
    event: On<Outfit>,
    items: Items,
    characters: Query<((&Calling, &Birth), &Training, &Attributes, &Skills)>,
    mut commands: Commands,
) -> Result {
    let Outfit { member, item } = *event;
    let (character, training, attributes, skills) = characters.get(member)?;
    // What cannot be worn is not put on.
    let Some(coming) = items.wearable(item) else { return Ok(()) };
    let worn = |slot| items.worn_definition(member, slot);
    let slot = creation_slot(coming, &worn, training).filter(|slot| {
        coming.admits(character, attributes, skills) && fits(coming, *slot, worn, &[])
    });
    let worn = slot.map(|slot| (slot, items.worn(member, slot)));
    let id = coming.id;
    commands.queue(move |world: &mut World| {
        if let Some((slot, None)) = worn {
            put_at(world, item, Place::worn(member, slot), None, false);
        } else {
            let amount = Count::units(world.get::<Count>(item));
            let first = worn.and_then(|(_, item)| item);
            if fill_pack(world, None, item, amount, member, first) == amount {
                warn!("no room for {id:?} in their pack");
            }
        }
    });
    Ok(())
}

/// Where creation puts an item (retail `GetItemDefaultEquipSlot` with the
/// creation adjustments of `ChooseCharacterEquipSlot`). Moving a worn
/// weapon to the off hand to make room is not modelled.
fn creation_slot<'a>(
    coming: &ItemDefinition,
    worn: &impl Fn(EquipSlot) -> Option<&'a ItemDefinition>,
    training: &Training,
) -> Option<EquipSlot> {
    use EquipClass::*;
    let empty = |slot| worn(slot).is_none();
    let ranged_in = |slot| {
        worn(slot).is_some_and(|worn| worn.class == RangedWeapon && hold_together(worn, coming))
    };
    Some(match coming.class {
        ShortWeapon | ExtendedWeapon if empty(EquipSlot::Primary) => EquipSlot::Primary,
        ShortWeapon | ExtendedWeapon
            if training.0[Skill::DualWeapons] > 0 && empty(EquipSlot::Secondary) =>
        {
            EquipSlot::Secondary
        }
        RangedWeapon if empty(EquipSlot::Primary) && empty(EquipSlot::Secondary) => {
            EquipSlot::Primary
        }
        RangedWeapon
            if empty(EquipSlot::AlternatePrimary) && empty(EquipSlot::AlternateSecondary) =>
        {
            EquipSlot::AlternatePrimary
        }
        Ammunition if ranged_in(EquipSlot::Primary) => EquipSlot::Secondary,
        Ammunition if ranged_in(EquipSlot::AlternatePrimary) => EquipSlot::AlternateSecondary,
        ThrownWeapon => EquipSlot::AlternatePrimary,
        Shield => EquipSlot::Secondary,
        Misc => EquipSlot::Misc1,
        Torso => EquipSlot::Torso,
        Legs => EquipSlot::Legs,
        Head => EquipSlot::Head,
        Hands => EquipSlot::Hands,
        Feet => EquipSlot::Feet,
        Cloak => EquipSlot::Cloak,
        _ => return None,
    })
}

/// What a member carries, counting their share of the pool's weight (retail
/// `total_carried_weight` and `load_category`), as the last weighing left it.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Burden {
    /// Tenths of a pound.
    pub weight: u32,
    pub load: crate::game::characters::Load,
}

/// Share the pool's weight among the members and settle each member's load
/// (retail `RedistributePartyEncumbrance`), from what they carry now. Not in
/// a fight, which keeps the loads it began with until it ends.
pub(crate) fn weigh(
    party: Single<(Entity, &PartyRoster)>,
    items: Items,
    mut members: Query<(Entity, &Nature, &Vitals, &Attributes, &mut Burden)>,
) {
    let (party, roster) = *party;
    let mut loads: Vec<_> = members
        .iter_many_unique_mut(roster.iter())
        .matched()
        .map(|(member, nature, vitals, attributes, burden)| {
            let weight = items.possessions(member).map(|item| items.weight(item)).sum();
            let capacity = crate::game::characters::capacity(attributes, nature.carry_factor);
            (weight, capacity, !vitals.is_dead(), burden)
        })
        .collect();
    let pool = items.pool(party).iter().map(|&item| items.weight(item)).sum();
    distribute_pool(pool, &mut loads);
    for (weight, capacity, _, mut burden) in loads {
        burden.set_if_neq(Burden { weight, load: crate::game::characters::load(weight, capacity) });
    }
}

/// Half the pool's weight goes, one tenth of a pound at a time, to the
/// living member with the most free capacity in proportion, first on ties.
fn distribute_pool<T>(pool_weight: u32, loads: &mut [(u32, u32, bool, T)]) {
    for _ in 0..pool_weight / 2 {
        let best = loads
            .iter_mut()
            .filter(|(_, _, living, _)| *living)
            .map(|(weight, capacity, ..)| {
                let free = (*capacity as f32 - *weight as f32) * 100.0 / *capacity as f32;
                (weight, free)
            })
            .reduce(|best, candidate| if best.1 >= candidate.1 { best } else { candidate });
        let Some((weight, _)) = best else { break };
        *weight += 1;
    }
}

/// The party has just acquired this item. Moving it within the party is not an acquisition.
#[derive(Event, Clone, Copy, Debug)]
pub(crate) struct Acquired(pub ItemId);

fn joined_party(joined: On<Add<PartyMember>>, items: Items, mut commands: Commands) {
    for id in items.carried(joined.entity).filter_map(|item| items.id(item)) {
        commands.trigger(Acquired(id));
    }
}

pub fn plugin(app: &mut App) {
    // What a body wears and packs, and what a container stows, is set aside
    // with it.
    crate::game::world::aside::follows::<CarriedBy>(app);
    crate::game::world::aside::follows::<Stowed>(app);
    app.add_systems(crate::game::actors::Settle, shed_unusable.after(crate::game::actors::Written))
        .add_observer(joined_party)
        .add_message::<Refused>()
        .add_message::<ItemNews>()
        .add_observer(put)
        .add_observer(load)
        .add_observer(spend)
        .add_observer(lose)
        .add_observer(give)
        .add_observer(swap)
        .add_observer(pass)
        .add_observer(throw)
        .add_observer(merge)
        .add_observer(identify)
        .add_observer(outfit);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use enumset::EnumSet;

    use crate::content::characters::Profession;
    use crate::content::items::ItemCatalog;
    use crate::game::characters::born;

    const ARROWS: ItemId = ItemId(0);
    const BOW: ItemId = ItemId(1);
    const SHIELD: ItemId = ItemId(2);
    const RING: ItemId = ItemId(3);

    /// A party of one in a world with a quiver's worth of definitions.
    fn party() -> (World, Entity, Entity) {
        let anyone = |name: &str, class, kind| ItemDefinition {
            name: name.to_owned(),
            class,
            kind,
            professions: EnumSet::all(),
            races: EnumSet::all(),
            genders: EnumSet::all(),
            weapon_skill: Some(Skill::Bow),
            weight: 2,
            ..default()
        };
        let mut definitions = vec![
            ItemDefinition {
                quantity: QuantityKind::Stack,
                stack_limit: 100,
                ..anyone("Arrows", EquipClass::Ammunition, ItemKind::ARROW)
            },
            anyone("Longbow", EquipClass::RangedWeapon, ItemKind::LONGBOW),
            anyone("Shield", EquipClass::Shield, ItemKind::DAGGER),
            ItemDefinition { cursed: true, ..anyone("Ring", EquipClass::Misc, ItemKind::DAGGER) },
        ];
        for (id, definition) in definitions.iter_mut().enumerate() {
            definition.id = ItemId(id as u16);
        }
        let mut app = App::new();
        app.add_plugins(plugin)
            .add_observer(crate::game::world::containers::emptied)
            .insert_resource(Catalogs { items: ItemCatalog(definitions), ..default() })
            .insert_resource(GameRng::seeded(1));
        let world = app.world_mut();
        let sheet =
            born("Vi", crate::content::characters::Race::Human, Gender::Female, Profession::Ranger);
        let party = world.spawn(crate::game::party::roster::Party).id();
        let member = world.spawn((sheet, PartyMember(party))).id();
        (std::mem::take(world), member, party)
    }

    fn new(world: &mut World, id: ItemId, amount: u16) -> Entity {
        let item = world
            .run_system_once(move |mut commands: Commands, content: Res<Catalogs>| {
                make(&mut commands, &content.items[id], amount, true)
            })
            .unwrap();
        world.flush();
        item
    }

    fn held(world: &mut World, party: Entity) -> Option<Entity> {
        world.run_system_once(move |items: Items| items.held(party)).unwrap()
    }

    fn hold(world: &mut World, item: Entity) {
        world.trigger(Put { item, at: Place::Hand });
        world.flush();
    }

    fn refusals(world: &mut World) -> Vec<Refusal> {
        world.resource_mut::<Messages<Refused>>().drain().map(|refused| refused.0).collect()
    }

    /// What comes to a member joins what they carry alike, then takes their
    /// first free pack slot; with no room it goes to the top of the pool.
    #[test]
    fn what_is_given_joins_alike_then_takes_a_free_slot() {
        let (mut world, member, party) = party();
        let quiver = new(&mut world, ARROWS, 90);
        world.trigger(Give { told: true, ..Give::to_member(quiver, member) });
        world.flush();
        let more = new(&mut world, ARROWS, 30);
        world.trigger(Give { told: true, ..Give::to_member(more, member) });
        world.flush();
        let pack = world.run_system_once(move |items: Items| items.pack(member)).unwrap();
        assert_eq!(pack[..2], [Some(quiver), Some(more)]);
        let count = |world: &World, item| world.get::<Count>(item).unwrap().of;
        assert_eq!((count(&world, quiver), count(&world, more)), (100, 20));
        let unknown = new(&mut world, ARROWS, 5);
        world.get_mut::<Known>(unknown).unwrap().identified = false;
        world.trigger(Give::to_member(unknown, member));
        let alike = new(&mut world, ARROWS, 5);
        world.trigger(Give::to_member(alike, member));
        world.flush();
        assert_eq!((count(&world, more), count(&world, unknown)), (25, 5));
        assert!(world.get_entity(alike).is_err(), "an emptied stack is gone");
        // A full pack sends the next thing to the pool.
        for _ in 3..PACK_SLOTS {
            let bow = new(&mut world, BOW, 1);
            world.trigger(Give { told: true, ..Give::to_member(bow, member) });
            world.flush();
        }
        let extra = new(&mut world, BOW, 1);
        world.trigger(Give { told: true, ..Give::to_member(extra, member) });
        world.flush();
        let pool = world.run_system_once(move |items: Items| items.pool(party).to_vec()).unwrap();
        assert_eq!(pool, [extra]);
        let told: Vec<_> = world.resource_mut::<Messages<ItemNews>>().drain().collect();
        let takes = |member: Option<&str>, item: &str| ItemNews::Takes {
            member: member.map(str::to_owned),
            item: item.to_owned(),
        };
        assert_eq!(told.first(), Some(&takes(Some("Vi"), "Arrows")));
        assert_eq!(told.last(), Some(&takes(None, "Longbow")));
    }

    #[test]
    fn buying_never_spends_stock_that_cannot_fit() {
        let (mut world, _, party) = party();
        let merchant = world.spawn_empty().id();
        let (quiver, first, second) =
            (new(&mut world, ARROWS, 99), new(&mut world, ARROWS, 95), new(&mut world, ARROWS, 15));
        fill_test_pool(&mut world);
        let last = world.get::<Pool>(party).unwrap().0[POOL_LIMIT - 1];
        world.despawn(last);
        put_at(&mut world, quiver, Place::Pool { row: 0 }, Some(party), false);
        for item in [first, second] {
            put_at(&mut world, item, Place::Container(merchant), None, false);
        }
        let count = |world: &World, item| world.get::<Count>(item).unwrap().of;
        assert!(!buy(&mut world, party, &[(first, 95), (second, 15)]));
        assert_eq!(
            (count(&world, quiver), count(&world, first), count(&world, second)),
            (99, 95, 15)
        );
        world.despawn(world.get::<Pool>(party).unwrap().0[POOL_LIMIT - 1]);
        assert!(!buy(&mut world, party, &[(first, 95), (second, 15)]));
        assert!(buy(&mut world, party, &[(first, 95), (second, 6)]));
        assert_eq!(
            (count(&world, quiver), count(&world, first), count(&world, second)),
            (100, 100, 9)
        );
        assert_eq!(world.get::<Pool>(party).unwrap().0[0], first);
    }

    /// The hand and a slot change places; a bow sends a shield from the
    /// other hand to the pack, where its arrows may then go; a cursed ring
    /// in use will not come off.
    #[test]
    fn the_hand_and_a_slot_change_places_by_the_rules_of_fit() {
        use EquipSlot::*;
        let (mut world, member, party) = party();
        let click = |world: &mut World, slot| {
            world.trigger(Swap(Place::worn(member, slot)));
            world.flush();
        };
        let worn = |world: &mut World, slot| {
            world.run_system_once(move |items: Items| items.worn(member, slot)).unwrap()
        };
        let (shield, bow, arrows, ring) = (
            new(&mut world, SHIELD, 1),
            new(&mut world, BOW, 1),
            new(&mut world, ARROWS, 20),
            new(&mut world, RING, 1),
        );
        hold(&mut world, shield);
        click(&mut world, Torso);
        assert_eq!(refusals(&mut world), [Refusal::DoesNotFit], "a shield is not armour");
        click(&mut world, Secondary);
        assert_eq!((worn(&mut world, Secondary), held(&mut world, party)), (Some(shield), None));
        // The bow takes the main hand; the shield cannot stay beside it.
        hold(&mut world, bow);
        click(&mut world, Primary);
        assert_eq!((worn(&mut world, Primary), worn(&mut world, Secondary)), (Some(bow), None));
        let pack = world.run_system_once(move |items: Items| items.pack(member)).unwrap();
        assert_eq!(pack[0], Some(shield));
        hold(&mut world, arrows);
        click(&mut world, Secondary);
        assert_eq!(worn(&mut world, Secondary), Some(arrows));
        // A click on an empty hand's slot takes what is there.
        click(&mut world, Secondary);
        assert_eq!(held(&mut world, party), Some(arrows));
        click(&mut world, Secondary);
        // The ring goes on, and holds.
        hold(&mut world, ring);
        click(&mut world, Misc1);
        click(&mut world, Misc1);
        assert_eq!(refusals(&mut world), [Refusal::Cursed]);
        assert_eq!(worn(&mut world, Misc1), Some(ring));
        assert!(world.get::<Known>(ring).unwrap().curse, "trying taught the party");
    }

    /// Someone who is not in the party takes nothing and gives nothing.
    #[test]
    fn a_swap_with_someone_outside_the_party_is_refused() {
        let (mut world, member, party) = party();
        world.entity_mut(member).remove::<PartyMember>();
        let sword = new(&mut world, BOW, 1);
        hold(&mut world, sword);
        world.trigger(Swap(Place::packed(member, 0)));
        world.trigger(Pass { to: member });
        world.flush();
        assert_eq!(refusals(&mut world), [Refusal::Nothing]);
        assert_eq!(held(&mut world, party), Some(sword));
    }

    /// Giving the hand to a portrait puts the item in that member's pack;
    /// one who cannot act leaves it to the pool.
    #[test]
    fn the_hand_is_passed_to_a_member_who_can_act_else_the_pool() {
        let (mut world, member, party) = party();
        let bow = new(&mut world, BOW, 1);
        hold(&mut world, bow);
        world.trigger(Pass { to: member });
        world.flush();
        let pack = world.run_system_once(move |items: Items| items.pack(member)).unwrap();
        assert_eq!(pack[0], Some(bow));
        let shield = new(&mut world, SHIELD, 1);
        hold(&mut world, shield);
        world.entity_mut(member).remove::<crate::game::actors::CanAct>();
        world.trigger(Pass { to: member });
        world.flush();
        let pool = world.run_system_once(move |items: Items| items.pool(party).to_vec()).unwrap();
        assert_eq!(pool, [shield]);
    }

    /// The pool's weight goes half to the members, a tenth of a pound at a
    /// time, each to whoever has the most of their capacity free; the dead
    /// carry none.
    #[test]
    fn the_pool_is_shared_by_free_capacity() {
        let mut loads = [(10, 100, true, ()), (35, 100, true, ()), (0, 100, false, ())];
        distribute_pool(100, &mut loads);
        assert_eq!(loads.map(|(weight, ..)| weight), [48, 47, 0]);
        let mut burdened = [(90, 100, true, ()), (0, 100, true, ())];
        distribute_pool(10, &mut burdened);
        assert_eq!(burdened.map(|(weight, ..)| weight), [90, 5]);
    }

    /// A new member's starting kit is worn where it belongs: the bow in the
    /// main hand with its arrows beside it, a second quiver in the pack, a
    /// ring in the first misc slot.
    #[test]
    fn starting_equipment_is_worn_where_it_belongs() {
        let (mut world, member, _) = party();
        for (id, amount) in [(BOW, 1), (ARROWS, 20), (ARROWS, 20), (RING, 1)] {
            let item = new(&mut world, id, amount);
            world.trigger(Outfit { member, item });
            world.flush();
        }
        let seen = world
            .run_system_once(move |items: Items| {
                (
                    items.worn(member, EquipSlot::Primary).and_then(|i| items.id(i)),
                    items.worn(member, EquipSlot::Secondary).and_then(|i| items.units(i).into()),
                    items.worn(member, EquipSlot::Misc1).and_then(|i| items.id(i)),
                )
            })
            .unwrap();
        // The second quiver joins the first up to the limit.
        assert_eq!(seen, (Some(BOW), Some(40), Some(RING)));
    }

    /// What a member carries weighs on them, and is worked out when it
    /// changes: a heavy pack makes a member burdened, taking it off eases it.
    #[test]
    fn burden_follows_what_is_carried() {
        let (mut world, member, _) = party();
        let base = world.get::<crate::game::actors::Abilities>(member).unwrap().0;
        world.entity_mut(member).insert(Attributes(base));
        let quiver = new(&mut world, ARROWS, 100);
        world.trigger(Put { item: quiver, at: Place::packed(member, 0) });
        world.flush();
        world.run_system_once(weigh).unwrap();
        assert_eq!(world.get::<Burden>(member).unwrap().weight, 200);
        world.trigger(Put { item: quiver, at: Place::Hand });
        world.flush();
        world.run_system_once(weigh).unwrap();
        assert_eq!(world.get::<Burden>(member).unwrap().weight, 0);
    }

    /// Fill every row of the party's pool, so that it takes nothing more.
    fn fill_test_pool(world: &mut World) {
        for _ in 0..POOL_LIMIT {
            let bow = new(world, BOW, 1);
            world.trigger(Put { item: bow, at: Place::Pool { row: 0 } });
        }
        world.flush();
    }

    /// Lay an item on the ground of a level.
    fn lay_down(world: &mut World, item: Entity) -> Entity {
        let level = world.spawn_empty().id();
        world.trigger(Put { item, at: Place::Ground { level, at: Vec3::new(1.0, 2.0, 3.0) } });
        world.flush();
        level
    }

    /// A member whose pack is full, with `arrows` in the first slot.
    fn full_pack(world: &mut World, member: Entity, arrows: u16) -> Entity {
        let quiver = new(world, ARROWS, arrows);
        world.trigger(Put { item: quiver, at: Place::packed(member, 0) });
        for slot in 1..PACK_SLOTS {
            let bow = new(world, BOW, 1);
            world.trigger(Put { item: bow, at: Place::packed(member, slot) });
        }
        world.flush();
        quiver
    }

    /// A stack lying on the ground that only partly fits is partly taken, and
    /// the rest still lies where it was; what does not fit anywhere is told.
    #[test]
    fn a_stack_on_the_ground_is_taken_as_far_as_it_fits() {
        let (mut world, member, _) = party();
        let quiver = full_pack(&mut world, member, 90);
        fill_test_pool(&mut world);
        let lying = new(&mut world, ARROWS, 30);
        let level = lay_down(&mut world, lying);
        world.trigger(Give { told: true, ..Give::to_member(lying, member) });
        world.flush();
        assert_eq!(world.get::<Count>(quiver).unwrap().of, 100);
        assert_eq!(world.get::<Count>(lying).unwrap().of, 20, "the rest is left");
        assert!(world.get::<Lying>(lying).is_some());
        assert_eq!(world.get::<LevelOwned>(lying), Some(&LevelOwned(level)));
        assert_eq!(world.get::<Transform>(lying).unwrap().translation, Vec3::new(1.0, 2.0, 3.0));
        let told: Vec<_> = world.resource_mut::<Messages<ItemNews>>().drain().collect();
        assert_eq!(
            told,
            [
                ItemNews::Takes { member: Some("Vi".to_owned()), item: "Arrows".to_owned() },
                ItemNews::NoRoom
            ]
        );
        // With nothing to take it into, all of it stays.
        let more = new(&mut world, BOW, 1);
        lay_down(&mut world, more);
        world.trigger(Give { told: true, ..Give::to_member(more, member) });
        world.flush();
        assert!(world.get::<Lying>(more).is_some());
    }

    /// A bag lying in the world is gone once the pool has taken all of it.
    #[test]
    fn a_bag_is_gone_once_it_is_emptied() {
        let (mut world, _, party) = party();
        let bag = world.spawn(Bag).id();
        lay_down(&mut world, bag);
        let (bow, quiver) = (new(&mut world, BOW, 1), new(&mut world, ARROWS, 5));
        for item in [bow, quiver] {
            world.trigger(Put { item, at: Place::Container(bag) });
        }
        world.flush();
        assert_eq!(world.run_system_once(move |items: Items| items.stowed(bag).len()).unwrap(), 2);
        for item in [bow, quiver] {
            world.trigger(Give { told: true, ..Give::to_pool(item) });
        }
        world.flush();
        assert!(world.get_entity(bag).is_err());
        let pool = world.run_system_once(move |items: Items| items.pool(party).to_vec()).unwrap();
        assert_eq!(pool.len(), 2);
    }

    /// The chosen items are taken from a container, a stack in part; what a
    /// member has no room for stays in the original stack,
    /// and the looking ends when it is empty.
    #[test]
    fn items_are_taken_from_a_container() {
        use crate::game::world::containers::{Container, Take, take};
        use crate::game::world::interaction::{AttemptOn, DeviceInteraction, Work};
        let (mut world, member, _) = party();
        world.add_observer(take);
        let chest = world.spawn(Container(None)).id();
        let attempt =
            world.spawn((DeviceInteraction { work: Work::Looting }, AttemptOn(chest))).id();
        let (arrows, bow) = (new(&mut world, ARROWS, 10), new(&mut world, BOW, 1));
        for item in [arrows, bow] {
            world.trigger(Put { item, at: Place::Container(chest) });
        }
        world.flush();
        let take = |world: &mut World, picks: Vec<(Entity, u16)>| {
            world.trigger(Take { attempt, picks, to: Some(member) });
            world.flush();
        };
        let inside = |world: &mut World| {
            world.run_system_once(move |items: Items| items.stowed(chest).to_vec()).unwrap()
        };
        // Part of the stack is taken; the rest is still in the chest.
        take(&mut world, vec![(arrows, 4)]);
        assert_eq!(world.get::<Count>(arrows).unwrap().of, 6);
        let pack = world.run_system_once(move |items: Items| items.pack(member)).unwrap();
        let part = pack[0].expect("the part is in their pack");
        assert_eq!(world.get::<Count>(part).unwrap().of, 4);
        assert_eq!(inside(&mut world), [arrows, bow]);
        // With a full pack and pool, only what joins what they carry goes.
        world.entity_mut(part).insert(Count { of: 97 });
        for slot in 1..PACK_SLOTS {
            let spare = new(&mut world, BOW, 1);
            world.trigger(Put { item: spare, at: Place::packed(member, slot) });
        }
        fill_test_pool(&mut world);
        take(&mut world, vec![(arrows, 5)]);
        assert_eq!(world.get::<Count>(part).unwrap().of, 100);
        assert_eq!(
            world.get::<Count>(arrows).unwrap().of,
            1 + 2,
            "what did not fit stayed in the original stack"
        );
        assert_eq!(inside(&mut world), [arrows, bow]);
        // A pick that names something not in the chest takes nothing.
        take(&mut world, vec![(part, 1), (bow, 2)]);
        assert_eq!(inside(&mut world), [arrows, bow]);
        // When the last of it is taken the look is over.
        assert!(world.get_entity(attempt).is_ok());
        world.trigger(Put { item: arrows, at: Place::Hand });
        world.trigger(Put { item: bow, at: Place::Pool { row: 0 } });
        world.flush();
        assert!(world.get_entity(attempt).is_err());
    }

    /// What is held is thrown to lie where it lands; a crucial item stays in
    /// hand and the party is told.
    #[test]
    fn a_held_item_is_thrown_but_not_a_crucial_one() {
        let (mut world, _, party) = party();
        let level = world.spawn(InPlay).id();
        let at = Vec3::new(4.0, 0.25, -2.0);
        let (ring, bow) = (new(&mut world, RING, 1), new(&mut world, BOW, 1));
        world.resource_mut::<Catalogs>().items.0[usize::from(RING.0)].crucial = true;
        hold(&mut world, ring);
        world.trigger(Throw { at });
        world.flush();
        assert_eq!(held(&mut world, party), Some(ring));
        assert!(world.get::<Lying>(ring).is_none());
        let told: Vec<_> = world.resource_mut::<Messages<ItemNews>>().drain().collect();
        assert_eq!(told, [ItemNews::CannotDrop]);
        world.trigger(Put { item: ring, at: Place::Pool { row: 0 } });
        world.flush();
        hold(&mut world, bow);
        world.trigger(Throw { at });
        world.flush();
        assert_eq!(held(&mut world, party), None);
        assert!(world.get::<Lying>(bow).is_some());
        assert_eq!(world.get::<Transform>(bow).unwrap().translation, at);
        assert_eq!(world.get::<LevelOwned>(bow), Some(&LevelOwned(level)));
    }
}
