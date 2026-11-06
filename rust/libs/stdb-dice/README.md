# stdb-dice

Dice rolls on top of the SpacetimeDB reducer RNG (`ctx.random()`), so results are deterministic per reducer call.

`DiceExt` on `ReducerContext`:

- `random_d6()`, `random_d8()`, `random_d16()`, `random_d32()`, `random_d128()`, `random_d1024()`, `random_d16_384()` roll a die and return the face.
- `is_random_dN()` is `true` when the roll is the highest face (a 1-in-N chance).

```rust
use stdb_dice::DiceExt;

if ctx.is_random_d32() {
    // 1 in 32 chance
}
```
