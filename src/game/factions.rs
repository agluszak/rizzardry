//! The party's standing with retail's factions (`Factions.cpp`): a score per
//! faction, read in three bands, and the offences that lower it.

use bevy::prelude::*;

use super::world::hostility::Stance;
use crate::content::factions::Faction;

pub const UNALIGNED: i32 = Faction::Unaligned as i32;
pub const PARTY: i32 = Faction::Party as i32;
pub const UMPANI: i32 = Faction::Umpani as i32;
pub const TRANG: i32 = Faction::Trang as i32;
pub const MOOK: i32 = Faction::Mook as i32;
pub const RATTKIN_COMMON: i32 = Faction::RattkinCommon as i32;
pub const RATTKIN_MAFIA: i32 = Faction::RattkinMafia as i32;
pub const BROTHERHOOD: i32 = Faction::Brotherhood as i32;
pub const HIGARDI_BANK: i32 = Faction::HigardiBank as i32;
pub const HIGARDI_LUNAR_LEGION: i32 = Faction::HigardiLunarLegion as i32;
pub const HIGARDI_COMMON: i32 = Faction::HigardiCommon as i32;
pub const TRYNNIE: i32 = Faction::Trynnie as i32;
pub const RAPAX_COMMON: i32 = Faction::RapaxCommon as i32;
pub const RAPAX_TEMPLAR: i32 = Faction::RapaxTemplar as i32;
const HIGARDI: [i32; 3] = [HIGARDI_BANK, HIGARDI_LUNAR_LEGION, HIGARDI_COMMON];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Standing {
    score: u8,
    offences: u8,
    encountered: bool,
    band_changed: u64,
}

/// The party's history with each faction.
#[derive(Resource, Clone, Debug, PartialEq, Eq)]
pub struct Factions([Standing; 21]);

impl Default for Factions {
    /// Retail `ResetFactions`.
    fn default() -> Self {
        let scores =
            [0, 100, 0, 100, 80, 80, 80, 50, 80, 80, 80, 80, 80, 80, 70, 25, 50, 50, 80, 0, 0];
        Self(scores.map(|score| Standing { score, ..default() }))
    }
}

impl Factions {
    fn get(&self, faction: i32) -> Option<&Standing> {
        self.0.get(usize::try_from(faction).ok()?)
    }

    pub fn encounter(&mut self, faction: i32) {
        if let Ok(index) = usize::try_from(faction)
            && let Some(standing) = self.0.get_mut(index)
        {
            standing.encountered = true;
        }
    }

    pub fn encountered(&self, faction: i32) -> bool {
        self.get(faction).is_some_and(|standing| standing.encountered)
    }

    /// Hostile under 34, neutral under 67, friendly above; the party is
    /// always friendly to itself.
    pub fn band(&self, faction: i32) -> Stance {
        Self::band_at(faction, self.score(faction))
    }

    pub(crate) fn band_at(faction: i32, score: Option<u8>) -> Stance {
        match (faction, score) {
            (PARTY, _) => Stance::Friendly,
            (_, Some(..=33)) => Stance::Hostile,
            (_, Some(..=66)) => Stance::Neutral,
            _ => Stance::Friendly,
        }
    }

    /// Accepted game time of the last band change; score changes within
    /// the same band do not reset a monster group's stance policy.
    pub fn band_changed_at(&self, faction: i32) -> u64 {
        self.get(faction).map_or(0, |standing| standing.band_changed)
    }

    pub fn score(&self, faction: i32) -> Option<u8> {
        self.get(faction).map(|standing| standing.score)
    }

    /// A scripted change (retail `ApplyFactionChange` mode 3): relative,
    /// not an offence, and never to the unaligned or the party itself.
    pub fn adjust(&mut self, faction: Faction, delta: i8, now: u64) -> Option<FactionNews> {
        if matches!(faction, Faction::Unaligned | Faction::Party) {
            return None;
        }
        self.shift(faction as usize, i32::from(delta), now)
    }

    /// A faction is put in a band by the story (retail
    /// `SetFactionDispositionBand`): its score goes to the band's anchor,
    /// 25, 55 or 75. It is news only if the band changed.
    pub fn set_band(&mut self, faction: Faction, band: Stance, now: u64) -> Option<FactionNews> {
        let index = faction as usize;
        let anchor = match band {
            Stance::Hostile => 25,
            Stance::Neutral => 55,
            Stance::Friendly => 75,
        };
        let (news, band_changed) = self.set_score(index, anchor, now);
        news.filter(|_| band_changed || (index as i32 == PARTY && band != Stance::Friendly))
    }

    /// The party killed one of the faction's (retail `RecordFactionOffense`).
    /// Mook, the Rattkin mafia and the Higardi turn hostile at once; anyone
    /// already hostile, and every other faction, loses standing: what the
    /// victim `costs` if it is set apart, otherwise by how often the party
    /// has offended.
    pub fn record_offence(
        &mut self,
        faction: i32,
        costs: Option<i32>,
        now: u64,
    ) -> Option<FactionNews> {
        let index = usize::try_from(faction).ok()?;
        if index <= PARTY as usize || index >= self.0.len() {
            return None;
        }
        self.0[index].offences = (self.0[index].offences + 1).min(250);
        if (faction == MOOK || faction == RATTKIN_MAFIA || HIGARDI.contains(&faction))
            && self.band(faction) != Stance::Hostile
        {
            // Retail `SetFactionDispositionBand`: the hostile band's anchor.
            return self.set_score(index, 25, now).0;
        }
        let loss = costs.unwrap_or(match self.0[index].offences {
            0..=20 => 2,
            41.. => 10,
            _ => 6,
        });
        self.shift(index, -loss, now)
    }

    /// Move a score by `delta`, clamped to 0..99 (retail
    /// `AdjustFactionDisposition`); any movement is news.
    fn shift(&mut self, index: usize, delta: i32, now: u64) -> Option<FactionNews> {
        self.set_score(index, (i32::from(self.0[index].score) + delta).clamp(0, 99) as u8, now).0
    }

    /// Commit the score, band history and notification together.
    fn set_score(&mut self, index: usize, score: u8, now: u64) -> (Option<FactionNews>, bool) {
        let faction = index as i32;
        let standing = &mut self.0[index];
        let before = standing.score;
        if before == score {
            return (None, false);
        }
        standing.score = score;
        let changed = Self::band_at(faction, Some(before)) != Self::band_at(faction, Some(score));
        if changed {
            standing.band_changed = now;
        }
        (Some(FactionNews { faction, improved: score > before }), changed)
    }
}

/// A faction's standing toward the party moved (retail's notice naming the
/// faction and whether it worsened or improved).
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct FactionNews {
    pub faction: i32,
    pub improved: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripted_adjustments_clamp_without_recording_an_offence() {
        let mut factions = Factions::default();
        let worse = Some(FactionNews { faction: UMPANI, improved: false });
        assert_eq!(factions.adjust(Faction::Umpani, -100, 10), worse);
        assert_eq!((factions.score(UMPANI), factions.band(UMPANI)), (Some(0), Stance::Hostile));
        assert_eq!(factions.adjust(Faction::Umpani, 100, 10).map(|n| n.improved), Some(true));
        assert_eq!(factions.score(UMPANI), Some(99));
        assert_eq!(factions.band_changed_at(UMPANI), 10);
        factions.adjust(Faction::Umpani, -1, 20);
        assert_eq!(
            factions.band_changed_at(UMPANI),
            10,
            "same-band score changes preserve the clock"
        );
        factions.adjust(Faction::Umpani, -40, 30);
        assert_eq!(factions.band_changed_at(UMPANI), 30);
        factions.adjust(Faction::Umpani, 100, 40);
        assert_eq!(factions.adjust(Faction::Umpani, 20, 10), None, "no movement, no news");
        assert_eq!(factions.0[UMPANI as usize].offences, 0);
        assert_eq!(factions.adjust(Faction::Party, -100, 10), None);
        assert_eq!(factions.score(PARTY), Some(100));
    }

    #[test]
    fn retail_starting_bands_and_offences() {
        let mut factions = Factions::default();
        assert_eq!(factions.band(4), Stance::Friendly, "Umpani");
        assert_eq!(factions.band(15), Stance::Hostile, "common Rapax");
        assert_eq!(factions.band(7), Stance::Neutral, "common Rattkin");
        assert!(factions.record_offence(MOOK, None, 7).is_some(), "Mook turn at once");
        assert_eq!(factions.score(MOOK), Some(25));
        assert_eq!(factions.band_changed_at(MOOK), 7);
        factions.record_offence(MOOK, None, 7);
        assert_eq!(factions.score(MOOK), Some(23), "hostile Mook lose standing as others do");
        factions.record_offence(4, None, 7);
        assert_eq!(factions.score(4), Some(78));
        factions.record_offence(4, Some(20), 7);
        assert_eq!(factions.score(4), Some(58));
        assert_eq!(factions.band(4), Stance::Neutral);
    }
}
