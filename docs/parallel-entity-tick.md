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

## Step 1 result (run 52109352092, commit ce15376, 5 interleaved rounds)

Counted by `profiler.rs` (`Isolation`) and `mspt-summary.py` while `soulshale profile` runs:

| side (same code, step 1 counter) | mob ticks | alone | player within 16 blocks | another entity (box reaches 0.5 block) |
|---|---:|---:|---:|---:|
| base `e772104`, release-fast | 86,108 | 70.8 % | 8.4 % | 20.8 % |
| base `e772104`, production | 83,077 | 69.8 % | 10.8 % | 19.4 % |
| candidate `f93c72f` (PR merge ref), release-fast | 86,583 | 72.7 % | 8.5 % | 18.8 % |
| candidate `f93c72f` (PR merge ref), production | 87,966 | 74.0 % | 8.2 % | 17.8 % |

Both sides run the same tick code, so the spread between these rows is the sampling noise of
the counts. The counter is the same in both builds, so the +5.5 % median MSPT delta of the run is
noise too (per round −9 to +8 %), not the cost of the counter.

So about 70–74 % of mob ticks have nothing within reach, and about 9 % have only a player near.
That is the upper bound of step 5's share, before job overhead.

The counter runs only under a profile (`soulshale profile` in the A/B); without a profile the
check is one `Option` test per mob tick.

## Steps (each one measured on its own, CI gate and MSPT A/B)

1. **Isolation predicate (no behaviour change; done, see above).** Count the mobs per tick that could run in
   parallel: no player within the activation range, no other entity whose box reaches its push
   or collision box (`pushing.rs` takes at most `max-entity-collisions` = 8), not in a tile
   boundary. Expected: most passive mobs in a meadow; their share of the mob ticks gives the
   upper bound of the gain. Measure with a span counter, not a guess.
2. **Per-mob random stream (small deviation; `mob_random` in `mobs/entity_phase.rs`, seeded by level seed, game time and network id; other entities keep the level stream; switched by `performance.mobs.random-streams`, off in the `vanilla` profile because the parity goldens pin Vanilla's draws).** Each isolated mob draws from its own stream
   seeded by the world seed, its id and the tick. Vanilla draws the mobs' numbers from one
   stream in walk order, so a seeded world gets other draws (same rates). The tile region mode
   already makes this kind of deviation (`docs/architecture/region-threading.md`); it is named
   in the config text the same way.
3. **Effects buffer for the isolated set (done for the serial walk: each mob's effects go to a reused buffer `WorldMobs::effect_scratch` through `survival::env_over`, appended to the world's effects right after the mob's tick; `cx.actions` were already applied per mob. Behaviour unchanged: the same order, no allocation. The buffer is what a parallel job will own).** `env.out`, `cx.actions` and the speed instances go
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

From the span profile of the MSPT A/B run (790db14): the mob ticks cost
about 240 µs per tick over ~27 mobs. With 4 threads and half to two thirds of them isolated,
the saving is about 0.1 ms per tick before the job overhead. That is the upper bound for this
step; the rest of the walk is not parallel.

## Step 4 protocol (design, before any code moves)

Measured in the code at `83f504d`:

- `mob_mut(` 281 call sites, `store.get_mut(` 123, `ents.mob(` 435, `despawn` 102 in `mob/`, `effect/`,
  `physics` and the contact modules.
- `soulshale-game` has `#![forbid(unsafe_code)]` and `unsafe-baseline.toml` forbids new
  `unsafe` there, so `split_at_mut` over rows is not available.

The safe shape is "take and return": a mob that the predicate isolates is moved out of
`Entities` into a job-owned value, its tick runs on that value with a shared `&Entities` for
reads, and it is put back in walk order. Open question that blocks the first commit: while
the mob is out, the scans that read entity boxes (`SectionIndex::for_each_intersecting`,
`nearest_player`, `colliders_for`, `fishing::find_hit`) must still see it, or the result
changes. Two options, to be decided by measurement on the parity and gameplay tests:

1. The section index keeps the mob's box while it is out (a box copy in the index, updated on
   return). The scans then see the same boxes as in the serial walk.
2. Only mobs with no scan that can reach their box are isolated (the predicate already
   counts this: no player within reach, no entity whose box reaches the mob's push box).

Until this is decided, no move of `mob_mut` call sites is made.
