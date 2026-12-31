# The native path

`CMAC_NATIVE=1`, the launcher's option **CMAC Native**. Begun 2026-12-28.

## What it is

The title draws for a console's graphics unit: it fills descriptor tables in the console's
format, writes a console command list and asks a console driver for pipelines. CMAC takes those
calls and makes a PC's of them, on its list threads.

The native path removes the detour, part by part. Where the title is about to do something only a
console needs, CMAC does the job itself, once, in the form this card wants. It is the same program,
with the same shaders, caches, settings, menus and saves; a part that does not exist yet runs as it
always did. So the game is playable at every step, and every part can be measured alone.

It is an option on top of the one core engine, not a second engine, and no other port's renderer is in it.

## Rules for a part

1. A switch of its own, `CMAC_NATIVE_<PART>`, asked first. Unset, it follows `CMAC_NATIVE`.
2. It is off without either switch, and then nothing of it runs.
3. Where the title's own work can be compared with ours, the switch also takes `check`: the title
   does the work, ours is compared with it, and the log says how many differ. What is compared is
   what the card is given in the end, not what the part itself looked at to decide. A part is
   switched on by `CMAC_NATIVE` only after a drive with no difference, and after the game itself was
   looked at with it: started from a save, with a player's settings, beside the same without it.
4. A way in `CMAC_TURNS`, so that both ways are measured in one drive.
5. The title's state is left as its own function leaves it: whatever still reads it finds it.
6. Places in the title are read from the title and kept in `cmac-game/src/hooks.rs`, by build. A
   build they are not known for runs without the part.
7. Fps are written down here with the drive they were measured in, also when there are none.

## Where the time goes

With four cores, in the city, of the time threads run: the title's own code about 46 %, spread over
thousands of functions; CMAC about 35 % (its list threads 20 %, its calls on the title's threads
11 %); the driver about 7 %. No engine can take away the first. What the native path is for is the
second. (Measured 2026-12-26 on a Ryzen 7 9800X3D held to four cores.)

## Parts

| Part | Switch | What it replaces | State |
|---|---|---|---|
| Tables | `CMAC_NATIVE_TABLES` | The title's two functions that fill a descriptor table, and reading the table back afterwards: one walk over the title's bindings writes the records and tells the list thread what they are. Constants that lie in the title's graphics heap are told by their place, so no list looks them up or copies them. | right, no fps alone |
| Finds | `CMAC_NATIVE_FINDS` | Asking the shared table which copy a buffer's address means. One count of changes stood for all addresses, so any buffer made or let go made every list forget what it knew and set its vertex and index buffers again. Changes are counted by where they are, 2 MiB at a time; lists and threads keep an answer until its own address changes. | right, no fps alone |
| Binds | `CMAC_NATIVE_BINDS` | Asking a program at every draw what it is and going through its list of user data entry by entry. Both are laid out once when the pipeline is made, eight bytes an entry, constants that follow one another together. | right, no fps alone |
| Direct | `CMAC_NATIVE_DIRECT` | Making a list for a stage that reads none. Such a stage has a root argument for each of its views; each still had every entry of its tables worked out, written to memory for the card, and its views read back out of that. The bind takes each view it has an argument for, looks at the line told of it, and has the argument. | right, no fps alone; reaches 3 in 100 of the binds: 89 in 100 have a table that is kept from frame to frame beside the others |
| Keep | `CMAC_NATIVE_KEEP` | Working a stage out again that the same list bound a moment before. The list remembers what each entry the stage reads said then and what came of it; a bind compares sixteen bytes an entry and works out those that say something else. The stage's lists hold the entries it reads and no others, and are written again only when a word of them changed. Tables kept from frame to frame are known by their address and the count of writes into them. | the first with fps: 1 to 2 in some places, none where the card is the limit |

### Taken out

**Repeats** (`CMAC_NATIVE_REPEATS`), on the day it was written. A table that said record for record
what the last one at that root parameter said was not told to the list thread: the parameter kept
what it had. The picture was wrong for it. In the game, started from a save, walls and people were
nearly black, the light flickered and the phone's screen went dark; each other part alone, and all of
them without this one, draw it right (looked at on 2026-12-28, one place by day).

The likely reason, not proven: equal records do not mean equal contents. A record says where
constants lie, and the card may have written them since the table before was bound; a table told
anew has them copied anew at that point of the list, one that is kept has the older copy. The part's
`check` could not see it, because it compared the same records again, 1.46 million tables without a
difference. It gave no fps by itself, so it was removed and not mended.

### Measured

All five parts together against none, by turns within one flight
(`CMAC_NATIVE=1;CMAC_TURNS=titlesfill+findsanew+bindsasked+listsmade+boundanew`), 2026-12-28, two
flights each, RTX 5070 Ti, Ryzen 7 9800X3D, 1080p, frame generation off:

| Place | Less a frame, ms | Of | Fps |
|---|---|---|---|
| Avenue, all cores | 0.41 and 0.42 | 16.4 and 16.5 | 60.8 to 62.4 |
| South, all cores | 0.25 and 0.47 | 16.6 and 17.2 | 59.1 to 60.4 |
| West, all cores | 0.12 and -0.04 | 16.5 and 16.4 | none |
| Street, all cores | -0.04 and -0.07 | 13.4 and 14.9 | none |
| South, four cores | 1.04 and 0.96 | 27.0 and 25.8 | 37.9 to 39.3 |

(Give or take 0.07 to 0.21 in each with all cores, 0.25 to 0.28 with four.) A draw takes 3,800 to
4,700 processor cycles less to translate in all of them, 9 to 18 in 100. With four cores the slowest
tenth of the frames gains 2.5 to 2.8 ms.

The picture, the same day: the same three routes flown with all parts and with none (street and
beach road by day, fog at night), 53 pictures of each at the same seconds, are as bright and have as
many nearly black parts as each other; the engine with Repeats in it, flown beside them on the
street, had up to 15 in 100 nearly black where the others had 0.1. The game started from a save
(one place by day, the phone, the mod menu) looks as it does without the parts. One end of the
program inside the driver (`nvwgf2umx.dll`, 0xC0000409) was seen in one of three runs with `check`
on and not again; its cause is not known. (2026-12-30: it was seen once more, with no check on. Both
times the driver stopped itself inside `SetPipelineState`, at an object of its own that was already
gone; the same end was seen on 2026-12-18, before there was a native path, so these parts are not
needed for it. With `CMAC_DRIVER_ABORT=1`, off unless set, such an end leaves a report and a dump.)

(What follows was measured with Repeats in, and is older.)

2026-12-28, RTX 5070 Ti, Ryzen 7 9800X3D, 1080p, frame generation off, parts 1 to 4 off / on / on /
off, one flight each:

| Place | Off | On | On | Off |
|---|---|---|---|---|
| South, four cores | 36.95 | 37.52 | 37.27 | 37.75 |
| Street, all cores | 72.12 | 69.77 | 72.74 | 76.29 |

No gain: the differences are what two equal flights differ by. With `check`, nothing differed:
33.5 million binds, 33.5 million tables (228 million entries), 19 million finds, 1.46 million
repeats.

Why, from the counts of a busy scene (a frame, 2026-12-26): 17,172 tables filled, 18,458 stages
bound, 12,011 of them the same stage as at the bind before, and not one of those with every root
argument as it was. Each stage is sent its block of words again (18,141 sent, 129 left out),
because the place of each table's list is one of them and moves with every table; 18,799 tables and
35,348 root views are sent, nearly as many are looked up and found sent already. What costs is the
number of steps a stage takes, not one of them.

What it could give: with four cores 35 in 100 of all running time is CMAC's own work on the title's
draws (the list threads 25, writing calls down 7, the functions of the title that could be left out
3.5; sampled 2026-12-26). The title's own code is flat: no function of it has more than 0.6.

What a table changes (the street, 2026-12-28, 33.5 million tables told): 4 in 100 nothing, 31 one
entry, most often constants, 11 two or three, 13 more, 38 have another layout than the last table at
that parameter. Of 36.1 million stages bound 35 in 100 are the first after a change of root
signature; the words of 7 in 100 were sent for the place of a list no code reads.

Parts 1 to 5, the same day and settings, South with four cores, off / on / on / off: 36.20, 37.56,
36.49, 37.10. No gain again. Part 5 was expected to reach half the binds and reaches 3 in 100
(1.1 of 34.6 million): of the others 19.5 million do read a list, 10.7 million read one as
constants, and the rest have a view that is written to or made on the spot.

Parts 1 to 6, the same day and settings, two rounds of off / on / on / off:

| Place | Off | On | On | Off | Difference |
|---|---|---|---|---|---|
| South, four cores, round 1 | 36.58 | 38.70 | 38.33 | 37.15 | +1.6 |
| South, four cores, round 2 | 36.25 | 38.33 | 37.86 | 35.79 | +2.1 |
| Street, all cores, round 1 | 71.65 | 73.79 | 71.00 | 71.65 | +0.7, noise |
| Street, all cores, round 2 | 71.00 | 71.18 | 71.48 | 71.12 | +0.3, noise |

The first gain. All six parts of that day together against none, by turns within one flight (the
`CMAC_TURNS` ways of the parts joined with `+`, then with `tablestold` for Repeats), which shows far
smaller differences than two flights do:

| Place | Less a frame, ms | Of | Flights | Fps |
|---|---|---|---|---|
| Avenue, all cores | 0.52 and 0.50 | 16.6 | 2 | 60.4 to 62.3 |
| South, all cores | 0.40 and 0.50 | 17.3 | 2 | 57.7 to 59.2 |
| West, all cores | 0.18 and 0.01 | 16.8 | 2 | none |
| Street, all cores | 0.00 | 13.9 | 1 | none |
| South, four cores | 0.98 | 27.1 | 1 | 36.9 to 38.3 |

(Give or take 0.10 to 0.20 in each.) A draw takes 4,100 to 4,800 processor cycles less to translate
in all of them, 10 to 18 in 100. On the street the card is busy 13 of 14 ms, so work taken off the
processor does not show. By itself, on South with all cores, part 6 gives 0.41 ms and each of the
others less than its flight can tell from nothing. One flight on the street said 0.37 ms (give or
take 0.09) for part 6 and three others said nothing: the range printed is that of one flight, so a
small gain has to be seen in two.

At first the street had more frames above 20 ms with the parts on, 17 of 3,200 against 10. What a
list remembers was then kept in each of 128 draw states and more; since it goes from list to list
(`draw/keep.rs`, `Memos`) it is 12 against 10, which is what equal flights differ by.

## Next

- **Records.** Where every line of a table was told, the 32-byte records need not be written at
  all. Who still reads them has to be known first.
- **Changes.** Where a table differs from the last one in one entry, only the arguments that entry
  has need finding again.
- **State.** The title's own flush compares its state with what the console list has and calls the
  driver for each difference; CMAC's calls record it, and the list thread compares again.
- **Draws.** The title's draw function reaches the host list directly.
