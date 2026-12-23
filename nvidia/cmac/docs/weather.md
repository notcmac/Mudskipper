# Weather fix (game build 1.0.2.1)

The title's weather can stay on one preset (usually clear and sunny), and its season on the first chapter's
winter, for a whole playthrough. It is the title's own behaviour, on the consoles as here, and the layer does not
cause it. The `weather_fix` option puts three things right. It is **off by default** and experimental.

## Turning it on

- `F10` → *Weather fix* → on (Classic: the Picture page; New Look: Display → Weather), then restart the game, or
- `weather_fix = on` in `data\7952987A\settings.ini`, or
- `CMAC_WEATHER_FIX=1` (`CMAC_WEATHER_FIX=0` forces it off, whatever the file says).

It is read once at start. `play.log` then has one line: `weather fix: on for build 1.0.2.1 ...`, or why it was left
out. On any other game build nothing is read or changed.

Until 2026-12-22 that line was only written when the fix placed its own hook. On the retail build it shares the
rain fix's hook, and that way said nothing: a log from before that date with no `weather fix:` line does not show
the fix was off. Both ways write the line now (the shared one ends `..., on the hook it shares with the rain fix`).

## What it does

| The title's fault | What the fix does |
|---|---|
| A timed weather hold is only cleared after its end time on a path the weather update skips while a weather type is forced or frozen, so the hold stays. | Clears a hold the title's own test says is past, as the title does. |
| Scripts force a weather type (missions and activities do, on purpose) and some never let go. | Lets go of it through the title's own release (which also ends a freeze) when it is still on ten in-game minutes after a save (the title does not save during a mission), or has been on for a whole in-game day. Never while a timed transition or hold runs. |
| The season stays the first chapter's winter whatever the story's progress, and saves keep it. | Asks the title, through its own function, for the season of the furthest story chapter reached: only forward, only at start, after a load or a time skip, or at a new chapter, and never over a season a script has picked since. |

Which weather a day gets stays the title's schedule: four seasons of two cycles each, every cycle dozens of
authored 24-hour patterns. An in-game day is about 48 minutes. Winter is mostly clear by design; the later seasons
bring the showers and storms. So after turning the fix on, expect the sky to start changing within an in-game day
or two, not at once.

Not covered: rain falling under a clear sky, or a rainy sky with no rain. That is a different report and nothing
here changes how weather is drawn. (The rain fix, `rain_fix`, is for the second of these: see below.)

### What neither fix does

Neither makes rain more frequent. The weather fix clears what keeps the title's schedule from running and sets the
chapter's season; the rain fix makes a rain type that the schedule brings actually rain. How often a rain type comes
is the title's schedule for the season, and a season with little rain in it stays that way. The line
`weather watch: an in-game day ended` (below) counts how much of a day had a rain type in the weather, which is
the figure to look at before anything else when there is "no rain".

Known limits of the weather fix, none changed on 2026-12-22 because none could be shown wrong without the game
(each now has its line in the log, so a play session can show it):

- A forced weather is let go of slowly: ten in-game minutes after a save made while it is forced, or after a whole
  in-game day (about 48 minutes) of the same type forced without a time skip. A new forced type, a load, a time skip
  or a timed transition starts the count again. LARP More Better's fix (after sov87's) lets go after 15 real seconds
  past a mission, 30 past a save, or 120 in free roam.
- A weather that is frozen with no type forced is never let go of here (LARP More Better's lets go of a freeze too).
- A timed hold is cleared only when the title's own test says it is past. One set far in the future stays, and while
  it stays neither a forced weather is let go of nor the season asked for (LARP More Better's also clears a hold
  more than a day ahead).
- While the story flag table or the season sets cannot be read, nothing is done at all, the forced weather included.
- The fix counts in-game minutes with 31-day months, so the day after the last day of a shorter month looks like a
  time skip: the forced weather's count starts again and the chapter's season is asked for again. The log says
  `the date passed a month's end, which is taken for a time skip` when it happens.

## Reading the log

All of these are in `play.log` at the usual level. `date` is the in-game date and time. Weather types are written
`#<number> <name> (kind <kind>, a rain type | not a rain type, its data rains | has no rain)`; a name the list in
`cmac-hle/src/weather/names.rs` does not have is written as its hash.

| Line | When | How to read it |
|---|---|---|
| `weather fix: on for build 1.0.2.1 ...` | Once at start. | The fix is on and its hook is placed. No such line: it is off, or the line before says why it was left out. |
| `rain fix: ready for build 1.0.2.1 ...; rain_fix is on\|off as the run starts` | Once at start, on the retail build. | The weather update is hooked, so `rain_fix` can be switched in F1 while playing. |
| `weather fix: looked ...` | At the first look, and after a load, a time skip or a new chapter (at most one in 30 seconds). | What the fix sees: `season` is the title's active season and cycle, `chapter` the furthest chapter whose story flag is set (`no story flag found` with none, and `flags=0/0` means the table is not there yet), `season_plan` what it will do about the season, `forced` a forced weather type's number (-1 none), `frozen` a script's freeze, `transition_to` and `scripted_from` a timed or scripted transition (-1 none), `hold_until` a timed hold's end (0 none) beside `clock_seconds`, the date in the same unit without the weather's own offsets, `saves` the game saves seen this run, `why` what made the line due. |
| `weather fix: nothing done: <reason>` | Each look (every 3 seconds) that has the reason; written at most once an in-game day for each reason, and never twice in a minute. `looks_since_last_line` counts the looks in between. | The fix considered acting and did not. The reasons: the clock is no date; the story flag table or the season sets are not readable; a timed hold is not past; a forced weather is too young to let go of (`forced_for_minutes`, `saved_while_forced`); a forced weather while a transition or hold runs; a freeze with no type forced; the chapter's season waiting for a forced, frozen or held weather; a script changed the season; the title did not take the season asked for. |
| `weather fix: cleared an expired weather hold` / `let go of a weather lock a script left behind` / `season set to <season>, as the story stands` | When it acts. | As before. |
| `weather watch: the title's weather changed` | When the two types the title blends change (at most one line in 20 seconds; `changes_since_last_line` counts the rest). Written while either fix is on and the shared hook is placed (not where the weather fix had to place its own). | `weather` is the type the title is in and the one it goes to, `rain_type` whether a rain type has any weight in it, `from` whether it comes from the title's schedule, a forced type or an override, `was` the line before. |
| `weather watch: an in-game day ended` | When the in-game date changes (with the weather fix off: every 48 real minutes). | `looks` is the number of 3-second looks in the day, `rain_type_looks` how many had a rain type in the weather, `rain_driven_looks` how many the rain fix drove rain in, `mission_or_cutscene_looks` how many a mission or cutscene owned. `rain_type_looks=0` for days on end: the title's schedule has no rain, and no fix here changes that. |
| `rain fix: driving falling rain` / `rain fix: released` | When the rain fix starts and stops driving rain. | `prev` and `next` are the numbers of the two types blended, `intensity` the rain's strength (the types' rain amounts by their weights in the blend, at most 1). |
| `rain fix: no rain driven: <reason>` | A look that finds a rain type in the weather and no rain driven; at most once an in-game day for each reason. | Why: a mission or an activity owns the weather (the title's mission flag); a cutscene's atmosphere preset is on; the type table or a record is unreadable; the base rain types have no rain in their data; the title's rain override is already set by someone else (`rain_override`); a write was lost to the title; or the rain fix is off and the type's own data has no rain. |

The watch reads what the rain fix reads, through the same checks, every three seconds, and writes nothing to the
title. With the rain fix off and the weather fix on it is the only reader of the weather type table.

## The rain fix (`rain_fix`)

A cycle type of a rain kind (showers, drizzle, storms) can carry data with no rain in it, so the sky turns and
nothing falls. `rain_fix` (F1 → Picture → *Restore rain*, or the launcher's Settings → Game; **on by default since
2026-12-22**, switchable while playing) lends such a type the data and the sky of the base rain type of its kind for
as long as it is in the weather, and sets the title's rain override to the blend's rain amount. It stands back while
the title's mission flag is set or a cutscene's atmosphere preset is on, and when the rain override is already set by
the title or a mod. It is vodka's rain fix as of its commit `2c10381`, with vodka's default (on since its `6cbc42c`,
as LARP More Better has it): only a chosen Off, which the settings file keeps as `rain_fix = off`, turns it off, and
a file that already says so stays off.

## When the rain is on but no drops fall

The rain fix sets the weather's rain amount. The drops themselves are particles that compute programs move and count
on the card, and that is the graphics layer's part (2026-12-22):

- The count of live drops is four bytes, shorter than what the programs read, so the layer copies it on the card with
  zeros after it. That copy now waits for the program that wrote the count (`cmac-gpu` `barriers.rs`,
  `card_copy_before`). Without the wait it could read zero, and no drop was moved or drawn.
- Where a program reads or writes raw what the title describes as a buffer of a format (a counter as
  `RWBuffer<uint>`), it is given a raw view of the same bytes (`descriptor/host.rs`, `raw_twin`). `play.log` says
  `promoted bindings: typed buffer views a stage takes raw` when that happens.

Both are from vodka 0.7.4 (`17b0a51`) as LARP More Better v0.8.1 has them. Neither has a switch.

## Varied weather (`varied_weather`)

More kinds of weather, more often. **On by default, at high** (since 2026-12-22). F1 → Picture → *Varied weather*, the launcher's Settings → Game,
or `CMAC_VARIED_WEATHER`; read once at start. The value is how much it varies: low, medium, high (the usual one) or
extreme; `off` turns it off.

It is LARP More Better v0.8.1's `LARP_WEATHER=varied` (commit `82a3657`, from Beer 0.13.0 by Foxhound), ported on
2026-12-22 with its logic, times and defaults as they are. The weather comes in spells of 4 to 48 in-game hours. Fair
spells, 40% of the time, are the title's own weather for the chapter reached; the others are clouds to storms and
now and then a hurricane. Story missions keep their own weather.

A weather picked in a mod menu stays (ours, 2026-12-22). In a run where a mod was started, varied weather stands aside
as soon as another weather than its own is held in free roam, and goes on when that hold is let go of; a pick that
holds nothing is left alone until varied weather would have changed the weather anyway. `play.log` says `weather:
spells paused: a weather picked with a mod stays while it holds`. What it cannot tell: a pick of the very weather it
holds itself.

It forces the weather through the title's own script commands, which is what the weather fix lets go of. So the two
never run together: with both on, varied weather runs and the weather fix is left out. The rain fix runs with either.

With it off nothing of it runs: the title's code is not looked through, nothing is hooked and no byte of the title is
changed (a test holds this: `off_looks_at_nothing_and_places_nothing`). With it on, it runs on the retail build
1.0.2.1 alone, told by the same BLAKE3 as the two fixes; on any other build `play.log` says `weather: varied weather
left off: not for this game build (1.0.2.1 only), nothing looked for and nothing placed` (the reference looks through
any build; this is stricter here on purpose).

On the retail build it binds nineteen script commands by their ids, which it finds in the running title's code, and
uses eight places of the title's weather code, each compared byte for byte first. A command is taken only where a
function begins with the commands' own first instructions and its id, a 64-bit number, stands in the function's cold
block; an id found in two functions is bound to neither. What does not match is left alone with what needs it. Its one
hook (on `PLAYER_PED_ID`, about 30 looks a second) goes in only where that function begins in one of three known ways
and everything it needs was found; else nothing is placed and the log says why. A fault in a call is caught and
logged; after 20 it stops itself. `play.log` says `weather: varied weather on, strength ...`, or why it was left off.

## What it touches

- One hook at the entry of the title's weather update. Before it is placed, 23 instructions of the title that use
  the addresses involved, and the first bytes of the four functions hooked or called, are compared with build
  1.0.2.1's. One difference places nothing.
- No file is written and no save is edited. The season and the released lock are set through the title's own
  functions, so a save made afterwards holds them as it holds any season the title sets itself. Turning the fix off
  does not take a season back.
- The title's tables behind pointers are copied before they are looked at, with their sizes capped; a table that is
  not as expected leaves the weather alone.

Lines in `play.log` when it acts: `weather fix: cleared an expired weather hold`, `weather fix: let go of a weather
lock a script left behind`, `weather fix: season set to <season>, as the story stands`. Since 2026-12-22 it also
says what it sees and why it does nothing when it does nothing: see "Reading the log" above.

## Credits

- lowbit's weather analysis (GPL-3.0): the analysis of the three
  faults, and the logic for the expired hold, the locks left behind and when a season is asked for, ported from it.
- The community "Weather fix" 3.3 by ZiZc3, TaPiOn- and idarius: the story flags and
  the season each stands for.
- [sov87/larp-weather-fix](https://github.com/sov87/larp-weather-fix) (GPL-3.0-or-later): the forward-only season
  and the release through the title's own function follow it.
- Ports to this build: boludoz (PR 4458, from lowbit's), FIocker (PR 3744: the hook, the address checks, the season
  through the title's own function), maxdoorman (PR 3715, from sov87's).
- The rain fix: vodka's `apps/larp/src/rain.rs` (GPL-3.0-or-later; upstream work #2326 and #1652, based on Larp
  Universal Rain Fix, MIT).
- The weather type names in the log: LARP More Better v0.8.1 (commit `82a3657`, GPL-3.0-or-later), which ported
  the list from Beer 0.13.0 by Foxhound.
