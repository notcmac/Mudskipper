// The BLAKE3 digests of the stock VISE files (VISE c7dbaae, MIT), shared by
// `vise.rs` (both engines refuse to start a changed stock file), `build.rs`
// (only these files are packed into mudskipper.exe) and the launcher's Mods
// page (a changed stock file is named there). Included with `include!`.

/// `vise_core.dll`, the runtime both engines bootstrap.
#[allow(dead_code)]
const VISE_CORE: (&str, &str) = ("vise_core.dll", "176dfc1a83465fd200f66cf38174c0233c5440fe22cd58dcdbf7c3ab9ae20211");

/// The two stock plugins, by their name in `plugins`. Either may be removed.
#[allow(dead_code)]
const VISE_PLUGINS: [(&str, &str); 2] = [
    ("vise-menu.asi", "5f2576e14cd2fb31907ffabc138b7c15aa890ed12c48eee50f46ce6172434bad"),
    ("vise-luau.asi", "bfbe2d23570bff86f82adebad0fa17ae5f077ac8326dfef329d6f0f7303d97a3"),
];
