# If something goes wrong

Asking before you install? See [Will it work with...](#will-it-work-with) further down.

| Problem | What to do |
|---|---|
| The launcher says it isn't ready to play | Open **Ready Check**: it says what's missing and offers a fix where there is one. |
| Windows Defender blocks or deletes Mudskipper | A false alarm: the files are not signed and carry other programs inside them. Restore it and add the install folder to Defender's exclusions, or [build it yourself](building.md). |
| Stutters | Let the launcher prepare the shaders before playing (**Prep and play**). After a new graphics driver, or an update that changes the shaders, this runs again. Check that the page file is a fixed size (**Ready Check**). |
| The game won't start or crashes | The launcher says the likely cause when the game closes. If that does not help, reset the settings (**Settings**, **Reset all**) and try again. |
| "Device Removed" on NVIDIA | Open **Ready Check**: it raises the driver's shader heap for you. Windows asks for administrator rights; say Yes. |
| Low frame rate | Pick a faster upscaler setting (DLSS or FSR Balanced) or lower ray tracing. Your card's settings are in [best settings by card](best-settings-by-card.md). |
| It got slower after you raised Texture detail | Put it back to **Default**. +1 and +2 need more video memory. |
| A key does nothing, or does the wrong thing | Look at **Info**, on the launcher's **Play** page: every key of ours is there, and a click changes it. The game's own are on [the engine's page on controls](../nvidia/cmac/docs/controls-and-input.md). |
| It slows down after hours of play | Restart the game. The engine's memory grows in very long sessions. We've worked on it, but haven't proven it's better. |
| An update made it worse | **Settings**, **Launcher**, **Earlier version** puts an older one back. It leaves the saves alone and copies the launcher's settings files first. Going back from 3.0.0 to 2.2.4 has not been tested, so keep a copy of your saves. |

To report a bug, press `F4` in the game when it happens. Then press **Report a problem** on the launcher's **Play** page: it puts a zip on your Desktop and sends it to our Discord when you press **Send**. You can attach the zip to a [new issue](https://github.com/notcmac/Mudskipper/issues/new/choose) too. For quick help, ask on [Discord](https://discord.com/invite/UjhwgXUuue).

## Will it work with...

- **Which version of the game?** 1.0.2.1, that's the one Mudskipper is made for. Another one may start, but it isn't tested, and first person, ultrawide and a few other things won't be there. The first setup shows which one you have.
- **GeForce GTX?** No. Nor any other card without ray tracing, such as a Radeon before the RX 6000.
- **Intel Arc?** Not supported.
- **Linux or the Steam Deck?** Not tested. It's made for Windows 10 and 11.
- **Online play?** No. The engine tells the game it's on a console without a network.
- **Saves from a console?** We have no way to get them off a console. The **Saves** page brings in saves from other ports and from a backup.
- **How much disk space?** Ready Check wants 20 GB free where the shaders are kept (`%LOCALAPPDATA%`, usually drive C). The page file comes on top: 32 GB, or 40 with 16 GB of memory. The game's own files not counted.

## Getting rid of it

Windows **Settings**, **Apps**, **Mudskipper**, **Uninstall**. That removes the launcher and asks whether the caches and logs should go too. **Yes** also removes the prepared shaders, so the next first start takes long again.

Your saves, backups, mods and settings always stay in `%LOCALAPPDATA%\mudskipper`. Want those gone as well? Copy your saves somewhere first, then delete that folder. Your copy of the game isn't touched.

What **Ready Check** changed in Windows stays changed. Press **Undo** there before you uninstall if you want it back. The driver's shader heap has no Undo.
