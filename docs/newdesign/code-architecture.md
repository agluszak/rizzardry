# Gameplay architecture review

[Design rules](../design.md) describe the general model. The useful open boundaries are:

- Resolve a melee swing at the moment it happens. Recheck the attacker, target and actual
  ammunition before the next swing. Apply retaliation in the documented order. A projectile
  retains its own lifetime; an immediate hit should not require a separate reply entity.
- Compare weapons accepted for the round with the equipment available now. Keep the accepted
  weapon identities as history. The rest of the hand recalculation pipeline still needs a
  coordinated change with the combat and character-sheet readers.
- A level, a carried item and a dormant companion have different owners. A single Disabled flag
  does not record why an entity is dormant. Moving between owners must neither wake an
  independently dormant entity nor leave an item hidden after transfer.
- Distinguish current party possession from successful acquisition. If a stack merges and the
  source entity disappears, the story still needs the transferred quantity and item kind.
  Preserve the order of storage, story facts and exceptional-item reactions.

[Gameplay decisions](gameplay.md) · [Inventory](inventory.md) · [Retail evidence](retail-evidence.md)
