// The BLAKE3 digests of the stock VISE files (VISE 1.2.0 since 2026-12-28,
// MIT), shared by `vise.rs`, `build.rs` and the launcher's Mods page. They
// only tell the version we tested from another one, which is said and used all
// the same (2026-12-23; before, it was refused). Included with `include!`.
//
// For a newer VISE: its files go to the `VISE` folder, the test
// `the_pins_of_a_folder` prints its digests, the ones here now go to
// `VISE_BEFORE`, and `VISE_LIB` gets the names in its `scripts\lib`.

/// `vise_core.dll`, the runtime both engines bootstrap.
const VISE_CORE: (&str, &str) = ("vise_core.dll", "adf22e6453946876e403a64b0e47b5642c75e93da79ef6fcf7b463d20780cfd0");

/// The two stock plugins, by their name in `plugins`. Either may be removed.
const VISE_PLUGINS: [(&str, &str); 2] = [
    ("vise-menu.asi", "a37ffc0bac47a98a04d321918c0c051f9571a4621612052a40e0b90369d103f1"),
    ("vise-luau.asi", "0811d09bcfa4217f83301d91bb73067998451845257f94fb70f478f9329a057f"),
];

/// The version the launchers before 2.2.5-rc.9 put in place (VISE c7dbaae, 0.7.1): where it still
/// is, untouched, this one takes its place by itself.
// (Only the Mods page reads it; the other files that include this one do not.)
#[allow(dead_code)]
const VISE_BEFORE: [(&str, &str); 3] = [
    ("vise_core.dll", "176dfc1a83465fd200f66cf38174c0233c5440fe22cd58dcdbf7c3ab9ae20211"),
    ("vise-menu.asi", "5f2576e14cd2fb31907ffabc138b7c15aa890ed12c48eee50f46ce6172434bad"),
    ("vise-luau.asi", "bfbe2d23570bff86f82adebad0fa17ae5f077ac8326dfef329d6f0f7303d97a3"),
];

/// VISE's own script library, `scripts\lib` (2026-12-28): what a mod's script gets by
/// `require("ui_kit")` and the like. Without it such a mod stops at its first line.
// (`vise.rs`, which the engine includes, does not read it.)
#[allow(dead_code)]
const VISE_LIB: [&str; 50] = [
    "anim_graph.luau",
    "anim_visualizer.luau",
    "audio.luau",
    "body_prop.luau",
    "body_rig.luau",
    "debug_draw.luau",
    "debug_inspect.luau",
    "door_helpers.luau",
    "entity_meta.luau",
    "game_ui.luau",
    "game_ui_icons.luau",
    "game_ui_native.luau",
    "game_ui_sprites.luau",
    "game_ui_styles.luau",
    "list_menu_helpers.luau",
    "math_helpers.luau",
    "menu_bridge.luau",
    "mission_flow.luau",
    "npc_director.luau",
    "phone_app.luau",
    "phone_comms.luau",
    "pose_helpers.luau",
    "prompt_helpers.luau",
    "prompt_hub.luau",
    "shop.luau",
    "social_feed.luau",
    "spawn_hooks.luau",
    "ui_kit.luau",
    "ui_kit_alert.luau",
    "ui_kit_atlas.png",
    "ui_kit_cards.luau",
    "ui_kit_draw.luau",
    "ui_kit_extras.luau",
    "ui_kit_font.luau",
    "ui_kit_game.luau",
    "ui_kit_input.luau",
    "ui_kit_look.luau",
    "ui_kit_page.luau",
    "ui_kit_parts.luau",
    "ui_kit_pause.luau",
    "ui_kit_pieces.luau",
    "ui_kit_world.luau",
    "vehicle_helpers.luau",
    "vise_helpers.luau",
    "vise_test.luau",
    "wardrobe_shop.luau",
    "weapon_helpers.luau",
    "world_helpers.luau",
    "world_nav.luau",
    "xml_patch.luau",
];
