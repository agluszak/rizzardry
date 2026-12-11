//! Identify Item (`docs/rules/casting.md` section 8): once the cast comes off
//! it reveals what the party has aimed it at. The cast is paid for and rolled
//! as any other ([`super::casting`]); these are what it is cast at and what it
//! then does.

use super::casting::{MagicChoice, MagicNews, Worked};
use super::may::Refusal;
use super::reach::Aim;
use super::{Outcome, power, reach::Marked};
use crate::game::items::{Items, Known, Place};
use crate::game::party::roster::PartyRoster;
use bevy::prelude::*;

/// Identify Item is cast at something the party has (in hand, in the pool,
/// or with a member), not the item casting it, not wholly known.
pub(super) fn mark(
    In(choice): In<MagicChoice>,
    held: Items,
    roster: Single<&PartyRoster>,
) -> Result<Marked, Refusal> {
    let item = match choice.aim {
        Aim::Item(item) => Some(item),
        _ => None,
    };
    let fit = item.filter(|&item| {
        let ours = held.place(item).is_some_and(|place| match place {
            Place::Slot { member, .. } | Place::Pack { member, .. } => roster.contains(&member),
            _ => true,
        });
        let whole =
            held.known(item).is_some_and(|known| known.identified && known.spell && known.curse);
        ours && held.known(item).is_some() && choice.castable != item && !whole
    });
    fit.map(Marked::Item).ok_or(Refusal::NoTarget)
}

/// Identify Item on a stack the party holds, wherever it has moved among the
/// members and the pool since it was chosen. Success reveals its identity,
/// spell and binding; there is no item roll.
pub(super) fn identify(
    In(worked): In<Worked>,
    held: Items,
    mut news: MessageWriter<MagicNews>,
    mut commands: Commands,
) {
    let Worked { report, strength, marked, .. } = worked;
    let Marked::Item(target) = marked else { return };
    let hard = held.obscurity(target);
    if report.outcome == Outcome::Cast
        && hard.is_some_and(|hard| power::reveals(strength.power, strength.boost, hard))
    {
        commands.entity(target).insert(Known { identified: true, spell: true, curse: true });
    }
    news.write(MagicNews::Done(report));
}
