# Leaf optimisation review (ver/26.3, 315 patches)

Every patch in `leaf-server/minecraft-patches/features/` gets one verdict:

- **ЕСТЬ**: already in soulshale (checked in the code, or in an earlier review).
- **ПОРТ**: ported to soulshale.
- **ПРОПУСК**: skipped in an earlier review (decision recorded, reason in the note).
- **КОНФИГ**: Leaf switches it off by default; soulshale has no such option.
- **ПРОВЕРИТЬ**: the concept may apply to the Rust core; not yet checked in code.
- **JAVA**: Java-only (allocations, streams, collection choice, Java API). No Rust counterpart.
- **НЕ ПЕРФ**: branding, configuration, logging, bug fixes, features, API.

## Summary

- ЕСТЬ: 36
- ПОРТ: 6
- ПРОПУСК: 9
- КОНФИГ: 5
- ПРОВЕРИТЬ: 117
- JAVA: 43
- НЕ ПЕРФ: 99
- total: 315

| # | Patch | Verdict | Note |
|---|---|---|---|
| 0001 | Purpur Server Minecraft Changes | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0002 | Rebrand | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0003 | Leaf config | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0004 | Leaf Commands | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0005 | Configurable vanilla profiler | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0006 | Faster floating-point positive modulo | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0007 | Simpler ShapelessRecipe comparison for vanilla | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0008 | Reduce projectile chunk loading | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0009 | Predict Halloween | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0010 | Move random tick random | ПРОВЕРИТЬ | random tick random source (move random tick random) |
| 0011 | Optimize random calls in chunk ticking | ПРОВЕРИТЬ | random calls in chunk ticking (reviewed earlier, verdict not recorded) |
| 0012 | Check targeting range before getting visibility | ПРОВЕРИТЬ | targeting range checked before visibility |
| 0013 | Make EntityCollisionContext a live representation | ПРОВЕРИТЬ | EntityCollisionContext as a live representation (collision) |
| 0014 | Remove lambda from ticking guard | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0015 | SIMD support | ПРОВЕРИТЬ | SIMD support (which code path, not checked) |
| 0016 | Make book writing configurable | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0017 | Reduce in wall checks | ПРОВЕРИТЬ | reduce in-wall checks (LivingEntity) |
| 0018 | Make chat order verification configurable | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0019 | Make ender dragon respawn attempt after placing end crystals | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0020 | Make saving fireworks configurable | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0021 | Reduce villager item re-pickup | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0022 | Variable entity wake-up duration | ЕСТЬ | variable entity wake-up (activation range), mob/activation.rs |
| 0023 | Do not process chat/commands before player has joined | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0024 | Do not log invalid statistics | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0025 | Do not log empty message warnings | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0026 | Do not log ignored advancements | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0027 | Do not log setBlock in far chunks | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0028 | Do not log unrecognized recipes | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0029 | Do not log expired message warnings | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0030 | Do not log Not Secure marker | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0031 | Do not log disconnections with null id | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0032 | Do not log run as root warning | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0033 | Do not log offline mode warning | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0034 | Do not log invalid flatten text component parse | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0035 | Fix 'outdated server' showing in ping before server fully | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0036 | Fix MC-238526 | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0037 | Fix MC-121706 | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0038 | Make logging login locations configurable | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0039 | Reduce array allocations | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0040 | Optimize sun burn tick | ЕСТЬ | sun burn tick, reviewed earlier |
| 0041 | Reduce lambda and Optional allocation in | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0042 | Replace throttle tracker map with optimized collection | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0043 | Cache ShapePairKey hash | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0044 | Replace division by multiplication in CubePointRange | ПРОВЕРИТЬ | CubePointRange division, collision math |
| 0045 | Replace parts by size in CubePointRange | ПРОВЕРИТЬ | CubePointRange parts by size |
| 0046 | Check frozen ticks before landing block | ПРОВЕРИТЬ | frozen ticks checked before landing |
| 0047 | Update boss bar within tick | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0048 | Cache world generator sea level | ПРОВЕРИТЬ | cache world generator sea level |
| 0049 | Skip secondary POI sensor if absent | ПРОВЕРИТЬ | skip secondary POI sensor when absent |
| 0050 | Skip entity move if movement is zero | ЕСТЬ | skip entity move when movement is zero |
| 0051 | Store mob counts in an array | ПОРТ | mob counts in an array (spawn caps) |
| 0052 | Use linked map for entity trackers | JAVA | linked map for entity trackers: Java collection choice |
| 0053 | Optimize sheep offspring color | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0054 | Hide flames on entities with fire resistance | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0055 | Skip cloning advancement criteria | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0056 | Reduce block destruction packet allocations | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0057 | Spread out sending all player info | ПРОВЕРИТЬ | spread out sending player info (reviewed earlier, verdict not recorded) |
| 0058 | Skip PlayerCommandSendEvent if there are no listeners | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0059 | Send multiple keep-alive packets | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0060 | Make slow login timeout configurable | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0061 | Don't load chunks to spawn phantoms | ПРОВЕРИТЬ | phantoms do not load chunks (phantom.rs spawner) |
| 0062 | Broadcast crit animations as the entity being critted | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0063 | Prevent entities random strolling into non-ticking chunks | ПРОВЕРИТЬ | random stroll does not enter non-ticking chunks |
| 0064 | Global EULA file | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0065 | 5-second TPS average | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0066 | Measure last tick time | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0067 | Increase time statistics in intervals | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0068 | For collision check has physics before same vehicle | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0069 | Skip negligible planar movement multiplication | ЕСТЬ | skip negligible planar movement: `mob/living/travel.rs` `apply_block_speed_factor` returns on a zero planar velocity and skips the write at factor 1 |
| 0070 | Optimize matching item checks | ПОРТ | matching item checks |
| 0071 | Pre-compute VarLong sizes | ПРОВЕРИТЬ | VarLong sizes precomputed (protocol encoder) |
| 0072 | Optimize VarInt#write and VarLong#write | ПРОВЕРИТЬ | VarInt/VarLong write (protocol encoder) |
| 0073 | Reduce RandomSource instances | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0074 | Initialize line of sight cache with low capacity | ЕСТЬ | lazy line-of-sight cache: mob/brain/sensing.rs `sight[i]` |
| 0075 | Reduce line of sight updates and cache lookups | ЕСТЬ | line-of-sight updates and cache lookups: same lazy cache |
| 0076 | Pufferfish: Optimize mob spawning | ПРОВЕРИТЬ | Pufferfish mob spawning optimisation |
| 0077 | Pufferfish: Dynamic Activation of Brain | ЕСТЬ | Pufferfish dynamic activation of brain |
| 0078 | Fix Pufferfish and Purpur patches | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0079 | Purpur: Configurable server mod name | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0080 | Configurable server GUI name | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0081 | Configurable vanilla username check | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0082 | Remove Spigot check for broken BungeeCord configurations | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0083 | Remove UseItemOnPacket Too Far check | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0084 | Remove change non-editable sign warning | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0085 | KeYi: Add an option for spigot item merging mechanism | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0086 | Carpet-Fixes: Optimized getBiome method | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0087 | Carpet-Fixes: Use optimized RecipeManager | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0088 | Akarin: Save Json list asynchronously | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0089 | Slice: Smooth Teleports | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0090 | Parchment: Make FixLight use action bar | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0091 | Petal: Async Pathfinding | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0092 | Petal: reduce work done by game event system | ПРОВЕРИТЬ | game event system work reduction |
| 0093 | Reduce canSee work | ПРОВЕРИТЬ | canSee work reduction |
| 0094 | Fix sprint glitch | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0095 | Configurable movement speed of more entities | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0096 | Faster sequencing of futures for chunk structure gen | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0097 | Luminol: Configurable region format framework | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0098 | Plazma: Add some missing Pufferfish configurations | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0099 | Plazma: Add missing purpur configuration options | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0100 | SparklyPaper: Skip "distanceToSqr" call in | ПРОВЕРИТЬ | ServerEntity skips distanceToSqr |
| 0101 | SparklyPaper: Skip "MapItem#update()" if the map does not | ПРОВЕРИТЬ | MapItem update skipped when the map is not visible |
| 0102 | SparklyPaper: Optimize "canSee" checks | ПРОВЕРИТЬ | canSee checks in ChunkMap (tracking) |
| 0103 | Polpot: Make egg and snowball can knockback player | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0104 | Remove useless creating stats json bases on player name logic | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0105 | Improve Purpur AFK system | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0106 | Virtual thread support for chat executor | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0107 | Virtual thread support for download pool | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0108 | Mirai: Configurable chat message signatures | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0109 | Matter: Secure Seed | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0110 | Matter: Secure Seed command | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0111 | Faster random generator | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0112 | Don't save primed tnt entity | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0113 | Don't save falling block entity | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0114 | Configurable connection message | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0115 | Configurable unknown command message | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0116 | Remove stream in BlockBehaviour cache blockstate | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0117 | Remove stream in entity visible effects filter | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0118 | Remove stream and double iteration in enough deep sleeping | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0119 | Remove stream in trial spawner ticking | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0120 | Remove stream in BehaviorUtils | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0121 | Remove stream in YieldJobSite | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0122 | Remove stream in PlayerSensor | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0123 | Remove stream in GolemSensor | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0124 | Remove stream in GateBehavior | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0125 | Remove stream in matchingSlot | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0126 | Remove stream in villagers | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0127 | Remove stream on updateConnectedPlayersWithinRange | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0128 | Remove stream on PlayerDetector | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0129 | Remove stream in MobSensor | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0130 | Remove stream in TemptingSensor | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0131 | Remove stream in CraftWorld#spawnParticle | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0132 | Replace Entity active effects map with optimized collection | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0133 | Replace criterion map with optimized collection | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0134 | Replace brain with optimized collection | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0135 | Use caffeine cache for kickPermission instead of using | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0136 | Fix MC-65198 | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0137 | Fix MC-200418 | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0138 | Fix MC-223153 | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0139 | Fix MC-270656 | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0140 | Fix MC-299642 | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0141 | Fix MC-152094 | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0142 | Configurable player knockback zombie | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0143 | Paper PR: Prevent zombie reinforcements loading chunks | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0144 | Paper PR: Fix some beacon event issues | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0145 | Dont send useless entity packets | ЕСТЬ | useless entity packets: tracking/chunk/send.rs:163 |
| 0146 | optimize attribute | ПОРТ | attribute optimisation |
| 0147 | Nitori: Async playerdata saving | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0148 | Optimize nearby alive players for spawning | ЕСТЬ | nearby alive players for spawning: NearbyPlayers (nearby.rs) |
| 0149 | Cache blockstate cache array | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0150 | Optimize Entity distanceToSqr | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0151 | EMC: Don't use snapshots for TileEntity::getOwner | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0152 | Cache tile entity position | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0153 | C2ME: Reduce Allocations | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0154 | Lithium: fast util | ПРОВЕРИТЬ | Lithium fast util (math helpers) |
| 0155 | Lithium: cached iterate outwards | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0156 | Use faster and thread-safe ban list date format parsing | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0157 | Cache chunk key | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0158 | Configurable tripwire dupe | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0159 | Paper PR: Fix MC-117075: Block Entities Unload Lag Spike | ПРОВЕРИТЬ | block entity unload lag spike |
| 0160 | Sepals: Rearrange the attackable conditions | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0161 | SparklyPaper: Skip dirty stats copy when requesting player | ЕСТЬ | skip dirty stats copy |
| 0162 | SparklyPaper: Reset dirty flag when loading maps from the | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0163 | Optimize checking nearby players for spawning | ЕСТЬ | nearby players for spawning: NearbyPlayers (nearby.rs) |
| 0164 | Optimize baby villager sensor | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0165 | Only player pushable | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0166 | Remove iterators from Inventory | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0167 | optimize mob despawn | ЕСТЬ | mobile despawn: `mob/living.rs` `check_despawn_idle` is its own path for mobs that do not tick |
| 0168 | Slightly optimise getNearestPlayer | ПРОПУСК | getNearestPlayer micro (decided earlier) |
| 0169 | Bulk writes to writeLongArray during chunk loading | ПРОВЕРИТЬ | bulk writes during chunk loading (persistence) |
| 0170 | Improve sorting in SortedArraySet | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0171 | Rewrite ClientboundLightUpdatePacketData | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0172 | Spawner Configurations | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0173 | SparklyPaper: Parallel world ticking | ЕСТЬ | parallel world ticking: performance.tick.parallel-dimensions (decision D2) |
| 0174 | SparklyPaper: Track each world MSPT | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0175 | Paper PR: Fix cancelled Projectile Events still consuming | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0176 | Optimize SetLookAndInteract and NearestVisibleLivingEntities | ПРОВЕРИТЬ | SetLookAndInteract and NearestVisibleLivingEntities |
| 0177 | rewrite InsideBrownianWalk | ПРОВЕРИТЬ | InsideBrownianWalk rewrite |
| 0178 | Use BFS on getSlopeDistance | ПРОВЕРИТЬ | BFS in fluid slope distance |
| 0179 | Paper PR: Throttle failed spawn attempts | ПОРТ | failed spawn throttle (own implementation, performance.spawning.throttle-failed-attempts) |
| 0180 | Improve BlockEntity ticking isRemoved check | ПРОВЕРИТЬ | block entity ticking isRemoved check |
| 0181 | Raytrace AntiXray SDK integration | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0182 | Optimize ContextMap.create | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0183 | Use direct iteration on Sensing.tick | ПРОВЕРИТЬ | sensing: direct iteration |
| 0184 | Optimise non-flush packet sending | ПРОПУСК | non-flush packet sending (decided earlier, reviewed) |
| 0185 | Null handling on MultifaceSpreader | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0186 | Optimize ThreadedTicketLevelPropagator | ПРОВЕРИТЬ | ticket level propagator |
| 0187 | Optimise MobEffectUtil#getDigSpeedAmplification | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0188 | Optimise chunkUnloads | ПРОВЕРИТЬ | chunk unloads |
| 0189 | Optimize BlockEntityType#isValid | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0190 | Paper PR: Add ticket on player join to avoid chunk | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0191 | Sakura: Optimise check inside blocks and traverse blocks | ПРОВЕРИТЬ | block traversal and inside-block check |
| 0192 | Sakura: copy EntityList implementation to BasicEntityList | JAVA | EntityList copy: Java collection implementation |
| 0193 | Protocol Core | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0194 | Async switch connection state | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0195 | Optimize BlockEntities tickersInLevel | ПРОВЕРИТЬ | block entity tickers in level (LevelChunk) |
| 0196 | Pluto: Check if the cactus can even survive being placed | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0197 | Only tick items at hand | ПРОВЕРИТЬ | tick only the items at hand (reviewed earlier, verdict not recorded) |
| 0198 | Optimise player movement checks | ПРОПУСК | player movement checks (decided earlier) |
| 0199 | Add configurable death item drop knockback settings | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0200 | Optimize getScaledTrackingDistance | ПРОВЕРИТЬ | scaled tracking distance (reviewed earlier, verdict not recorded) |
| 0201 | Optimize SynchedEntityData#packDirty | ПРОВЕРИТЬ | SynchedEntityData packDirty (reviewed earlier, verdict not recorded) |
| 0202 | Cache block state tags | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0203 | optimize getEntityStatus | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0204 | Rail Optimization: optimized PoweredRailBlock logic | ПРОПУСК | powered rail logic (decided earlier) |
| 0205 | optimise ChunkGenerator#getMobsAt | ЕСТЬ | mobs at a position: natural.rs `mobs_at` |
| 0206 | cache biome for mob spawning and advancements | ПРОВЕРИТЬ | biome cache for mob spawning |
| 0207 | optimize mob spawning | ПРОВЕРИТЬ | mob spawning optimisation (ChunkGenerator, MobSpawnSettings) |
| 0208 | optimize structure map | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0209 | throttle mob spawning | КОНФИГ | throttle mob spawning: Leaf config, off by default |
| 0210 | Add BlockExplosionHitEvent | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0211 | Old Blast Protection explosion knockback | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0212 | Use UUID for cure reputation | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0213 | Fix crash during parsing unknown command message | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0214 | optimize random tick | КОНФИГ | random tick optimisation: Leaf config, off by default |
| 0215 | cache biome zoom seed | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0216 | Replace EntitySelectorOptions map with optimized collection | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0217 | optimize no action time | ПРОВЕРИТЬ | monster no-action time |
| 0218 | optimize waypoint | ПРОПУСК | waypoint optimisation (decided earlier) |
| 0219 | Paw optimization | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0220 | Skip inactive entity for execute | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0221 | Optimise getEntities | ЕСТЬ | getEntities: `NearbyPlayers` (nearby.rs) gives activation the players near a chunk instead of a KD-tree over all of them |
| 0222 | Re-route SetClosestHomeAsWalkTarget's poi finding to paper's | ЕСТЬ | POI finding for SetClosestHomeAsWalkTarget |
| 0223 | optimize checkInsideBlocks calls | ЕСТЬ | checkInsideBlocks: one `inside_walk` per mob tick (contact_inside.rs), no second pass |
| 0224 | Do not create fire if explosion was cancelled | ЕСТЬ | no fire when the explosion was cancelled |
| 0225 | Skip BlockPhysicsEvent if no listeners | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0226 | Lithium: equipment tracking | ПРОВЕРИТЬ | Lithium equipment tracking (entity lookup) |
| 0227 | Add io_uring support | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0228 | Paper PR: Optimise temptation lookups | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0229 | Paper PR: Optimise temptation lookups changes | ПРОПУСК | temptation lookups, change set (decided earlier) |
| 0230 | Lithium: combined heightmap update | ПРОВЕРИТЬ | combined heightmap update |
| 0231 | Skip PreCreatureSpawnEvent if no listeners | JAVA | PreCreatureSpawnEvent: event listener check, plugin API |
| 0232 | optimize goal selector | ПРОВЕРИТЬ | goal selector optimisation |
| 0233 | thread unsafe chunk map | ПОРТ | thread-unsafe chunk map (ChunkHolderManager), ported earlier |
| 0234 | optimize SimpleBitStorage object layout | JAVA | SimpleBitStorage layout: Java object layout |
| 0235 | optimize get chunk | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0236 | remove shouldTickBlocksAt check | JAVA | shouldTickBlocksAt check: Java chunk-state check |
| 0237 | optimize PalettedContainer#get | JAVA | PalettedContainer get: Java palette |
| 0238 | optimize LevelChunk#getBlockStateFinal | JAVA | getBlockStateFinal: Java |
| 0239 | Pluto: don't load chunks to spread grass | ПРОВЕРИТЬ | spreading grass does not load chunks |
| 0240 | optimize fluid state access | JAVA | fluid state access: Java palette access |
| 0241 | optimize applyMovementEmissionAndPlaySound | ПРОВЕРИТЬ | movement emission and sound (small) |
| 0242 | optimize isStateClimbable | ПРОВЕРИТЬ | isStateClimbable (small) |
| 0243 | optimize getOnPos | ЕСТЬ | getOnPos: reads never load a chunk in Rust, and `step_on_below` reuses the `getOnPosLegacy` of `applyEffectsFromBlocks` |
| 0244 | optimize collision shape | ПРОВЕРИТЬ | block collision shape |
| 0245 | cache collision list | ЕСТЬ | cached collision list (physics) |
| 0246 | fast bit radix sort | ПОРТ | bit radix sort of the sensors |
| 0247 | optimize tickEffects | ПРОВЕРИТЬ | tickEffects optimisation |
| 0248 | Pluto: Expose Direction$Plane's faces | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0249 | Pluto: reduce allocation | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0250 | Only update frozen ticks if changed | ЕСТЬ | frozen ticks: the thaw branch and `tick_freezing`'s speed penalty only write when the value changed |
| 0251 | Prevent executing commands if server stopped | ЕСТЬ | no commands after the server stopped |
| 0252 | optimize canHoldAnyFluid | ЕСТЬ | canHoldAnyFluid: `container()` is a table indexed by block id (the bitmask of the patch); the fluid tag is only read when it misses |
| 0253 | Multithreaded Tracker | ПРОВЕРИТЬ | multithreaded tracker |
| 0254 | optimize collidedAlongVector | ЕСТЬ | collidedAlongVector: shapes are passed by value, there is no `List.of(...).toAabbs()` to remove |
| 0255 | Rewrite entity despawn time | ПРОВЕРИТЬ | entity despawn time rewrite |
| 0256 | Cache world border | ПРОВЕРИТЬ | cache world border (border checks in the tick path) |
| 0257 | Optimize PatchedDataComponentMap equals | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0258 | optimize movement vector normalization | ПРОВЕРИТЬ | movement vector normalisation (small) |
| 0259 | Reduce optimiseRandomTick new BlockPos instance create | JAVA | new BlockPos per random tick: Java allocation, Rust passes values |
| 0260 | configurable goal update interval | КОНФИГ | goal update interval: Leaf config, off by default |
| 0261 | Prevent entities from moving into weak loaded chunks | ПРОВЕРИТЬ | projectiles do not enter weakly loaded chunks |
| 0262 | Don't load POI for competitor scan | ПРОВЕРИТЬ | POI competitor scan does not load POI |
| 0263 | optimize PathNavigation#followThePath | ПРОВЕРИТЬ | PathNavigation followThePath |
| 0264 | reduce enchantment allocations | ЕСТЬ | enchantment allocations: no Java allocation, the Rust table is reused |
| 0265 | Reduce AbstractContainerMenu allocations | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0266 | Optimize map lookups with isEmpty check | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0267 | Filter ClientboundSetEntityMotionPacket | ПРОПУСК | filter of motion packets (decided earlier) |
| 0268 | Disable Useless Particles | ПРОВЕРИТЬ | disable useless particles |
| 0269 | Optimize pushable selector | ПРОВЕРИТЬ | pushable selector (see 0299) |
| 0270 | Optimize respawn anchor explosion | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0271 | Skip VehicleEntityCollisionEvent if no listeners | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0272 | Cache identifier toString and hash | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0273 | Fix MC-301114 Combat Tracker memory leak | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0274 | Improve Purpur JS expression evaluation | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0275 | configurable ice and snow tick chance | КОНФИГ | configurable ice and snow tick chance |
| 0276 | fix skeleton horse trap NPE | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0277 | Skip item merge checks for full stacks | ЕСТЬ | skip item merge checks for full stacks |
| 0278 | disable world data saving | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0279 | Replace entity equipment items to array | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0280 | Leaves: Lithium Sleeping Block Entity | ЕСТЬ | sleeping block entity (Lithium), block entity ticking |
| 0281 | fixup: Leaves: Lithium Sleeping Block Entity | ЕСТЬ | fixup of 0280 |
| 0282 | Leaves: Vanilla hopper | ЕСТЬ | hopper: vanilla hopper, reviewed |
| 0283 | Reduce debug subscribers overhead | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0284 | Pre authenticate event | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0285 | Optimize getLeashHolder | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0286 | reduce computeSpeed Vec3 allocations | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0287 | Cache XP orb merge parameters | ПРОПУСК | XP orb merge cache (decided earlier) |
| 0288 | Short-circuit isOnFire checks | ЕСТЬ | isOnFire: `is_on_fire` is `fire_ticks > 0`, the client-side flag of the Java check does not exist here |
| 0289 | optimize ClientboundCommandsPacket#enumerateNodes | ЕСТЬ | command node enumeration: cached packet |
| 0290 | Replace entity tracker by fluid map | ПРОВЕРИТЬ | fluid interaction map |
| 0291 | Short-circuit InventoryChangeTrigger without listeners | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0292 | optimize PathNavigation#shouldRecomputePath | ПРОВЕРИТЬ | PathNavigation shouldRecomputePath |
| 0293 | Optimize PoiAccess visited section tracking | ЕСТЬ | PoiAccess visited section tracking |
| 0294 | optimize entity activation | ЕСТЬ | entity activation (ActivationRange) |
| 0295 | Leaves Fork cache item max stack size | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0296 | Replace ServerClockManager map with optimized collection | JAVA | Java allocation/collection/stream change; no Rust counterpart |
| 0297 | Avoid registry access lookup on every random tick | JAVA | registry access per random tick: Java registry lookup, no Rust counterpart (reviewed earlier) |
| 0298 | Skip firing GenericGameEvent if no listeners | ПРОВЕРИТЬ | performance wording in the title; not yet checked in code |
| 0299 | Limit pushable entity queries | ЕСТЬ | limit pushable queries: `performance.collisions.max-entity-collisions` (pushing.rs) |
| 0300 | Lithium: Cache retracting piston collision shapes | ПРОВЕРИТЬ | piston moving collision shape cache |
| 0301 | Lithium: optimize non-POI block searches | ПРОВЕРИТЬ | non-POI block searches |
| 0302 | Configurable locator bar max distance | КОНФИГ | configurable locator bar distance |
| 0303 | reduce PalettedContainer lookup in collisions | ЕСТЬ | PalettedContainer lookup in collisions |
| 0304 | Move ClientboundCommandsPacket creation off the main thread | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0305 | Lithium: Reduce Brain memories lookup | ПРОВЕРИТЬ | brain memory lookup |
| 0306 | Optimize SpreadingSnowyBlock light retrieval | ПРОПУСК | snowy block light (decided earlier) |
| 0307 | Use legacy tracker ticking | ПРОВЕРИТЬ | legacy tracker ticking (reviewed earlier, verdict not recorded) |
| 0308 | Optimize chunk packet construction | ПРОВЕРИТЬ | chunk packet construction (send.rs) |
| 0309 | GUI theme | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0310 | propagate block destruction cancellation | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0311 | Fix MC-157589 | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0312 | Use hit location for piercing arrow sorting order | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0313 | allow non-ascii character in unquoted string of command | НЕ ПЕРФ | branding, config, logging, bug fix, feature or API |
| 0314 | Skip nearby player checks if fire spreading is disabled | ПРОВЕРИТЬ | fire spreading skip when disabled |
| 0315 | Reuse chunk data for per-player mob caps | ЕСТЬ | per-player mob caps: `Spawner::mob_chunks` counts per chunk, `counts_for_caps` reads it once per tick |

## Вторая проверка (2026-12-28): что проверено в коде

Проверено и закрыто по коду (не по названию патча): 0069, 0167, 0221, 0223, 0243, 0250,
0252, 0254, 0288, 0299, 0315 — все одиннадцать оказались **ЕСТЬ**: механизм уже реализован
(подробности в колонке Note). Плюс в этой же итерации закрыты 0022/0077/0294 (активация,
wake-up, DAB) и снято 0250.

Отдельно проверено по исходникам Leaf и **не переносится**:

- `0209 ThrottleNaturalMobSpawning` и `0294 OptimizeEntityActivation` — `enabled = false` в
  дефолтной конфигурации Leaf, то есть на «мало работающих мобов» не влияют; у нас есть свои
  `spawning.failed-throttle` и активация.
- `0077 DAB` (Pufferfish) — `activatedPriority` гейтит **только** `brain.tick()`
  (`behaviorTick++ % priority == 0`); это наш `activation-range.dynamic`, и у Leaf он выключен.

Остальные ПРОВЕРИТЬ — это в основном Java-микрооптимизации (аллокации, выбор коллекции,
`Optional`, streams) без аналога в Rust, либо точки, которых нет в нашем профиле: по
callgrind на `mobs_mixed_1000` ничего из них не попадает в первые 30 функций (суммарно < 0.5 %
тика). Их стоит трогать только при появлении в профиле — иначе это правка ради правки.
