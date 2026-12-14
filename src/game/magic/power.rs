//! The power of a cast, and the strength it goes off at
//! (`docs/rules/casting.md` section 3): each a function of the facts it is
//! about and nothing else. A rule that rolls takes the random-number
//! generator; none changes anything.

use crate::content::spells::{MAX_POWER, PowerChoice, SpellDefinition, Targeting};
use crate::game::characters::{Condition, Lasting, Vitals};
use crate::game::hits::definitions::Restores;
use crate::game::magic::Strength;
use crate::game::rng::GameRng;

/// The power that asks the caster to choose it: as much as the victim needs
/// (retail "Auto Calibrate"), or, outside a fight, as much and as often as it
/// takes (retail "Auto Recast").
pub const AUTO: u32 = MAX_POWER + 1;

/// A failure chance over which the walk up the powers of a restoring spell
/// stops short, in percent.
const SURE_ENOUGH: u32 = 10;

/// The strength a cast goes off at (retail `GetSpellDifficulty`,
/// `Magic.cpp:95`): half the figure of whoever it comes from, the power, and
/// half the spell's weight, three less against all enemies, never below 0;
/// less the floor of a death spell; then raised by half the boost.
///
/// A negative caster level (one following a profession that cannot cast,
/// or not yet) gives no strength at all: retail's result for -1 and -2,
/// where its unsigned figure wraps and the sum is held to 0 (see
/// `docs/rules/casting.md`, *Defects*).
pub fn strength(figure: i32, power: u32, boost: u32, spell: &SpellDefinition) -> Strength {
    let Ok(figure) = u32::try_from(figure) else {
        return Strength { power, against: 0, boost };
    };
    let against = figure / 2 + power + (spell.cost / 2 + spell.level) / 2;
    let all_enemies = if spell.targeting == Targeting::AllEnemies { 3 } else { 0 };
    let against = against.max(all_enemies) - all_enemies;
    let floor = spell.facts.death_floor;
    let against = against.max(floor) - floor;
    Strength { power, against: boosted(against, boost / 2), boost }
}

/// Increase an amount by a boost percentage, rounding the increase down.
pub(crate) fn boosted(amount: u32, boost: u32) -> u32 {
    amount + amount * boost / 100
}

/// The percent a member's Power Cast raises a cast by: a fourth of the skill
/// and one, while the skill is available to them.
pub fn boost(skill: u32, available: bool) -> u32 {
    if available { (skill >> 2) + 1 } else { 0 }
}

/// The highest power a realm's points pay for, 0 if none: its points left over
/// the spell's cost a power, held to seven; a spell that costs nothing is
/// always seven.
pub fn affordable(available: u32, cost: u32) -> u32 {
    match cost {
        0 => MAX_POWER,
        cost => (available / cost).min(MAX_POWER),
    }
}

/// A learned spell's power: the choice cut down to what the points pay for.
/// A spell whose power is fixed is cast at 1 whatever is asked, if the points
/// pay for that (retail `CastSpellFromSource`, `W8_SPELL_POWER_FIXED`).
pub fn chosen(asked: u32, affordable: u32, class: PowerChoice) -> u32 {
    let asked = if class == PowerChoice::Fixed { 1 } else { asked };
    asked.min(MAX_POWER).min(affordable)
}

/// The power an auto cast takes, held to what is affordable. A member lacking
/// health or stamina is healed by the lowest power whose average roll covers
/// it, stopping one short as soon as the failure chance at a power goes over
/// 10 percent; a monster is healed at 1. A cure takes the cheapest power to
/// outlast the longest of the conditions it lifts, each power delivering the
/// square of itself less the share the failure chance takes; a condition
/// without end is answered with 1. Any other spell takes 1.
pub fn auto(
    spell: &SpellDefinition,
    (restores, outlasts): (Option<Restores>, &[Condition]),
    victim: Option<(&Vitals, &crate::game::characters::Conditions, bool)>,
    affordable: u32,
    mut failure: impl FnMut(u32) -> u32,
    identify: Option<(u8, u32)>,
) -> u32 {
    if let Some((difficulty, boost)) = identify {
        return identifying(boost, difficulty).min(affordable);
    }
    let Some((victim, conditions, member)) = victim else { return 1 };
    let power = if outlasts.is_empty() {
        let Some(restores) = restores else { return 1 };
        let missing = match restores {
            Restores::Stamina => victim.stamina.missing(),
            _ => {
                let health = victim.health.missing();
                if health == 0 && restores == Restores::HealthThenStamina {
                    victim.stamina.missing()
                } else {
                    health
                }
            }
        };
        // The average roll, cut down to a whole number.
        let average = |power: u32| {
            spell.dice.map_or(0, |d| (2 * d.base + d.count * power as i32 * (d.sides + 1)) / 2)
        };
        if !member || missing == 0 {
            1
        } else {
            (1..=MAX_POWER)
                .find_map(|power| {
                    if failure(power) > SURE_ENOUGH {
                        Some((power - 1).max(1))
                    } else {
                        ((missing as i32) < average(power)).then_some(power)
                    }
                })
                // Retail's eight: as much as the points pay for.
                .unwrap_or(AUTO)
        }
    } else {
        let mut turns = None;
        for &(condition, lasting) in conditions.iter() {
            if outlasts.contains(&condition) {
                match lasting {
                    // Nothing outlasts it: the least power.
                    Lasting::Indefinite => return 1,
                    Lasting::Rounds(left) => turns = turns.max(Some(left)),
                }
            }
        }
        match turns {
            None => 1,
            Some(turns) => (1..=affordable.max(1))
                .map(|power| {
                    // What one cast really delivers: the square of the power,
                    // less the share the failure chance takes.
                    let square = power.pow(2);
                    let per = (square - (failure(power) * square / 100).min(square)).max(1);
                    (spell.cost * turns.div_ceil(per) * power, power)
                })
                .min()
                .map_or(1, |(_, power)| power),
        }
    };
    power.min(affordable)
}

/// The power an instrument or gadget is played at (retail `UseItem`): the
/// player tries powers from 7 down, asking the item's failure chance at each
/// without the round's pace, and steps down one while it is over 15 percent;
/// at the first power at or under it, starting from a chance of 7 a power,
/// steps further down while the chance is over a roll below 100, taking 7 off
/// the chance each step. 0 is played badly.
pub fn played(rng: &mut GameRng, failure: impl Fn(u32) -> u32) -> u32 {
    let mut power = MAX_POWER;
    while power > 0 && failure(power) > 15 {
        power -= 1;
    }
    while power > 0 && power * 7 > rng.below(100) {
        power -= 1;
    }
    power
}

/// What it takes to go on casting a repeated spell (retail
/// `ExecuteCharacterAction`): stamina above the spell's level and points for
/// power 1.
pub fn goes_again(stamina: u32, level: u32, available: u32, cost: u32) -> bool {
    stamina > level && available >= cost
}

/// The least power at which a cast reveals an item this hard (retail
/// `ApplyIdentifyAttempt`), 7 if none does.
pub fn identifying(boost: u32, difficulty: u8) -> u32 {
    (1..=MAX_POWER).find(|&power| reveals(power, boost, difficulty)).unwrap_or(MAX_POWER)
}

/// Whether a cast at `power` reveals an item: three a power, raised by the
/// boost percent, is at least the item's identify difficulty.
pub fn reveals(power: u32, boost: u32, difficulty: u8) -> bool {
    let score = power * 3;
    boosted(score, boost) >= u32::from(difficulty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::characters::Realm;
    use crate::content::items::Dice;
    use crate::content::spells::SpellId;
    use crate::game::characters::Conditions;
    use crate::game::hits::definitions::Restores;

    fn spell(cost: u32, level: u32, targeting: Targeting) -> SpellDefinition {
        SpellDefinition {
            id: SpellId::ENERGY_BLAST,
            realm: Some(Realm::Fire),
            cost,
            level,
            targeting,
            ..Default::default()
        }
    }

    /// Figure 20, power 3, cost 6, level 4: 20/2 + 3 + (6/2 + 4)/2 = 10 + 3 + 3 = 16.
    #[test]
    fn the_strength_of_a_cast_grows_with_its_figure_power_and_weight() {
        let blast = spell(6, 4, Targeting::Enemy);
        assert_eq!(strength(20, 3, 0, &blast), Strength { power: 3, against: 16, boost: 0 });
        // An odd figure is cut down: 21/2 = 10.
        assert_eq!(strength(21, 3, 0, &blast).against, 16);
        // Cost 7: (7/2 + 4)/2 = (3 + 4)/2 = 3 again; cost 8: (4 + 4)/2 = 4.
        assert_eq!(strength(20, 3, 0, &spell(7, 4, Targeting::Enemy)).against, 16);
        assert_eq!(strength(20, 3, 0, &spell(8, 4, Targeting::Enemy)).against, 17);
        // A caster level under nothing gives no strength (`GetSpellDifficulty`,
        // `Magic.cpp:95`, for -1 and -2).
        assert_eq!(strength(-1, 3, 0, &blast).against, 0);
    }

    /// A death spell takes its floor off, as the all-enemies three; 16 - 6 =
    /// 10 and 10 - 3 - 6 = 1 for both; never below 0: a figure of 0 at power 1,
    /// cost 2, level 1 is 0 + 1 + (1 + 1)/2 = 2, and 2 - 6 is held at 0.
    #[test]
    fn a_death_spell_takes_its_floor_off_but_never_below_nothing() {
        let mut death = spell(6, 4, Targeting::Enemy);
        death.facts.death_floor = 6;
        assert_eq!(strength(20, 3, 0, &death).against, 10);
        death.targeting = Targeting::AllEnemies;
        assert_eq!(strength(20, 3, 0, &death).against, 7);
        let mut small = spell(2, 1, Targeting::Enemy);
        small.facts.death_floor = 6;
        assert_eq!(strength(0, 1, 0, &small).against, 0);
    }

    #[test]
    fn auto_heal_uses_missing_points_average_roll_and_failure_threshold() {
        use Restores::*;
        let none = Conditions::default();
        for (pool, sides, health, stamina, member, failure, expected) in [
            // 1d4 at power 1 averages 2.5, cut to 2: that doesn't cover exactly 2 missing.
            (Health, 4, 8, 10, true, [0; 7], 2),
            (Health, 4, 8, 10, false, [0; 7], 1),
            (Health, 4, 10, 10, true, [0; 7], 1),
            // Stop before a failure chance of more than ten percent, never below power one.
            (Health, 1, 0, 10, true, [0, 0, 20, 20, 20, 20, 20], 2),
            (Health, 1, 0, 10, true, [0, 0, 10, 10, 10, 10, 10], 7),
            (Health, 1, 0, 10, true, [11; 7], 1),
            (Stamina, 1, 10, 4, true, [0; 7], 7),
            (HealthThenStamina, 1, 8, 4, true, [0; 7], 3),
            (HealthThenStamina, 1, 10, 4, true, [0; 7], 7),
            (Health, 1, 10, 4, true, [0; 7], 1),
        ] {
            let mut vitals = Vitals::full(10, 10);
            vitals.health.current = health;
            vitals.stamina.current = stamina;
            let spell = SpellDefinition {
                cost: 3,
                dice: Some(Dice { base: 0, count: 1, sides }),
                ..Default::default()
            };
            assert_eq!(
                auto(
                    &spell,
                    (Some(pool), &[]),
                    Some((&vitals, &none, member)),
                    7,
                    |p| failure[p as usize - 1],
                    None
                ),
                expected,
                "{pool:?}: {health} HP, {stamina} stamina, failure {failure:?}"
            );
        }
    }

    #[test]
    fn auto_cure_minimizes_total_cost_with_affordability_and_failure_limits() {
        let vitals = Vitals::full(10, 10);
        let poisoned = Conditions::from([(Condition::Poisoned, Lasting::Rounds(20))]);
        let spell = SpellDefinition { cost: 3, ..Default::default() };
        // At power p, each cast costs 3p and cures p² rounds, reduced by chance to fail.
        for (affordable, failure, expected) in [(7, 0, 5), (4, 0, 4), (7, 50, 7)] {
            assert_eq!(
                auto(
                    &spell,
                    (None, &[Condition::Poisoned]),
                    Some((&vitals, &poisoned, true)),
                    affordable,
                    |_| failure,
                    None
                ),
                expected
            );
        }
    }
}
