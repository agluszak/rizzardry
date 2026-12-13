//! What acting in a fight costs one that tires by what it does
//! (`docs/rules/monsters.md`, "Effort"). One that tires by what it swings
//! pays for each swing instead ([`super::attack::swing_stamina`]).

use bevy::prelude::*;

use crate::game::characters::{Condition, Conditions, Vitals};
use crate::game::rng::GameRng;

/// Something done in a fight that takes effort.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Deserialize)]
pub enum Effort {
    /// Closing in, hurt.
    Charge,
    /// Running for its life.
    Run,
    /// Walking up to strike.
    Approach,
    /// Backing away.
    Return,
    /// Holding back, or drawn by a lure.
    Wait,
    /// One attack, whatever its swings.
    Attack,
    /// One attack in a fury.
    Fury,
}

/// A row of `assets/tables/efforts.ron`.
#[derive(Clone, Copy, Debug, serde::Deserialize)]
struct Cost {
    below: u32,
    add: u32,
}

static COSTS: std::sync::LazyLock<std::collections::HashMap<Effort, Cost>> =
    std::sync::LazyLock::new(|| {
        ron::from_str(include_str!("../../../assets/tables/efforts.ron"))
            .expect("assets/tables/efforts.ron is a table of efforts")
    });

/// A swing pays its calculated stamina cost; a monster's whole action
/// instead rolls its effort cost, doubled by disease.
pub(super) fn tire(
    In((actor, cost)): In<(Entity, Result<Effort, u32>)>,
    mut actors: Query<(&mut Vitals, &Conditions, Has<crate::game::world::population::Monster>)>,
    mut rng: ResMut<GameRng>,
) -> Result {
    let (mut vitals, conditions, monster) = actors.get_mut(actor)?;
    let cost = match cost {
        Err(stamina) => stamina,
        Ok(effort) if monster => {
            let Cost { below, add } = COSTS[&effort];
            let cost = rng.below(below) + add;
            if conditions.has(Condition::Diseased) { cost * 2 } else { cost }
        }
        Ok(_) => return Ok(()),
    };
    vitals.tire(cost);
    Ok(())
}

pub(super) fn exert(commands: &mut Commands, actor: Entity, effort: Effort) {
    commands.run_system_cached_with(tire, (actor, Ok(effort)));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Retail `MonsterActionFatigueCost`: an attack costs a monster two to
    /// four stamina, twice that diseased; a member's costs are their
    /// swings'.
    #[test]
    fn a_monsters_attack_tires_it_and_twice_as_much_diseased() {
        let mut world = World::new();
        world.insert_resource(GameRng::default());
        let body = crate::game::world::population::Monster {
            species: 0,
            placement: None,
            body: crate::game::world::population::ScaledBody {
                scale: 1.0,
                radius: 1.0,
                eye_height: 1.0,
                speed: 1.0,
            },
        };
        let mut spawn = || world.spawn((Vitals::full(10, 100), body.clone())).id();
        let [monster, sick] = [spawn(), spawn()];
        world
            .get_mut::<Conditions>(sick)
            .unwrap()
            .afflict(Condition::Diseased, crate::game::characters::Lasting::Indefinite);
        let member = world
            .spawn((Vitals::full(10, 100), crate::game::actors::Frame { health: 10, stamina: 100 }))
            .id();
        for actor in [monster, sick, member] {
            let () = world.run_system_cached_with(tire, (actor, Ok(Effort::Attack))).unwrap();
        }
        let spent = |actor| 100 - world.get::<Vitals>(actor).unwrap().stamina.current;
        assert!((2..=4).contains(&spent(monster)), "{}", spent(monster));
        assert!((4..=8).contains(&spent(sick)) && spent(sick) % 2 == 0, "{}", spent(sick));
        assert_eq!(spent(member), 0);
    }
}
