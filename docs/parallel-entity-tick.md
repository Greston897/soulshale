# Parallel entity tick: plan and first steps

Status: plan. Nothing here is implemented yet. The tick of entities is still serial in
Vanilla's order (`ServerLevel.tick`'s entity walk).

## Goal and the approved shape

Mobs that do not interact with each other compute their tick in parallel; their effects are
applied in the walk's order, so the result does not depend on the number of threads. Approved
condition: no strong deviations from Vanilla. Every deviation below is named and small.

## Why it is not a flag yet

One mob tick takes `&mut Entities` and writes shared state:

- `Entities::store` (core columns), `Entities::kinds` (mob rows), `ticking_mob`;
- `Entities::npcs`, `by_network_id`, `waypoint_mobs`;
- the tick context `cx` (actions, dragon events, travel, gateways, speed instances) and
  `env.out` (tracking effects);
- the level's random, lent out for the walk (`Level::lend_random`): one stream for all mobs.

Running two mobs at once needs each mob to own its slice of this state, or to write to a
buffer that is merged in order. Today's code has the buffers for some effects (`cx.actions`,
`env.out`), not for all.

## Steps (each one measured on its own, CI gate and MSPT A/B)

1. **Isolation predicate (no behaviour change).** Count the mobs per tick that could run in
   parallel: no player within the activation range, no other entity whose box reaches its push
   or collision box (`pushing.rs` takes at most `max-entity-collisions` = 8), not in a tile
   boundary. Expected: most passive mobs in a meadow; their share of the mob ticks gives the
   upper bound of the gain. Measure with a span counter, not a guess.
2. **Per-mob random stream (small deviation).** Each isolated mob draws from its own stream
   seeded by the world seed, its id and the tick. Vanilla draws the mobs' numbers from one
   stream in walk order, so a seeded world gets other draws (same rates). The tile region mode
   already makes this kind of deviation (`docs/architecture/region-threading.md`); it is named
   in the config text the same way.
3. **Effects buffer for the isolated set.** `env.out`, `cx.actions` and the speed instances go
   into a per-job buffer, applied in walk order after the job.
4. **Split `kinds` rows.** Hand each job its mobs' rows (`split_at_mut` over the row index of
   the isolated set, or an index per job). The predicate of step 1 guarantees no job reads
   another job's row.
5. **Parallel jobs on the compute pool** (the `Phases`/`Compute::for_each` used by the tile
   mode). Parts in order, as `Phases::map` does.

## Determinism tests

- The same world, the same seed, 1 thread and 4 threads: identical entity positions and
  health after 200 ticks (a new test in `soulshale-test`).
- The non-isolated mobs keep Vanilla's order exactly (their walk is unchanged).

## Expected gain

From the span profile (see `docs/performance-analysis` in the PR notes): the mob ticks cost
about 240 µs per tick over ~27 mobs. With 4 threads and half to two thirds of them isolated,
the saving is about 0.1 ms per tick before the job overhead. That is the upper bound for this
step; the rest of the walk is not parallel.
