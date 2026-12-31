# The launcher, page by page

- **First setup** takes a new player through nine short steps: language, game, this PC, components, picture, controller, extras (a desktop shortcut, Steam, the colours), shaders, ready. You can run it again from **Settings > Launcher**.
- **Play** is the first page: one **PLAY** in the middle, under the fish. On the left, on this page only: **Console**, **Report a problem**, Discord, GitHub and **Info**. At the bottom right: the extras you own, your achievements and your last session. It looks for updates too. On a GeForce RTX card you also choose how the core engine runs, under **Engine**: **CMAC Native**, the default, or **CMAC**, the standard way ([more below](#the-engine)).
- **Play settings** open from the arrow inside the PLAY button. **Prep and play** builds the shaders first and then starts the game, with one progress bar. **Play now** starts at once and may stutter while shaders build. **Play without mods** leaves them out this once. **Mods** opens the Mods page, to choose what loads.
- **Ready Check** looks over your PC for the usual causes of crashes and low frame rates (driver, page file, shader cache, Windows settings). It explains what it found, offers a fix where there is one and changes nothing until you say so. **Undo** puts the Windows settings it changed back as they were. Two fixes have no Undo: NVIDIA's shader heap, and restoring Mudskipper's own shader files.
- **Settings** by topic, each explained beside the list, with search and a meter for how much video memory the game gets. **Quick setup** has the five presets and the main settings, **Show all settings** the rest, and **My profiles** keeps settings of your own: save, copy, rename, delete. You see the settings your card uses.
- **Benchmark** flies a fixed route by itself with your settings, and with others beside them if you like, and compares the results. The flight uses [VIrage](https://github.com/VIrage-bench/VIrage), a 6.4 MB download, fetched when you ask for it. A flight turns frame generation off, so only the game's own frames are counted. For testing, `MUD_BENCH_KEEP_FG=1` in Extra settings keeps it on, and the result is then labelled "Shown with frame generation", because it counts every frame shown.
- **Achievements**: what you have, what is left and how far along you are.
- **Saves** are backed up before you play whenever they have changed (the newest 10 backups are kept). Import a save, put a backup back or start fresh in a few clicks.
- **Mods**: turn VISE, its plugins and scripts on or off. `.dll` and `.asi` mods in a `mods` folder load with the game. Install a mod from a folder, a file or its ZIP after a look at what is in it, then switch or remove it as a whole; the files of a removed ZIP mod are kept, not deleted. An older VISE is updated in a click, and put back in another. (`MUD_MOD_INSTALLER=0` turns the ZIP installer and the VISE update off.) Mods run code when you play, so only add ones you trust.
- **Marketplace**: add the address of a website or a GitHub page with mods, and install, update and remove its mods from one list. Some sites give files only to a browser: then the mod's page opens, and the launcher takes the file from your Downloads folder.
- **Info**, on the left of the Play page: what's new, who made it, and every key of ours. Click a key or a controller combination there to change it ([Keys](keys.md)).
- **Console**, on the left of the Play page: the game's live output.
- **Report a problem**, on the left of the Play page, makes a zip of the logs, your settings and what your PC has, with your Windows user and computer names taken out. It goes on your Desktop, and to our Discord when you press **Send**. Nothing is sent before that.
- **Updates** are checked against the release's checksums before they are installed, and nothing downloads until you say yes. **Settings > Launcher > Earlier version** goes back to an older one: it leaves the saves alone and first copies the launcher's settings files beside themselves, because an older launcher drops settings it doesn't know. Going back from 3.0.0 to 2.2.4 has not been tested, so keep a copy of your saves.
- **Twenty themes**, from Mangrove to Cyberpunk, in a drop-down list under **Settings > Launcher**. Move over a name and the launcher tries it on; click to keep it. The fish wears the theme's colours, and so do F1, F3 and F5 in the game. You can also pick an accent colour of your own.
- **Nine languages**, and a window that remembers its size and place.

## Texture detail

**Texture detail** (in Settings and in F1) goes from −2 to +2, with **Default** in the middle. −1 and −2 load coarser textures and need less video memory. +1 and +2 load the finer ones further away and need more of it. When the card is nearly full, the plus steps hold back by themselves and return when there's room again. They're for cards with memory to spare.

## Your files

Running the setup again updates or repairs your install. Your saves, settings and logs live in `%LOCALAPPDATA%\mudskipper`.

A release holds three files:

- `Mudskipper-3.0.0-Setup.exe` (with that release's number): the setup. This is the one you want.
- `mudskipper.exe`: the bare program, which runs without the setup. The launcher updates itself with it.
- `SHA256SUMS.txt`: the checksums the launcher checks an update against.

## The F1 menu

Press **F1** in the game. The menu pulls out from the side, with the frame rate at the top; `/` searches it. Each row tells you what it does and when a change takes effect. The pages are the same on every card (only settings that belong to one card maker, such as DLSS, differ):

- **Display**: window mode, output resolution, frame cap, VSync, gamma, ultrawide, the menu's text size. The achievements open from here too, with filters, sorting and your progress.
- **Upscaling**: the upscaler, its mode, frame generation, and Reflex or Anti-Lag 2. On a Radeon the frame generator is Mudskipper's own (the row calls it **Default**), or Mud-Vision if you choose it: made by our AMD developer, and still experimental.
- **Graphics**: the graphics preset, the game's own detail settings and how far it draws.
- **Ray tracing**: its level, and on GeForce RTX Ray Reconstruction and Beer RR.
- **Camera & effects**: first person, field of view for third and first person, on foot and in a vehicle; motion blur, vignette, film grain and lens flares; weather, with a rain fix and a weather fix.
- **HUD and stats**: where the game's HUD stands, and the performance panels.
- **Controls**: mouse, keyboard, sticks, and controller and PlayStation options.
- **Advanced**: export and import of the settings, memory budgets and engine options.
- **Experimental**: what has not been tested enough. The name is meant.

## Extra settings

Engine switches go in the text box **Extra settings** under **Settings > Advanced**, as `NAME=value`, separated by `; ` (for example `MUD_SKIP_INTRO=1`). The engine's switches are explained in [environment-variables.md](../nvidia/cmac/docs/environment-variables.md).

## The engine

Every card plays on one core engine, the CMAC Engine. On top of it, GeForce RTX cards have two options, CMAC Native and CMAC, and Radeon cards run it as CMAC with Mud's Radeon work in it. (Until 2.1, AMD cards played Mudskipper's own AMD engine; it was retired once the CMAC Engine played on Radeon cards too. Saves from it are offered for import on the Saves page.)

The CMAC Engine starts from LarpCity's open-source engine and brings together the best work of the open-source projects for this title, each credited in [CREDITS.md](../CREDITS.md) down to the change ([where the code came from](where-the-code-came-from.md)). On top sits our own work:

- **DLSS, DLSS frame generation and Reflex** on RTX cards, NVIDIA's own, packed in; **FSR** on Radeon cards, with AMD's own FidelityFX files packed in.
- **Faster shaders.** The game's GPU programs are translated with a tuned translator, and the heaviest passes run in hand-optimised forms.
- **Less building while you play.** Pipelines, including the shadow ones, are prepared before you enter the world.
- **The speed pack**, on by default: faster shader maths, tighter texture memory, fewer copies, smarter submission to the card.
- **Memory work for every card size**, from 8 GB to 32 GB. The smaller sizes were tried by making a bigger card act small, not on every real card.

**CMAC Native** (GeForce RTX) is an option on top of the core engine, not a separate one: the same engine with some of the game's drawing done in a way of its own, which takes work off the processor. It is the default on RTX cards. Don't expect more fps from it: in our flights the average was about the same as CMAC's. Where the processor is the limit, the slow frames were slightly shorter. If something looks wrong, go back to CMAC: menus, settings and saves are the same. How it works is in [native-path.md](../nvidia/cmac/docs/native-path.md).
