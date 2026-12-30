# Questions about the engine

Questions about playing are answered in the [README](../../../README.md) and in [If something goes wrong](../../../docs/help.md). These are about `cmac.exe` itself.

### Where are the cache and data folders, and can I move them?

Started by the launcher, everything is under `%LOCALAPPDATA%\mudskipper\cmac`: saves and settings in `data`, what can be made again in the cache folders. A `cmac.exe` started by hand uses `%LOCALAPPDATA%\cmac\cache` and `%LOCALAPPDATA%\cmac\data`.

To move them for a run by hand, set `CMAC_CACHE_DIR` and `CMAC_DATA_DIR`. The compiled pipelines can be moved alone with `CMAC_PIPELINE_CACHE_DIR`, or `pipeline_cache_dir` in the title's `settings.ini`. `cmac.exe config` prints the folders in use. They must be outside the source tree, which refuses game-derived output.

The cache can be deleted and is made again, which takes a while. `data` holds your saves: keep it.

### Where did the source code come from, and what if I don't trust a finished exe?

- The original `src.zip` (`commit 1c2a608`, `GPL-3.0-or-later`) was published by CNF in Fluxer announcements.
- The [`stock-original`](https://github.com/larpcity/larp/tree/stock-original) branch is the exact, unmodified source archive.
- If you would rather not run an exe from the internet, [build it yourself](../../../docs/building.md).

All credits are in [CREDITS.md](../../../CREDITS.md).
