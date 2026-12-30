# If something goes wrong

| Problem | What to do |
|---|---|
| The launcher says it isn't ready to play | Open **Ready Check**: it says what's missing and offers a fix where there is one. |
| Windows Defender blocks or deletes Mudskipper | A false alarm: the files are not signed and carry other programs inside them. Restore it and add the install folder to Defender's exclusions, or [build it yourself](building.md). |
| Stutters | Let the launcher prepare the shaders before playing (**Prep and play**). After a new graphics driver, or an update that changes the shaders, this runs again. Check that the page file is a fixed size (**Ready Check**). |
| The game won't start or crashes | The launcher says the likely cause when the game closes. If that does not help, reset the settings (**Settings**, **Reset all**) and try again. |
| "Device Removed" on NVIDIA | Open **Ready Check**: it raises the driver's shader heap for you. Windows asks for administrator rights; say Yes. |
| Low frame rate | Pick a faster upscaler setting (DLSS or FSR Balanced) or lower ray tracing. Your card's settings are in [best settings by card](best-settings-by-card.md). |
| It got slower after you raised Texture detail | Put it back to **Default**. +1 and +2 need more video memory. |
| A key does nothing, or does the wrong thing | Look at **Info** in the launcher: every key of ours is there, and a click changes it. The game's own are on [the engine's page on controls](../nvidia/cmac/docs/controls-and-input.md). |
| It slows down after hours of play | Restart the game. The engine's memory grows in very long sessions. We've worked on it, but haven't proven it's better. |
| An update made it worse | **Settings**, **Launcher**, **Earlier version** puts an older one back. It leaves the saves alone and copies the launcher's settings files first. Going back from 3.0.0 to 2.2.4 has not been tested, so keep a copy of your saves. |

To report a bug, press `F4` in the game when it happens. Then press **Report a problem** on the left of the launcher's Home page: it puts a zip on your Desktop. Attach it to a [new issue](https://github.com/notcmac/Mudskipper/issues/new/choose). For quick help, ask on [Discord](https://discord.com/invite/UjhwgXUuue).

More on single crashes and error codes is in [the engine's troubleshooting page](../nvidia/cmac/docs/troubleshooting-and-crashes.md).
