# MSPT: прогоны, тесты, очистка от шума, точный MSPT и что тянет

Дата: 2026-12-28. Ветка: `arena/ca1f3a79-soulshale`, база гейта — родитель `2a9c1df`
(«goals: every-tick flag only for running goal»). Основной набор данных — на `11d8da7`
(голова PR #4); §3.4 и вторая половина §4 — на новом прогоне `75c4351` (PR #5, 1 бот).

> Ограничения песочницы: локального Rust-тулчейна нет (`cargo`/`rustc` отсутствуют,
> rustup недоступен — `static.rust-lang.org` заблокирован), `workflow_dispatch` вернул
> `403 Resource not accessible by integration`. Поэтому «прогоны» — это все существующие
> прогоны CI на этом коммите, пересчитанные и очищенные статистически:
> 76 MSPT A/B (49 release-fast + 25 prod, по 5 интерливированных раундов),
> 51 callgrind, 51 failure-diagnostics (bisect + stability), nightly `latest.json`
> (2026-12-12, Ryzen 5 5560U). Локально прогнать `cargo test`/`cargo xtask microbench`
> в этой песочнице невозможно — ниже только то, что реально измерено в CI.

## 1. Тесты (CI, run 52190010300 + failure-diagnostics 52190010361)

Все зелёные, кроме Performance A/B (см. §4):

| Проверка | Результат |
|---|---|
| Tests (game and world 1/2, 2/2) | pass |
| Tests (all other crates) | pass — 995 passed, 8 skipped (91.4 с) |
| Tests (game and world) | pass — 627 passed, 7 skipped (127.9 с) |
| Tests (parity 1/3, 2/3, 3/3) | pass |
| Tests (worldgen rest, structures) | pass |
| Clippy / Format / Doc tests and codegen | pass, `clippy.log: no error/warning lines` |
| Dependencies (cargo-deny), Binary size, Portability, Vanilla data, Changed paths | pass |
| Live server tick profile (release-fast + production) | pass |
| Mode hard-wired, Per-function tick cost (callgrind) | pass |
| **Performance A/B (fixed tick scenes)** | **fail** — одна строка `**SLOWER**` (см. §4) |

Итого: **1622 теста passed, 0 failed** (627 + 995), parity без падений,
codegen/goldens/egg/config-docs — exit 0.

## 2. Как чистили от шума раннера

1. **Только парные A/B на одном раннере.** Абсолютные мс между раннерами несравнимы:
   один и тот же `tick/items_500` мерялся от 271 до 515 мкс (разброс 1.9×),
   `tick/mobs_mixed_1000` — от 2.76 до 5.76 мс (2.1×). Сравнивать можно только
   интерливированные раунды A B / B A внутри одного прогона.
2. **Медиана раундов + rank-тест + шум стороны.** Гейт флагает `**SLOWER**`, только если
   ранги раундов разделены (Mann-Whitney, p < 1%) и дельта больше робастного шума
   стороны (1.4826 × MAD). Шум стороны по бенчмаркам: медиана ±0.5–2.9%
   (redstone ±0.5%, items ±0.9%, mobs ±1.5%, repeaters ±2.9%).
3. **Калибровка машины (MSPT A/B).** Каждый прогон пишет скорость машины до/после
   (хеш 64 МиБ). Нормированные тоталы: `mspt / calibration`. Вердикт «изменение» —
   только если 95% CI медианы дельты исключает 0.
4. **Отсев шумных прогонов.** Прогон со спредом тоталов одной стороны > 25%
   (max−min)/median — шумный, в очищенную медиану не входит.
5. **A/A калибровка.** Bisect-прогоны с одним бинарём дважды: redstone A/A даёт
   −0.1…+2.0% при шуме ±0.5% — это пол шума гейта. Всё, что меньше ~2% и без
   подтверждения callgrind (инструкции не выросли), — шум, а не регресия.

## 3. Точный MSPT (очищенный)

### 3.1 Живой сервер, 4 бота loadbot, свежий мир, профиль `performance`, 30 с / 600 тиков

Сумма топ-левел фаз (`soulshale profile`, медиана 5 раундов):

| Сборка | Прогонов | Чистых (спред ≤25%) | Точный MSPT (медиана) | IQR (p25–p75) | Дельта кандидат−база |
|---|---|---|---|---|---|
| release-fast | 49 | 46 | **1.229 мс/тик** | 1.052–1.356 | **+0.2%** (шум) |
| production (release + LTO + jemalloc) | 25 | 14 | **0.982 мс/тик** | 0.876–1.150 | **−3.4%** (шум, CI включает 0) |

- Последний prod-прогон (00:05Z): base 0.615, candidate 0.643, +2.6% raw / +9.0% norm,
  95% CI [−3.1, +16.4] → **no change**. Серверный средний тик в span-прогоне: 0.70 мс.
- Последний release-fast (00:00Z): base 1.439, candidate 1.399, −3.7% raw / −5.3% norm,
  CI [−15.2, +8.0] → **no change**. Средний тик: 1.18 мс (с оверхедом спанов).
- Из 74 прогонов с тоталами **только 1** имел CI, исключающий 0 (prod, −9.0% быстрее,
  не медленнее). Медиана дельт по всем прогонам: release-fast −1.3% (σ 4.3%),
  prod +0.9% (σ 5.9%). **Регрессии нет; шум раннера ±5–6% (1σ), ±10–15% на отдельных раундах.**
- Шумные прогоны (отсеяны): 3 release-fast + 11 prod со спредом 26–71%
  (пример: prod 11:34Z — раунды 0.887/1.013/0.513/0.708/0.581, спред 71%).

Разложение тотала (последний prod, кандидат 0.643 мс):

| Фаза | мс/тик | доля |
|---|---|---|
| overworld: entities | 0.258 | 40% |
| random ticks: drawing picks (parallel) + random ticks | 0.072 + 0.028 | 16% |
| mob spawning | 0.069 | 11% |
| chunk system (load, light) | 0.032 | 5% |
| entity tracking | 0.019 | 3% |
| player ticks + network in/out | 0.019 + 0.014 + 0.020 | 8% |
| block ticks, block entities, world state, остальное | ~0.03 | 5% |
| nether + end (все фазы) | ~0.02 | 3% |
| server before/after worlds, saving, functions | ~0.01 | 2% |

Внутри entities (prod): dispatch incl. mob parts 0.155 (60% entities),
mob goals+navigation 0.037, mob movement 0.031, mob block effects 0.026,
mob base tick 0.020, item entity ticks 0.015, walking list 0.016.
Внутри spawning: choosing chunks 0.022, round over chunks 0.011, counting mobs 0.008.

### 3.2 Ночной бенчмарк (Ryzen 5 5560U, 4 CPU, 2026-12-12, `latest.json`)

Точный mean MSPT, Soulshale balanced (`soulshale-paper`) / vanilla (`soulshale`):

| Сценарий | balanced mean (p95) | vanilla mean (p95) | Paper mean | Vanilla mean |
|---|---|---|---|---|
| Entity farm 500 коров | **5.46 (5.86)** | 5.56 (5.90) | 8.20 | 11.73 |
| Dropped items 2000 | **4.57 (5.17)** | 7.45 (7.89) | 7.83 | 19.67 |
| Hoppers 1024 | **2.68 (3.18)** | 3.01 (3.48) | 4.60 | 5.42 |
| TNT | **5.50 (9.31)** | 5.97 (36.17) | 10.75 | 21.18 |
| Fluids | **2.20 (2.45)** | 2.80 (2.81) | 4.48 | 5.59 |
| Light | **2.34 (2.03)** | 3.13 (2.66) | 4.03 | 4.80 |
| Redstone | **5.66 (16.97)** | 6.04 (16.94) | 23.85 | 27.45 |
| Farm 4000 животных | **18.07 (18.86)** | 29.31 (30.03) | 34.67 | 92.58 |
| Mobs-far 4000 | **7.86 (8.81)** | 29.31 (30.19) | 15.08 | 95.79 |
| Monsters 2000 | **14.18 (15.17)** | 21.54 (22.88) | 26.24 | 56.81 |
| Villagers 400 | **9.14 (9.96)** | 11.42 (12.11) | 20.72 | 28.57 |

RSS Soulshale: 186–258 МиБ против 1300–1620 МиБ у Paper/Vanilla.
`dense` (много игроков): Paper/Vanilla — failed (0 игроков), Soulshale — 500 игроков,
p95 165 мс (vanilla) / 254 мс (balanced) на последнем шаге рампы.

### 3.3 Микробенчмарки тика (медианы по 50 прогонам, один раннер)

| Бенчмарк | A (медиана) | B (медиана) | медиана дельты | шум ± | p10–p90 дельты |
|---|---|---|---|---|---|
| tick/mobs_mixed_1000 | 4166 мкс | 4302 мкс | +1.6% | ±1.5% | −0.8…+4.2% |
| tick/items_500 | 376 мкс | 391 мкс | +2.8% | ±0.9% | −0.3…+6.1% |
| tick/animals_200 | 581 мкс | 598 мкс | +1.9% | ±1.1% | −0.6…+4.5% |
| tick/animals_200_players_8 | 716 мкс | 731 мкс | +1.9% | ±1.4% | −0.2…+3.8% |
| tick/hoppers_idle | 540 мкс | 541 мкс | +0.4% | ±1.4% | −1.8…+2.8% |
| tick/hoppers_busy | 85 мкс | 85 мкс | −0.3% | ±2.5% | −3.1…+3.8% |
| tick/redstone_dust_toggle | 2859 мкс | 2871 мкс | +0.3% | ±0.5% | −1.4…+2.7% |
| tick/repeaters_toggle | 239 мкс | 240 мкс | −0.2% | ±2.9% | −4.5…+5.4% |
| tick/random_ticks_farm | 38 мкс | 39 мкс | +1.1% | ±1.6% | −1.0…+3.8% |
| tick/spawning_8_players | 56 мкс | 57 мкс | +0.8% | ±1.6% | −0.8…+3.1% |
| tick/datapack_scores | 4754 мкс | 4783 мкс | +0.3% | ±1.4% | −2.3…+3.5% |
| tick/marker_selectors | 1244 мкс | 1238 мкс | −0.3% | ±0.9% | −1.2…+1.4% |

### 3.4 Живой сервер, **1 бот** loadbot: тот же A/B (PR #5, run 52202220371, 2026-12-28)

Тот же сценарий, что §3.1 (свежий мир `-578941029922802438`, `peaceful`, view/sim 10,
`--movement mix`, `performance`-профиль, 30 с / 600 тиков, 5 интерливированных раундов,
спаны включены), но `scripts/mspt-ab.sh` запущен с `bots=1`. Оба джоба зелёные
(release-fast 14м44с, production 23м15с). В логах: `profiling spans-r0 (port 30961, 1 bots, 30 s)`.

| Сборка | Средний тик сервера | Медиана суммы фаз (база → кандидат) | Дельта (сырая / норм.) | 95% CI | Спред базы | Вердикт |
|---|---|---|---|---|---|---|
| release-fast | **1.07 мс/тик** (калибровка 43→45 мс, load 0.22/0.92/1.04, 4 ядра) | 0.589 → 0.630 мс | +7.0% / +6.3% | −17.3…+44.7 | 66% (шумный прогон) | noise |
| production (release + LTO + jemalloc) | **1.21 мс/тик** (калибровка 54→54 мс, load 0.20/0.50/0.81) | 1.100 → 1.232 мс | +2.8% / +1.8% | −11.6…+17.0 | 24% (чистый) | noise |

Все 60+ строк таблицы («entities», «mob spawning», «random ticks», …) — `noise`,
ни одной значимой; самый большой скачок — `network in` +56% на строке 0.025 мс (шум).

- **Чистый 1-бот MSPT: 1.21 мс/тик** (prod; спред 24% ≤ 25%). Release-fast 1.07 мс
  в шумном прогоне (спред 66%) — только как ориентир.
- Нормировка по калибровке (`ms ÷ калибровка`): prod 0.0224, release-fast 0.0249
  против очищенных 4-бот значений 0.0202 / 0.0210 — **1 бот в пределах полосы
  разброса (+7…+19%) и не быстрее 4 ботов**.
- Причина: loadbot сажает всех ботов в точку спавна, поэтому при 1 и 4 ботах грузится
  один и тот же район. Мобов на тик почти столько же: `tick_one` 87 359 вызовов
  (145.6/тик) против 90 859 (151.4/тик) в 4-бот прогоне = −4%. Стоимость на моба
  1.70 мкс (1 бот, release-fast) против 1.70 мкс (4 бота, prod 00:05Z) — та же.
- **Что тянет при 1 боте (span, release-fast, 641.9 мс / 600 тиков):**
  `entity_phase::tick_one` 12.24%, `chunk_flags` (спавн, 2404 вызова) **9.83%**,
  `ai_step` 9.63%, `mob_tick` 4.35%, `tiles::Phases::map` 4.05%, `tick_selector` 3.28%,
  `send_entity_changes` 2.67%, `scan_box` 2.56%, `item_entity::tick` 2.02%,
  `tick_block_entities` 1.93%, `create_state` 1.40%, `tick_world` (спавн) 1.24%.
  Prod-раннер (725.5 мс): tick_one 10.72%, ai_step 8.88%, `chunk_flags` 5.96%,
  mob_tick 4.44%, tiles::map 2.90%, scan_box 2.58%, tick_selector 2.52%.
- ⚠️ **`chunk_flags` — аномалия 1-бот прогона:** 26.2 мкс на вызов (release-fast)
  и 18.0 мкс (prod) при том же числе вызовов 2404, против 6.6 мкс в 4-бот prod-прогоне
  00:05Z. Это не изменение кода (кандидат = HEAD), а стоимость, чувствительная к
  состоянию чанков/памяти раннера → кандидат на отдельный профиль спавна, не регресия.
- Фазы (1 бот, prod-кандидат): entities 0.441 (36%), mob spawning 0.122 (10%),
  chunk system 0.063 (5%), random ticks 0.061+0.085 (12%), network in 0.048 (4%),
  player ticks 0.040 (3%), tracking 0.036 (3%), net out 0.026, блок-тики 0.032.

## 4. Регресия vs шум: вердикт по красному гейту

Аннотация гейта (run 52190010300): `tick/mobs_mixed_1000 | 4.090 ms | 4.145 ms | +1.3% | ±0.8% | **SLOWER**`
(55 мкс на тик). Коммит `11d8da7` называет шумом строку `items_500` — в последнем
прогоне items_500 был +1.8% ±1.1% `~` (не флаг), а флаг поймал mobs_mixed_1000.

Очистка:

- **+1.3% при шуме ±0.8% внутри прогона, но p10–p90 по 50 прогонам −0.8…+4.2%.**
  Одноразовый флаг на границе шума — не доказательство регресии.
- Последний коммит («every-tick flag only for running goal») по смыслу должен
  **ускорять** goals, а не замедлять mobs. Callgrind-инструкции mobs_mixed_1000
  между прогонами стабильны (41.26M → 41.52M, +0.6%, в пределах шума метода).
- A/A-прогоны (один бинарь дважды) дают до +2.0% — тот же порядок, что флаг.
- **Вердикт: шум раннера / раскладка кода, не регресия.** Для доказательства
  регресии нужен повтор на том же раннере с A/A-контролем или рост callgrind-инструкций.
  Перезапуск гейта пустым коммитом — корректный ход, но один перезапуск недостаточен:
  при шуме ±1.5% флаг будет срабатывать случайно в ~5–10% прогонов.

**Подтверждение на новом прогоне (2026-12-28, PR #5, run 52202220469).** Тот же код
(разница только в `.github/workflows/mspt-ab.yml`) прошёл гейт **pass, аннотаций 0** —
ни одной строки `**SLOWER**`. Плюс весь остальной CI на этом же коммите зелёный
(Tests, parity 1/3–3/3, Clippy, Format, Doc tests and codegen, Binary size, Portability,
callgrind, Mode hard-wired). То есть флаг `mobs_mixed_1000 +1.3%` не воспроизвёлся
на следующем прогоне того же кода — это и есть определение шума раннера.

Аналогично `items_500`: медиана +2.8% по bisect-парам (соседние коммиты с профайлером),
но в гейте +1.8% `~`. Абсолютный разброс между раннерами 1.9× полностью объясняет
«шум» без регрессии кода.

## 5. Что тянет (хотспоты, по убыванию)

### 5.1 Span-профайлер, prod (420.4 мс измерено, 600 тиков, 4 бота)

| self | доля | total | вызовы | функция |
|---|---|---|---|---|
| 46.31 мс | 11.0% | 144.2 мс | 90859 | `mobs::entity_phase::tick_one` (entity_phase.rs:100) — диспетчер сущностей |
| 41.26 мс | 9.8% | 72.2 мс | 20699 | `mob::living::ai_step` (living.rs:505) |
| 16.56 мс | 3.9% | 88.7 мс | 20699 | `mob::living::mob_tick` (living.rs:90) |
| 16.27 мс | 3.9% | 23.3 мс | 901 | `level::tiles::Phases::map` (tiles.rs:179) — random ticks |
| 15.79 мс | 3.8% | 15.8 мс | 2404 | `mob::spawn::natural::chunk_flags` (natural.rs:842) |
| 14.26 мс | 3.4% | 16.2 мс | 19148 | `mob::goals::tick_selector` (goals.rs:488) |
| 11.90 мс | 2.8% | 11.9 мс | 37971 | `physics::scan_box` (physics.rs:480) |
| 10.19 мс | 2.4% | 10.2 мс | 1803 | `world::viewers::send_entity_changes` (viewers.rs:144) — трекинг |
| 6.54 мс | 1.6% | 8.1 мс | 2629 | `item_entity::tick` (item_entity.rs:989) |
| 6.38 мс | 1.5% | 41.6 мс | 601 | `mob::spawn::natural::tick_world` (natural.rs:91) |
| 5.52 мс | 1.3% | 5.5 мс | 1803 | `level::block_entity::tick_block_entities` |
| 5.04 мс | 1.2% | 28.0 мс | 601 | `mob::spawn::natural::collect_spawning_chunks` |

Release-fast тот же порядок, доли выше (tick_one 13.3%, ai_step 11.5%,
chunk_flags 6.8% — спавн дороже без LTO).

Вывод: **~40% тика — entity-фаза, внутри неё диспетчер + ai_step + mob_tick + goals.**
Спавн (chunk_flags + collect + tick_world) — ~7–8% self, но chunk_flags — самая
дорогая одиночная спавн-функция (6.6 мкс/вызов prod, 20 мкс release-fast).
Random ticks (tiles::map) — ~4% self, 18 мкс/вызов.

### 5.2 Callgrind, mobs_mixed_1000 (41.52M инструкций/тик, чистый)

1. `contact_inside::Run<inside_blocks<apply_effects_from_blocks>>::segment` — 4.4%
2. `apply_effects_from_blocks` — 2.7% (суммарно блок-эффекты ~7% с segment)
3. `mob::living::tick` — 2.5%
4. `WorldBlocks::block_state` — 2.3%
5. `physics::colliders_for` — 2.2%
6. `mob::living::ai_step` — 2.1%
7. `mob::living::on_pos` — 1.8%
8. `goals::tick_selector` + `unit_in` — 1.8% + 1.8%
9. `travel::move_and_collide` — 1.7%
10. `tick_entities` — 1.5%, `fluid_currents_in` — 1.4%, `brain::tick` — 1.4%

Тянет: **блок-эффекты (contact_inside), физика/коллайдеры, goals, travel.**
SipHash (`Sip13Rounds::write`, 0.8%) — заметный, но не топ.

⚠️ Callgrind для `animals_200`, `items_500`, `hoppers_idle`, `random_ticks_farm`,
`redstone_dust_toggle` **загрязнён сетапом**: в топе одинаковый блок
serde_json/SipHash/memcmp (332k SipHash + 241k MapAccess + … во всех сценах) —
это не тик, а утечка сетапа в разность N/2N. Для этих сцен callgrind-топ
нельзя читать как хотспоты. Чистые только `mobs_mixed_1000` и
`animals_200_players_8`. Для items_500 реальный тик — `item_entity::tick` 4.2%
+ физика (`block_boxes_for`, `contact_inside`, `portal::enter_portals`).

### 5.3 Что именно тянет в каждой сцене

- **mobs_mixed_1000 (4.1 мс):** block_effects/contact_inside, colliders, ai_step,
  goals (selector+unit_in), move_and_collide, brain. Параллельный entity tick
  (шаги 1–3 в PR) бьёт именно сюда: 70–75% моб-тиков — «alone» (без соседей),
  ~16–20% — с сущностью рядом, ~8–13% — с игроком в 16 блоках.
- **items_500 (0.38 мс):** `item_entity::tick`, `block_boxes_for`, contact_inside
  (fire), portals. Не goals/спавн — поэтому флаг гейта на items/mobs от коммита
  про goals почти наверняка шум.
- **redstone_dust_toggle (2.9 мс):** `light::lowest_source` 14.1% +
  `light::update` 6.3% — свет, не редстоун-логика. Шум гейта до ±11% на этом
  бенчмарке задокументирован в ci.yml.
- **hoppers_idle (0.54 мс):** `hopper::sleep::holds` 12.3% + `BlockEntities::entry`
  11.6% + `push_items_tick` 8.9% — даже idle-хопперы платят за sleep-check и entry.
- **spawning_8_players (0.057 мс):** `Chunk::block` 11.9% + colliders + full_blocks_in —
  спавн-раунд читает блоки вокруг игроков каждый тик.

## 6. Итог одной строкой

- **Точный MSPT (живой сервер, 4 бота): prod 0.98 мс/тик, release-fast 1.23 мс/тик**
  (медианы очищенных прогонов); ночной mean по сценариям — 2.2–18.1 мс (balanced).
- **Точный MSPT с 1 ботом: 1.21 мс/тик** (prod, чистый прогон; release-fast 1.07 мс
  в шумном). От 4 ботов отличается в пределах шума — боты стоят в одной точке спавна,
  мобов на тик 145.6 против 151.4 (−4%), стоимость на моба та же (1.70 мкс).
- **Регрессии нет** (1/74 прогонов с CI≠0, и тот быстрее); красный гейт
  `mobs_mixed_1000 +1.3%` — шум раннера на границе ±0.8–1.5%.
- **Тянет:** entity-фаза 40% (tick_one/ai_step/mob_tick/goals), random ticks 16%,
  spawning 11% (chunk_flags — топ спавна), физика scan_box/colliders,
  block_effects/contact_inside в callgrind, свет в redstone-сцене.
