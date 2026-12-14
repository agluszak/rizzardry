//! The Gadgeteer's omnigun, which grows with its owner's Gadgeteer level as
//! their advancement is committed (retail `UpgradeProfessionClassItem`).

use bevy::prelude::*;

use crate::content::characters::{Profession, Trait};
use crate::content::items::{ItemKind, WEAPONS};
use crate::game::characters::{Birth, Calling, Identity, traits_of};
use crate::game::data::Catalogs;
use crate::game::items::{Give, Item, ItemNews, Items, Known, make, roll_amount};
use crate::game::party::roster::{Party, PartyRoster};
use crate::game::rng::GameRng;

pub(crate) fn plugin(app: &mut App) {
    app.add_observer(advance);
}

/// A member's advancement has just been committed (retail
/// `UpgradeProfessionClassItem`, from `CommitCharacter`). A level 1
/// Gadgeteer without an omnigun of their own is given one, to them or else
/// the party, unless neither has room. From level 3 the first omnigun found
/// (theirs, worn or carried, else the hand's, each member's in turn, then the
/// pool's) rises to the tier their level earns, never down. The party is
/// told.
#[derive(Event, Clone, Copy, Debug)]
pub struct Advanced {
    pub member: Entity,
}

fn advance(
    event: On<Advanced>,
    items: Items,
    characters: Query<(&Calling, &Birth, &Identity)>,
    party: Single<(Entity, &PartyRoster), With<Party>>,
    content: Res<Catalogs>,
    mut rng: ResMut<GameRng>,
    mut news: MessageWriter<ItemNews>,
    mut commands: Commands,
) -> Result {
    let Advanced { member } = *event;
    let (calling, birth, identity) = characters.get(member)?;
    let (party, roster) = *party;
    // Asked of the calling itself: the level was only just gained.
    if !traits_of(birth.race, calling).contains(Trait::MergeGadgets) {
        return Ok(());
    }
    let omnigun = |item: Entity| {
        let id = items.id(item)?;
        (content.items.get(id)?.kind == ItemKind::OMNIGUN).then_some((item, id))
    };
    let carries = |owner: Entity| items.carried(owner).find_map(omnigun);
    let told =
        |tier| ItemNews::Omnigun { member: identity.name.clone(), gender: birth.gender, tier };
    let level = calling.levels[Profession::Gadgeteer];
    if level == 1 {
        if items.possessions(member).find_map(omnigun).is_some() {
            return Ok(());
        }
        // An omnigun is charged equipment, not a stack: a slot is all it needs.
        if items.free_pack_slot(member).is_none()
            && items.pool(party).len() >= crate::game::items::POOL_LIMIT
        {
            return Ok(());
        }
        let definition = &content.items[WEAPONS.omnigun.first];
        let given = make(&mut commands, definition, roll_amount(definition, &mut rng), true);
        commands.entity(given).insert(Known { identified: true, spell: false, curse: true });
        commands.trigger(Give { told: true, ..Give::to_member(given, member) });
        news.write(told(0));
        return Ok(());
    }
    let Some((id, tier)) = WEAPONS.omnigun.tier(level) else { return Ok(()) };
    let current = carries(member)
        .or_else(|| items.held(party).and_then(omnigun))
        .or_else(|| roster.iter().filter(|&owner| owner != member).find_map(carries))
        .or_else(|| items.pool(party).iter().copied().find_map(omnigun));
    let Some((current, _)) = current.filter(|&(_, now)| now < id) else {
        return Ok(());
    };
    // The same gun, grown: what it is made of is read again from the
    // definition it has risen to.
    commands.entity(current).insert(Item(id));
    news.write(told(tier));
    Ok(())
}
