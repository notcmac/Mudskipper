# The native path

`CMAC_NATIVE=1`, the launcher's engine **CMAC Windows (Native)**. Begun 2026-12-28.

## What it is

The title draws for a console's graphics unit: it fills descriptor tables in the console's
format, writes a console command list and asks a console driver for pipelines. CMAC takes those
calls and makes a PC's of them, on its list threads.

The native path removes the detour, part by part. Where the title is about to do something only a
console needs, CMAC does the job itself, once, in the form this card wants. It is the same program,
with the same shaders, caches, settings, menus and saves; a part that does not exist yet runs as it
always did. So the game is playable at every step, and every part can be measured alone.

It is not a second engine, and no other port's renderer is in it.

## Rules for a part

1. A switch of its own, `CMAC_NATIVE_<PART>`, asked first. Unset, it follows `CMAC_NATIVE`.
2. It is off without either switch, and then nothing of it runs.
3. Where the title's own work can be compared with ours, the switch also takes `check`: the title
   does the work, ours is compared with it, and the log says how many differ. A part is switched on
   by `CMAC_NATIVE` only after a drive with no difference.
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
| Tables | `CMAC_NATIVE_TABLES` | The title's two functions that fill a descriptor table, and reading the table back afterwards: one walk over the title's bindings writes the records and tells the list thread what they are. Constants that lie in the title's graphics heap are told by their place, so no list looks them up or copies them. | written, not measured |
| Finds | `CMAC_NATIVE_FINDS` | Asking the shared table which copy a buffer's address means. One count of changes stood for all addresses, so any buffer made or let go made every list forget what it knew and set its vertex and index buffers again. Changes are counted by where they are, 2 MiB at a time; lists and threads keep an answer until its own address changes. | written, not measured |
| Binds | `CMAC_NATIVE_BINDS` | Asking a program at every draw what it is and going through its list of user data entry by entry. Both are laid out once when the pipeline is made, eight bytes an entry, constants that follow one another together. | written, not measured |
| Repeats | `CMAC_NATIVE_REPEATS` | Telling, looking up and building a table that says record for record what the last one at that root parameter said. The thread that fills it compares the two and writes down that the parameter keeps what it has. | written, not measured |

## Next

- **Records.** Where every line of a table was told, the 32-byte records need not be written at
  all. Who still reads them has to be known first.
- **Views from the told lines.** Constant and buffer views bound as root views read the record
  again and look the buffer up; the told line holds both answers.
- **State.** The title's own flush compares its state with what the console list has and calls the
  driver for each difference; CMAC's calls record it, and the list thread compares again.
- **Draws.** The title's draw function reaches the host list directly.
