//! Ready Check's components (2026-12-18, the launcher revamp): the runtimes
//! vodka 0.7.7's System page lists, each verified by its SHA-256, installed
//! from its maker's own release where asked, and removed again.
//!
//! Ported from vodka 0.7.7 (skuza-oss/vodka, GPL-3.0-or-later):
//! `launcher/src-tauri/src/runtimes.rs` (its packages, their sources and
//! SHA-256 pins, the download and member limits, verify before keep) and
//! `launcher/src/runtimePlan.ts` (which are recommended for a card). The
//! code is this launcher's own: WinHTTP for the download, Windows' BCrypt
//! for SHA-256, a small zip reader with `zlib-rs` for the archives.
//!
//! Two places, said as they are:
//! - **Built in**: a component this `mudskipper.exe` carries in its packs
//!   (`cmac::pack`) with the pinned hash is the copy the engine loads. Its
//!   unpacked files are compared with the pin; Repair writes the pack out
//!   again from this program (nothing is downloaded).
//! - **Installed**: anything else goes into its own folder under
//!   `%LOCALAPPDATA%\mudskipper\components` (vodka's layout), downloaded over
//!   HTTPS from the source vodka pins, each file kept only where its SHA-256
//!   matches. A recommended one this program does not carry goes where the
//!   engine looks for it instead (beside `mudskipper.exe`).
//!
//! Each row says which engine loads it, if any: several of vodka's optional
//! components are loaded by neither engine here, and the rows say so rather
//! than pretend.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, bail, ensure};
use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Foundation::HWND;

use super::choices::Maker;

/// Vodka's limits: a download, and a file taken out of an archive.
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;
const MAX_MEMBER: u64 = 192 * 1024 * 1024;
/// Vodka's higher limits for the pinned Neural Rendering archive alone.
const NR_ARCHIVE_SIZE: u64 = 745_405_590;
const NR_MAX_MEMBER: u64 = 276_162_560;
const NR_DLL: &str = "nvngx_dlssnr.dll";

/// One file of a component: its name in the folder, its path in the
/// archive (`""`: the download is the file itself), its SHA-256.
#[derive(Debug)]
pub(super) struct Member {
    pub(super) name: &'static str,
    in_archive: &'static str,
    sha256: &'static str,
}

const fn m(name: &'static str, in_archive: &'static str, sha256: &'static str) -> Member {
    Member { name, in_archive, sha256 }
}

/// Where a component comes from.
#[derive(Debug)]
enum Source {
    /// One archive; `pin` its SHA-256 where vodka pins it.
    Archive { url: &'static str, pin: Option<&'static str> },
    /// Each file at `base/<name>`.
    Files { base: &'static str },
}

/// Which engine loads a component, as the row says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Uses {
    /// The engine playing on this card loads it. (`CmacWith`, CMAC loading
    /// it with settings typed in Extra, left on 2026-12-19: the launcher names
    /// each one's folder itself and has a row for each.)
    Engine,
    /// Neither engine loads it yet. (None since 2026-12-19, when Ray
    /// Reconstruction and Frame Warp were loaded; kept for the next one.)
    #[cfg_attr(not(test), allow(dead_code))]
    Neither,
}

#[derive(Debug)]
pub(super) struct Package {
    pub(super) id: &'static str,
    pub(super) title: &'static str,
    /// vodka's own line of what it is.
    pub(super) detail: &'static str,
    /// Its folder under the components folder (vodka's).
    folder: &'static str,
    source: Source,
    pub(super) members: &'static [Member],
    /// For NVIDIA's cards alone.
    nvidia: bool,
    uses: Uses,
}

impl Package {
    fn is_nr(&self) -> bool {
        matches!(self.id, "dlss-nr" | "dlss-nr-compat")
    }

    fn download_limit(&self) -> u64 {
        if self.is_nr() { NR_ARCHIVE_SIZE } else { MAX_DOWNLOAD }
    }

    fn member_limit(member: &Member) -> u64 {
        if member.name == NR_DLL { NR_MAX_MEMBER } else { MAX_MEMBER }
    }
}

const DLSS_BASE: &str = "https://github.com/NVIDIA/DLSS/raw/9981c6350dc58c0ce21f024fd65e31e851c31689/lib/Windows_x86_64/rel";
const NR_ARCHIVE: Source = Source::Archive {
    url: "https://github.com/ShyVortex/dlss-unlocked/releases/download/NR-v0.10.11/dlss-unlocked-standalone-NR-v0.10.11.zip",
    pin: Some("ccdaeed76f8a1cf4247909b11635b79aa23a727012a7baf867c8b4796f7488e4"),
};

/// Vodka 0.7.7's packages, in its order, with its sources and pins.
pub(super) const PACKAGES: &[Package] = &[
    Package {
        id: "agility",
        title: "Direct3D 12 Agility SDK 1.620.2",
        detail: "Microsoft's Direct3D 12 runtime.",
        folder: "D3D12",
        source: Source::Archive {
            url: "https://api.nuget.org/v3-flatcontainer/microsoft.direct3d.d3d12/1.620.2/microsoft.direct3d.d3d12.1.620.2.nupkg",
            pin: None,
        },
        members: &[
            m("D3D12Core.dll", "build/native/bin/x64/D3D12Core.dll", "70A6D47D335B4A15180544C01A35B84474522A369DC582D85FE057313A3AEAA0"),
            m("LICENSE.txt", "LICENSE.txt", "c30b054818f141f016901bbb6260069bed3bdb0ee30bbad52f389258ec1a50af"),
        ],
        nvidia: false,
        uses: Uses::Engine,
    },
    Package {
        id: "sdl",
        title: "SDL3 3.4.20",
        detail: "Window and controller support.",
        folder: "",
        source: Source::Archive { url: "https://github.com/libsdl-org/SDL/releases/download/release-3.4.20/SDL3-3.4.20-win32-x64.zip", pin: None },
        members: &[
            m("SDL3.dll", "SDL3.dll", "66844F10251CC1C10619ED5D8E4E3224F564900EE6D69BA87D63DE782ADDAE40"),
            m("sdl3-license.txt", "LICENSE.txt", "1c040b8271b37e5076359f8fd54240e371114112924d2df81ef87c7d6a1dfdfd"),
        ],
        nvidia: false,
        uses: Uses::Engine,
    },
    Package {
        id: "dlss",
        title: "NVIDIA DLSS 310.9.16",
        detail: "DLSS upscaling for GeForce RTX.",
        folder: "dlss",
        source: Source::Files { base: DLSS_BASE },
        members: &[m("nvngx_dlss.dll", "", "d00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e")],
        nvidia: true,
        uses: Uses::Engine,
    },
    Package {
        id: "dlss-rr",
        title: "NVIDIA DLSS Ray Reconstruction 310.9.16",
        detail: "Reduces noise in reflections and lighting on RTX cards.",
        folder: "dlss",
        source: Source::Files { base: DLSS_BASE },
        members: &[m("nvngx_dlssd.dll", "", "b49435ae346f227feafe7bbe937d88277ea0ee7323975ec06488f377fdb46cee")],
        nvidia: true,
        // Loaded by the NVIDIA engine since 2026-12-19 (`cmac-gpu` `rr`, from
        // vodka 0.8.1; its folder named as `CMAC_RR_PATH`).
        uses: Uses::Engine,
    },
    Package {
        id: "dlss-latewarp",
        title: "NVIDIA Reflex 2 Frame Warp 310.7",
        detail: "Reduces camera input latency on RTX cards.",
        folder: "dlss",
        source: Source::Files { base: "https://github.com/skuza-oss/vodka-runtimes/releases/download/latewarp-310.7" },
        members: &[m("nvngx_latewarp.dll", "", "4cd075c1602458f731480db39c8c84965fb15c36e77c5ecc3304a6c199a893d2")],
        nvidia: true,
        // Loaded by the NVIDIA engine since 2026-12-19 (`cmac-gpu` `framewarp`, from
        // vodka 0.8.1), its folder named as `CMAC_LATEWARP_PATH`.
        uses: Uses::Engine,
    },
    Package {
        id: "dlss-nr",
        title: "DLSS 5 Neural Rendering 310.9.16 (RTX 50, NVIDIA-signed)",
        detail: "Experimental.",
        folder: "dlss",
        source: NR_ARCHIVE,
        members: &[m(NR_DLL, "OptiScaler/streamline/nvngx_dlssnr.dll", "2bc19bc09a7b89dd44f73e2ac0108fcc586e2154bdd0830f242f4f040e28789f")],
        nvidia: true,
        // Loaded by the NVIDIA engine since 2026-12-19 (`cmac-gpu` `dlss::nr`).
        uses: Uses::Engine,
    },
    Package {
        id: "dlss-nr-compat",
        title: "DLSS 5 Neural Rendering 310.9.16 (RTX 20/30/40, unsigned openNR)",
        detail: "Experimental.",
        folder: "dlss-nr-compat",
        source: NR_ARCHIVE,
        members: &[m(NR_DLL, NR_DLL, "cdfa6c1ec784867182164c7836f324f087b5c9f374d0c9fe46f54999feabf3ed")],
        nvidia: true,
        // Loaded by the NVIDIA engine since 2026-12-19 (`cmac-gpu` `dlss::nr`).
        uses: Uses::Engine,
    },
    Package {
        id: "dlss-int8",
        title: "DLSS INT8 Accelerator 0.4.3-bugfix2",
        detail: "Speeds up DLSS on RTX 20 and 30 series cards.",
        folder: "dlss-int8",
        source: Source::Archive {
            url: "https://github.com/sdli1995/dlssg_for_sm86/releases/download/0.4.3-bugfix2/dlssg-release-0.4.3-bugfix2-x64.zip",
            pin: Some("032735c063d372d52961ca4583d449fa2f800be74d5d6373da3ee9b574bc0860"),
        },
        members: &[
            // vodka's private name, so Windows loads it only when asked.
            m("dlssg_sm86.dll", "version.dll", "898190fe1521027cd6b3a2a881a2558a993be7dbf9c94ec90c6128e36f634a56"),
            m("dlssg_sm86/backend/sm86_backend.dll", "dlssg_sm86/backend/sm86_backend.dll", "2e73ff16db16cf75bd9aecfdbe918520c112db4595572602bab0be311e472fdb"),
            m("dlssg_sm86/kernels/fg_kernels.dll", "dlssg_sm86/kernels/fg_kernels.dll", "1b98a185873edefbfac0fbc2874b1da85289b84c963d340f87c7cc5e7eaff7b3"),
            m("dlssg_sm86/runtime/nvngx_dlssg.dll", "dlssg_sm86/runtime/nvngx_dlssg.dll", "cadee1aa6db3907babdc3285da2aebc4553d92b89c38ba3eae8abd8bba1bea72"),
            m("dlssg_sm86/sr/nvngx_dlss.dll", "dlssg_sm86/sr/nvngx_dlss.dll", "858ccff96360c3098db9264cd6f13d04a027e09b6ce7ad5bbc297570e824b4f2"),
            m("dlssg_sm86/sr/sr_kernels.dll", "dlssg_sm86/sr/sr_kernels.dll", "da77fb2ee39137145545511b68a179c85942b32615ddc615dcc4807a9c48801c"),
            m("dlssg_sm86/rr/nvngx_dlssd.dll", "dlssg_sm86/rr/nvngx_dlssd.dll", "8be37e0da7a04852a84e45315f7d231ca59a3c3c71f6b4ea9680e883966b3cbf"),
            m("dlssg_sm86/rr/rr_kernels.dll", "dlssg_sm86/rr/rr_kernels.dll", "66450c1e516c8341323adb95eb4b872b8165ee6bec0edc0c7919368c94d4cc7a"),
            m("THIRD_PARTY_NOTICES.txt", "THIRD_PARTY_NOTICES.txt", "4963071aad4988b4b2323a35eb36ae0fbb23faba3d50be03cf0d85313f5206b9"),
        ],
        nvidia: true,
        // Loaded by the NVIDIA engine on RTX 20 and 30 cards since 2026-12-19
        // (`cmac-gpu` `streamline::load_dlss_int8`, from vodka 0.7.7).
        uses: Uses::Engine,
    },
    Package {
        id: "fsr",
        title: "AMD FidelityFX 2.4.0",
        detail: "FSR upscaling and 2x frame generation.",
        folder: "fsr",
        source: Source::Files {
            base: "https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/raw/7539ae8b6568ad29ed78a753404351daf3b5cca7/Kits/FidelityFX/signedbin",
        },
        members: &[
            m("amd_fidelityfx_loader_dx12.dll", "", "e2191d3c0828be45eb8affd4e3ec0378f2293adc345b772a7170edcf3b021ecb"),
            m("amd_fidelityfx_upscaler_dx12.dll", "", "aad4fccccb29084a655f9a4f9f613bd22c8c03fb4a0f8840148cc6543b4ccace"),
            m("amd_fidelityfx_framegeneration_dx12.dll", "", "e6843252f58b0341a0d80f6a20bc0d840643ee95bc48c22cac08745344577bb6"),
        ],
        nvidia: false,
        uses: Uses::Engine,
    },
    Package {
        id: "xess",
        title: "Intel XeSS 3.0.2",
        detail: "XeSS upscaling and frame generation.",
        folder: "xess",
        source: Source::Archive {
            url: "https://github.com/intel/xess/releases/download/v3.0.2/XeSS_SDK_3.0.2.zip",
            pin: Some("88b8a373f30e33f3558a77a93e634f11b8132fc3047ea1a8edeead32b8471990"),
        },
        members: &[
            m("libxess.dll", "bin/libxess.dll", "251659dd84a3e84de67c886a4186e01f3eca49b00641906fe38bb6b807e5d5b7"),
            m("libxess_fg.dll", "bin/libxess_fg.dll", "ec5e0c65e075570c6ede72618bb666d0be0c2e10b2ea9762c0fe8cb8e375ab27"),
            m("libxell.dll", "bin/libxell.dll", "d2030dcd694fda8f2ec7e044b13e6db8f0b56d4ba9113a5efad334e3f3ded8c7"),
            m("LICENSE.txt", "LICENSE.txt", "784be42c39a4a4d03cf85d88e15e59d75828fca773ce45b8dbfffbd7eaf208df"),
        ],
        nvidia: false,
        // cmac's XeSS frame generation (`CMAC_XESS_FG`, its files from
        // `CMAC_XESS_PATH`, which the launcher names since 2026-12-19).
        uses: Uses::Engine,
    },
    Package {
        id: "streamline",
        title: "NVIDIA Streamline 2.14.16",
        detail: "DLSS frame generation and NVIDIA Reflex.",
        folder: "streamline",
        source: Source::Archive {
            url: "https://github.com/NVIDIA-RTX/Streamline/releases/download/v2.14.16/streamline-sdk-v2.14.16.zip",
            pin: Some("32041e51db0cab709a271b72a352281b690c2abbd669a827809401a5dd23956b"),
        },
        members: &[
            m("sl.interposer.dll", "bin/x64/sl.interposer.dll", "b1d7395aebd7b9722841d64dcf7433680020b6a8e421f851c16d5ba0c2182edf"),
            m("sl.common.dll", "bin/x64/sl.common.dll", "38eea3b4209afc455636ea372b5933d65fcc13becec6c84d101dcfc4d8648f75"),
            m("sl.dlss_g.dll", "bin/x64/sl.dlss_g.dll", "3ed9538df724993bea8a050195a6a78b9c8c8a566d5b05ade477aab3c390e90f"),
            m("sl.reflex.dll", "bin/x64/sl.reflex.dll", "443577e869352436ff7ec8f4d9c90418d3e95368436ce219261e0f4f07a38122"),
            m("sl.pcl.dll", "bin/x64/sl.pcl.dll", "5698c38e722318681f215c9fe68e45b9bedd51378acc699d8eee26e961e57770"),
            m("nvngx_dlssg.dll", "bin/x64/nvngx_dlssg.dll", "8d59d49b36410dd6b62fef2503a5871d347415bd85d943fa0848563a95dd50c7"),
        ],
        nvidia: true,
        // cmac's Streamline frame generation (`CMAC_FG_BACKEND=streamline`,
        // its files from `CMAC_STREAMLINE_DIR`, which the launcher names since
        // 2026-12-19).
        uses: Uses::Engine,
    },
    Package {
        id: "mfg",
        title: "Universal MFG-Unlocker 1.7.3",
        detail: "Enables DLSS frame generation on RTX 20, 30 and 40 series cards.",
        folder: "mfg",
        source: Source::Archive {
            url: "https://github.com/dashdogy/MFG-Unlocker/releases/download/v1.7.3/MFGUnlocker-v1.7.3.zip",
            pin: Some("004a22747fd00aa0ea906b5d9a6f2f7ef35578631b7f3849da73cba811cd1222"),
        },
        members: &[m("MFGUnlocker.dll", "MFGUnlocker.dll", "ae31d1d40ad47c017e7a61c94b40ee828475ebc544bf4a84711c70b7fa46db7c")],
        nvidia: true,
        // A third-party program, loaded by the NVIDIA engine with Streamline's
        // frame generation where the player turns it on (since 2026-12-19, as
        // vodka 0.7.7 loads it; before, CMAC looked only for `winmm.dll`).
        uses: Uses::Engine,
    },
];

fn package(id: &str) -> Option<&'static Package> {
    PACKAGES.iter().find(|p| p.id == id)
}

/// Vodka's runtime plan for a card, read for this launcher: the components
/// the engine playing on it loads (NVIDIA RTX: cmac with the Agility SDK,
/// SDL3 and DLSS; another NVIDIA or an Intel card: cmac with the Agility
/// SDK, SDL3 and FidelityFX; AMD: Mudskipper's engine with FidelityFX), then
/// every other one that engine loads on this card, as optional.
///
/// (2026-12-19, the components audit: an AMD card was offered the Agility
/// SDK, SDL3 and XeSS, and another card the first two, as optional. Nothing
/// read those copies: Mudskipper's engine takes the Agility SDK of another
/// version from `agility\` beside the program and has no SDL3 or XeSS, and
/// cmac carries the first two in its pack. Each card is offered only what
/// its engine loads.)
/// (2026-12-23: Ray Reconstruction is of an RTX card's first ones, and carried in
/// this program beside DLSS: the CMAC profile uses it, and a new player had to
/// find it among the optional ones first.)
pub(super) fn plan(maker: Maker) -> (Vec<&'static Package>, Vec<&'static Package>) {
    let recommended: &[&str] = match maker {
        Maker::NvidiaRtx => &["agility", "sdl", "dlss", "dlss-rr"],
        Maker::Other => &["agility", "sdl", "fsr"],
        Maker::Amd => &["fsr"],
    };
    let optional = PACKAGES.iter().filter(|p| !recommended.contains(&p.id) && loaded_on(p, maker)).collect();
    (recommended.iter().filter_map(|id| package(id)).collect(), optional)
}

/// Whether `p` is offered on a card of `maker`: where cmac plays (any card
/// but AMD's) every one, NVIDIA's own on an RTX card alone (each row says
/// whether the engine loads it); where Mudskipper's engine plays (AMD) none
/// of the optional ones, as it loads none of them.
fn loaded_on(p: &Package, maker: Maker) -> bool {
    match maker {
        Maker::Amd => false,
        Maker::NvidiaRtx => true,
        Maker::Other => !p.nvidia,
    }
}

/// A component's state (vodka's `State`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    /// Every file there, each with its pinned SHA-256.
    Verified,
    /// Every file there, one or more of another hash.
    NeedsRepair,
    Missing,
}

/// Where a component's files are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// Carried in `mudskipper.exe` (its pack's name), unpacked into this
    /// folder once played (`None`: not yet).
    BuiltIn(&'static str, Option<PathBuf>),
    /// In this folder.
    Folder(PathBuf),
}

/// What is going on with a component's install, repair or removal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Job {
    /// Bytes so far and the whole where known.
    Working(u64, Option<u64>),
    Done(String),
    Failed(String),
}

/// One row of the components.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) id: &'static str,
    pub(super) title: &'static str,
    pub(super) detail: &'static str,
    pub(super) status: Status,
    pub(super) place: Place,
    /// Its files missing, and those of another hash.
    pub(super) missing: Vec<&'static str>,
    pub(super) mismatched: Vec<&'static str>,
    pub(super) uses: Uses,
    pub(super) job: Option<Job>,
}

impl Row {
    /// The state word (vodka's badge).
    pub(super) fn word(&self) -> &'static str {
        match (&self.job, self.status) {
            (Some(Job::Working(..)), _) => t("launcher.parts.state.working"),
            (_, Status::Verified) if matches!(self.place, Place::BuiltIn(..)) => t("launcher.parts.state.built_in"),
            (_, Status::Verified) => t("launcher.parts.state.verified"),
            (_, Status::NeedsRepair) => t("launcher.parts.state.repair"),
            (_, Status::Missing) => t("launcher.parts.state.missing"),
        }
    }

    /// Which engine loads it, in a line, with its folder where it is in one,
    /// and where its switch is where it has one (2026-12-19).
    pub(super) fn used(&self) -> String {
        let folder = match &self.place {
            Place::Folder(dir) => dir.display().to_string(),
            Place::BuiltIn(..) => String::new(),
        };
        let mut line = match self.uses {
            Uses::Engine if matches!(self.place, Place::BuiltIn(_, None)) => t("launcher.parts.uses.built_in_later").to_owned(),
            Uses::Engine if matches!(self.place, Place::BuiltIn(..)) => t("launcher.parts.uses.built_in").to_owned(),
            Uses::Engine => tf("launcher.parts.uses.engine", &[&folder]),
            Uses::Neither => return t("launcher.parts.uses.neither").to_owned(),
        };
        if let Some(place) = switch_place(self.id) {
            line.push(' ');
            line.push_str(&place);
        }
        line
    }
}

/// Where a component's switch is, in Settings and in the game's F1 menu
/// (2026-12-19: Ready Check says it on each component's row), by the row's
/// own name; none for one always used (the Agility SDK, SDL3).
fn switch_place(id: &str) -> Option<String> {
    let row = match id {
        "dlss" | "fsr" => "launcher.fsr_version.label",
        "dlss-nr" | "dlss-nr-compat" => "launcher.neural.label",
        "dlss-int8" => "launcher.dlss_int8.label",
        // (Settings > Upscaling's row, and F1's on the Upscaling page; 2026-12-19.)
        "dlss-rr" => "Ray Reconstruction",
        "xess" => "launcher.xess_fg.label",
        "streamline" => "launcher.fg_backend.label",
        "mfg" => "launcher.mfg_unlocker.label",
        "dlss-latewarp" => "Reflex 2 Frame Warp",
        _ => return None,
    };
    Some(tf("launcher.parts.uses.switch", &[&t("look.tab.upscaling"), &t(row), &t("look.tab.upscaling")]))
}

/// What the page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct View {
    pub(super) known: bool,
    pub(super) looking: bool,
    pub(super) recommended: Vec<Row>,
    pub(super) optional: Vec<Row>,
    /// The components folder.
    pub(super) folder: PathBuf,
}

impl View {
    /// The recommended rows verified, of all of them.
    pub(super) fn verified(&self) -> (usize, usize) {
        (self.recommended.iter().filter(|r| r.status == Status::Verified).count(), self.recommended.len())
    }

    /// The recommended rows "Install recommended" fixes (vodka's bulk: only
    /// those missing or of another hash, never one at work).
    pub(super) fn to_install(&self) -> Vec<&'static str> {
        self.recommended.iter().filter(|r| r.status != Status::Verified && !matches!(r.job, Some(Job::Working(..)))).map(|r| r.id).collect()
    }
}

/// The components folder: `%LOCALAPPDATA%\mudskipper\components`.
pub(super) fn root() -> PathBuf {
    super::home().map(|h| h.join("components")).unwrap_or_else(|_| std::env::temp_dir().join("mudskipper-components"))
}

/// The folder a component is installed in: a recommended one this program
/// does not carry goes where the engine looks for it (beside the program:
/// `dlss`, `fidelityfx`, cmac's own folder); any other into its own folder
/// under [`root`].
fn target(p: &Package, recommended: bool, here: &Path, root: &Path) -> PathBuf {
    if recommended {
        match p.id {
            "dlss" => return here.join("dlss"),
            "fsr" => return here.join("fidelityfx"),
            "agility" => return here.join("cmac").join("D3D12"),
            "sdl" => return here.join("cmac"),
            _ => {}
        }
    }
    if p.folder.is_empty() { root.to_path_buf() } else { root.join(p.folder) }
}

/// SHA-256 of the files this program carries, by their file name in lower
/// case: the pack's name, the folder under its unpacked one, the hash.
/// Read once a run (the packs are unpacked in memory for it: a few seconds).
type Carried = HashMap<String, (&'static str, String, String)>;

fn carried() -> Carried {
    static KEPT: Mutex<Option<Carried>> = Mutex::new(None);
    if let Some(kept) = KEPT.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return kept;
    }
    let mut out = Carried::new();
    for pack in ["cmac", "dlss", "fsr"] {
        let _ = super::cmac::pack::visit(pack, &mut |path, bytes| {
            let lower = path.to_ascii_lowercase();
            if lower.ends_with(".dll") && !lower.starts_with("shader-replace/") {
                let name = lower.rsplit('/').next().unwrap_or(&lower).to_owned();
                let under = path.rsplit_once('/').map(|(dir, _)| dir.to_owned()).unwrap_or_default();
                if let Ok(hash) = sha256_of(bytes) {
                    out.insert(name, (pack, under, hash));
                }
            }
        });
    }
    *KEPT.lock().unwrap_or_else(|e| e.into_inner()) = Some(out.clone());
    out
}

/// The index of a pack in `cmac::pack::carried`'s answer.
fn pack_index(pack: &str) -> usize {
    match pack {
        "cmac" => 0,
        "dlss" => 1,
        "fsr" => 2,
        _ => 3,
    }
}

/// A component's row: built in where this program carries every one of its
/// program files with the pinned hash (its unpacked copies compared too),
/// else as its folder has it.
fn row(p: &'static Package, recommended: bool, carried: &Carried, unpacked: &[(bool, Option<PathBuf>); 3], here: &Path, root: &Path) -> Row {
    let programs: Vec<&Member> = p.members.iter().filter(|m| m.name.to_ascii_lowercase().ends_with(".dll")).collect();
    let inside = recommended
        && !programs.is_empty()
        && programs.iter().all(|m| carried.get(&m.name.to_ascii_lowercase()).is_some_and(|(_, _, hash)| hash.eq_ignore_ascii_case(m.sha256)));
    let base = Row { id: p.id, title: p.title, detail: p.detail, status: Status::Missing, place: Place::Folder(PathBuf::new()), missing: Vec::new(), mismatched: Vec::new(), uses: p.uses, job: None };
    if inside {
        let (pack, ..) = carried[&programs[0].name.to_ascii_lowercase()].clone();
        let folder = unpacked[pack_index(pack)].1.clone();
        let mut out = Row { status: Status::Verified, place: Place::BuiltIn(pack, folder.clone()), ..base };
        if let Some(dir) = folder {
            for member in programs {
                let (_, under, _) = &carried[&member.name.to_ascii_lowercase()];
                let file = under.split('/').filter(|s| !s.is_empty()).fold(dir.clone(), |d, s| d.join(s)).join(member.name);
                classify(&file, member, &mut out.missing, &mut out.mismatched);
            }
            out.status = state_of(&out.missing, &out.mismatched);
        }
        return out;
    }
    let dir = target(p, recommended, here, root);
    let mut out = Row { place: Place::Folder(dir.clone()), ..base };
    for member in p.members {
        classify(&member_path(&dir, member), member, &mut out.missing, &mut out.mismatched);
    }
    out.status = state_of(&out.missing, &out.mismatched);
    out
}

/// The folder of DLSS Ray Reconstruction's runtime: among the DLSS files used (this
/// program carries it since 2026-12-23, `launcher::provide_dlss`), else as Ready
/// Check installed it. None in the tests, as [`installed`].
pub(super) fn ray_reconstruction() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    crate::launcher::pc::dlss::folder().filter(|d| d.join("nvngx_dlssd.dll").is_file()).or_else(|| installed("dlss-rr"))
}

/// The folder of the optional component `id` where every one of its program
/// files is there (not hashed: Ready Check says when one needs repair), for
/// the engine's switches (2026-12-19, the components audit).
/// Looked at once every two seconds at most: the Settings page asks at every
/// paint. None in the tests, whatever this PC has installed.
pub(super) fn installed(id: &'static str) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    type Seen = Vec<(&'static str, std::time::Instant, Option<PathBuf>)>;
    static SEEN: Mutex<Seen> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, when, dir)) = seen.iter().find(|(k, ..)| *k == id)
        && when.elapsed() < std::time::Duration::from_secs(2)
    {
        return dir.clone();
    }
    let dir = installed_in(id, &root());
    seen.retain(|(k, ..)| *k != id);
    seen.push((id, std::time::Instant::now(), dir.clone()));
    dir
}

fn installed_in(id: &str, root: &Path) -> Option<PathBuf> {
    let p = package(id)?;
    let dir = target(p, false, Path::new(""), root);
    p.members.iter().filter(|m| m.name.to_ascii_lowercase().ends_with(".dll")).all(|m| member_path(&dir, m).is_file()).then_some(dir)
}

fn member_path(dir: &Path, member: &Member) -> PathBuf {
    member.name.split('/').fold(dir.to_path_buf(), |d, s| d.join(s))
}

fn classify(file: &Path, member: &'static Member, missing: &mut Vec<&'static str>, mismatched: &mut Vec<&'static str>) {
    if !file.is_file() {
        missing.push(member.name);
    } else if !File::open(file).ok().and_then(|f| sha256_read(f, Package::member_limit(member)).ok()).is_some_and(|h| h.eq_ignore_ascii_case(member.sha256)) {
        mismatched.push(member.name);
    }
}

/// vodka's: missing where a file is not there, else in need of repair where
/// one has another hash, else verified.
fn state_of(missing: &[&str], mismatched: &[&str]) -> Status {
    if !missing.is_empty() {
        Status::Missing
    } else if !mismatched.is_empty() {
        Status::NeedsRepair
    } else {
        Status::Verified
    }
}

/// The view for `maker`, looked at now. Read only.
fn gather(maker: Maker) -> View {
    let (recommended, optional) = plan(maker);
    let here = super::here();
    let root = root();
    let carried = carried();
    let unpacked = super::cmac::pack::carried(&super::home().unwrap_or_default());
    View {
        known: true,
        looking: false,
        recommended: recommended.into_iter().map(|p| row(p, true, &carried, &unpacked, &here, &root)).collect(),
        optional: optional.into_iter().map(|p| row(p, false, &carried, &unpacked, &here, &root)).collect(),
        folder: root,
    }
}

struct State {
    view: View,
    maker: Option<Maker>,
    jobs: Vec<(&'static str, Job)>,
}

static STATE: std::sync::LazyLock<Mutex<State>> = std::sync::LazyLock::new(|| Mutex::new(State { view: View { known: false, looking: false, recommended: Vec::new(), optional: Vec::new(), folder: PathBuf::new() }, maker: None, jobs: Vec::new() }));

fn set_job(jobs: &mut Vec<(&'static str, Job)>, id: &'static str, job: Job) {
    jobs.retain(|(k, _)| *k != id);
    jobs.push((id, job));
}

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn refresh(window: usize) {
    if window != 0 {
        // SAFETY: a message posted to a window handle; Windows refuses a dead one.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(window as HWND, super::window::REFRESH, 0, 0) };
    }
}

/// The last look with each row's job; never blocks.
pub(super) fn view() -> View {
    #[cfg(test)]
    if let Some(v) = samples::shown() {
        return v;
    }
    let s = state();
    let mut v = s.view.clone();
    for row in v.recommended.iter_mut().chain(v.optional.iter_mut()) {
        row.job = s.jobs.iter().find(|(k, _)| *k == row.id).map(|(_, j)| j.clone());
    }
    v
}

/// Looks on a worker thread where not looked at for `maker` yet, or `again`.
pub(super) fn look(window: HWND, maker: Maker, again: bool) {
    {
        let mut s = state();
        if s.view.looking || (!again && s.maker == Some(maker)) {
            return;
        }
        s.maker = Some(maker);
        s.view.looking = true;
    }
    let target = window as usize;
    let started = std::thread::Builder::new().name("components".into()).spawn(move || {
        let view = gather(maker);
        state().view = view;
        refresh(target);
    });
    if started.is_err() {
        state().view.looking = false;
    }
}

/// Whether a job runs (nothing else is started then).
pub(super) fn busy() -> bool {
    state().jobs.iter().any(|(_, j)| matches!(j, Job::Working(..)))
}

/// Installs, repairs or removes (`remove`) the components `ids` one after
/// another on a worker thread, then looks again. False where a job runs.
pub(super) fn start(window: HWND, maker: Maker, ids: Vec<&'static str>, remove: bool) -> bool {
    {
        let mut s = state();
        if s.jobs.iter().any(|(_, j)| matches!(j, Job::Working(..))) || ids.is_empty() {
            return false;
        }
        for &id in &ids {
            set_job(&mut s.jobs, id, Job::Working(0, None));
        }
    }
    let target = window as usize;
    let started = std::thread::Builder::new().name("components-install".into()).spawn(move || {
        let (recommended, _) = plan(maker);
        let here = super::here();
        let root = root();
        for id in ids {
            let Some(p) = package(id) else { continue };
            let is_rec = recommended.iter().any(|r| r.id == id);
            let built_in = view().recommended.iter().chain(view().optional.iter()).find(|r| r.id == id).and_then(|r| match &r.place {
                Place::BuiltIn(pack, _) => Some(*pack),
                Place::Folder(_) => None,
            });
            let result = if remove {
                uninstall(p, &target_dir(p, is_rec, &here, &root)).map(|n| tf("launcher.parts.said.removed", &[&n]))
            } else if let Some(pack) = built_in {
                let home = super::home().map_err(|e| anyhow::anyhow!("{e:#}"));
                home.and_then(|h| super::cmac::pack::restore(&h, pack)).map(|_| t("launcher.parts.said.restored").to_owned())
            } else {
                let dir = target_dir(p, is_rec, &here, &root);
                install(p, &dir, &mut |done, total| {
                    set_job(&mut state().jobs, id, Job::Working(done, total));
                    refresh(target);
                })
                .map(|n| tf("launcher.parts.said.installed", &[&n, &dir.display()]))
            };
            let job = match result {
                Ok(text) => Job::Done(text),
                Err(e) => {
                    tracing::warn!(component = id, "component: {e:#}");
                    Job::Failed(format!("{e:#}"))
                }
            };
            set_job(&mut state().jobs, id, job);
            refresh(target);
        }
        let view = gather(maker);
        state().view = view;
        refresh(target);
    });
    if started.is_err() {
        state().jobs.clear();
    }
    started.is_ok()
}

fn target_dir(p: &Package, recommended: bool, here: &Path, root: &Path) -> PathBuf {
    target(p, recommended, here, root)
}

/// Takes a component's files out of `dir` (only its own: a shared folder
/// keeps the others'), and the folder where it is left empty. How many.
fn uninstall(p: &Package, dir: &Path) -> Result<usize> {
    let mut n = 0;
    for member in p.members {
        let file = member_path(dir, member);
        if file.is_file() {
            std::fs::remove_file(&file).with_context(|| format!("removing {}", file.display()))?;
            n += 1;
        }
    }
    // Empty folders left by its members, deepest first, never `dir`'s parent.
    let mut dirs: Vec<PathBuf> = p.members.iter().filter_map(|m| member_path(dir, m).parent().map(Path::to_path_buf)).collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    dirs.dedup();
    for d in dirs.into_iter().filter(|d| d.starts_with(dir)) {
        let _ = std::fs::remove_dir(&d);
    }
    Ok(n)
}

/// vodka's install: from an archive, downloaded once (its pin checked where
/// it has one) with each member taken out and verified; or each file
/// downloaded and verified. A file is kept only where its SHA-256 is the
/// pinned one, written beside its place first and moved there after.
/// How many files were written.
fn install(p: &Package, dir: &Path, progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<usize> {
    std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
    let mut written = 0;
    match &p.source {
        Source::Files { base } => {
            for member in p.members {
                let to = member_path(dir, member);
                if File::open(&to).ok().and_then(|f| sha256_read(f, Package::member_limit(member)).ok()).is_some_and(|h| h.eq_ignore_ascii_case(member.sha256)) {
                    continue;
                }
                let mut bytes = Vec::new();
                http_get(&format!("{base}/{}", member.name), Package::member_limit(member), &mut |chunk, total| {
                    bytes.extend_from_slice(chunk);
                    progress(bytes.len() as u64, total);
                    Ok(())
                })?;
                verify(&sha256_of(&bytes)?, member.sha256, member.name)?;
                keep(&to, &bytes)?;
                written += 1;
            }
        }
        Source::Archive { url, pin } => {
            let download = dir.join(format!(".{}.download", p.id));
            let result: Result<usize> = (|| {
                let mut file = File::create(&download).with_context(|| format!("writing {}", download.display()))?;
                let mut sha = Sha256::new()?;
                let mut done = 0u64;
                http_get(url, p.download_limit(), &mut |chunk, total| {
                    file.write_all(chunk)?;
                    sha.update(chunk)?;
                    done += chunk.len() as u64;
                    progress(done, total);
                    Ok(())
                })?;
                drop(file);
                if let Some(pin) = pin {
                    verify(&sha.finish()?, pin, url)?;
                }
                let mut zip = File::open(&download)?;
                let entries = zip_entries(&mut zip)?;
                let mut n = 0;
                for member in p.members {
                    let entry = entries.iter().find(|e| e.name == member.in_archive).with_context(|| format!("{} is not in the archive", member.in_archive))?;
                    let bytes = zip_read(&mut zip, entry, Package::member_limit(member))?;
                    verify(&sha256_of(&bytes)?, member.sha256, member.name)?;
                    keep(&member_path(dir, member), &bytes)?;
                    n += 1;
                }
                Ok(n)
            })();
            let _ = std::fs::remove_file(&download);
            written = result?;
        }
    }
    Ok(written)
}

/// vodka's check of a hash.
fn verify(actual: &str, expected: &str, file: &str) -> Result<()> {
    ensure!(actual.eq_ignore_ascii_case(expected), "SHA-256 mismatch for {file}: expected {expected}, received {actual}");
    Ok(())
}

/// Downloads the zip archive at `url` (at most `limit` bytes), and unpacks it
/// into `to` only where its SHA-256 is `pin`: the Benchmark page's scene tool
/// (2026-12-22, `super::benchmark::tool`). An entry that would lie outside
/// `to` is refused, with everything after it.
pub(super) fn fetch_zip(url: &str, pin: &str, limit: u64, to: &Path, progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<()> {
    let mut sha = Sha256::new()?;
    let mut bytes = Vec::new();
    http_get(url, limit, &mut |chunk, total| {
        sha.update(chunk)?;
        bytes.extend_from_slice(chunk);
        progress(bytes.len() as u64, total);
        Ok(())
    })?;
    verify(&sha.finish()?, pin, url)?;
    unpack(&mut std::io::Cursor::new(bytes), to)
}

/// The most an archive may unpack to.
const MAX_UNPACKED: u64 = 256 << 20;

fn unpack(zip: &mut (impl Read + Seek), to: &Path) -> Result<()> {
    let mut left = MAX_UNPACKED;
    for entry in zip_entries(zip)?.iter().filter(|e| !e.name.ends_with('/')) {
        let inside = Path::new(&entry.name);
        let plain = inside.components().all(|c| matches!(c, std::path::Component::Normal(_))) && !entry.name.contains(':');
        ensure!(plain && !entry.name.is_empty(), "the archive names a place outside its folder: {}", entry.name);
        left = left.checked_sub(entry.size).context("the archive unpacks to more than is allowed")?;
        keep(&to.join(inside), &zip_read(zip, entry, MAX_UNPACKED)?)?;
    }
    Ok(())
}

/// The most files a mod's ZIP may hold, and the most bytes (2026-12-28: a mod
/// with models and pictures is larger than a component).
const MAX_ZIP_FILES: usize = 4_000;
const MAX_MOD: u64 = 1 << 30;

/// Every file of the ZIP at `path` with its bytes, for the Mods page
/// (2026-12-24, `super::window::library`): each read whole and compared with
/// the archive's own checksum, so that a damaged or locked ZIP is told before
/// anything is written. The names are the archive's, `/` between their parts:
/// whether they are safe to write is the caller's to ask.
pub(super) fn read_zip(path: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    let mut zip = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut left = MAX_MOD;
    let mut files = Vec::new();
    for entry in zip_entries(&mut zip)?.iter().filter(|e| !e.name.ends_with('/')) {
        ensure!(!entry.locked, "{} is locked with a password", entry.name);
        ensure!(files.len() < MAX_ZIP_FILES, "the archive holds more files than are allowed");
        left = left.checked_sub(entry.size).context("the archive unpacks to more than is allowed")?;
        let bytes = if entry.size == 0 { Vec::new() } else { zip_read(&mut zip, entry, MAX_MOD)? };
        ensure!(bytes.len() as u64 == entry.size && crate::ziplogs::crc32(&bytes) == entry.crc, "{} is damaged in the archive", entry.name);
        files.push((entry.name.clone(), bytes));
    }
    Ok(files)
}

/// Writes `bytes` to `to` through a file beside it, moved into place.
fn keep(to: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("making {}", parent.display()))?;
    }
    let part = to.with_extension("part");
    std::fs::write(&part, bytes).with_context(|| format!("writing {}", part.display()))?;
    if let Err(e) = std::fs::rename(&part, to) {
        let _ = std::fs::remove_file(&part);
        return Err(e).with_context(|| format!("moving into {}", to.display()));
    }
    Ok(())
}

// ---- zip ----------------------------------------------------------------

/// A file of a zip archive (its central directory's entry).
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    name: String,
    method: u16,
    /// It needs a password ([`read_zip`]).
    locked: bool,
    /// The checksum of its bytes as unpacked ([`read_zip`]).
    crc: u32,
    compressed: u64,
    size: u64,
    offset: u64,
}

fn u16_at(b: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(b.get(at..at + 2).context("zip cut short")?.try_into()?))
}

fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(b.get(at..at + 4).context("zip cut short")?.try_into()?))
}

fn u64_at(b: &[u8], at: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(b.get(at..at + 8).context("zip cut short")?.try_into()?))
}

/// The entries of the zip archive `file` (ZIP64 read too), from its central
/// directory (PKWARE's APPNOTE.TXT).
fn zip_entries(file: &mut (impl Read + Seek)) -> Result<Vec<Entry>> {
    let len = file.seek(SeekFrom::End(0))?;
    let tail_len = len.min(65_557 + 20);
    file.seek(SeekFrom::Start(len - tail_len))?;
    let mut tail = vec![0u8; tail_len as usize];
    file.read_exact(&mut tail)?;
    let end = (0..tail.len().saturating_sub(21)).rev().find(|&i| tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06]).context("not a zip archive")?;
    let (mut count, mut size, mut offset) = (u64::from(u16_at(&tail, end + 10)?), u64::from(u32_at(&tail, end + 12)?), u64::from(u32_at(&tail, end + 16)?));
    if (offset == 0xFFFF_FFFF || count == 0xFFFF) && end >= 20 && tail[end - 20..end - 16] == [0x50, 0x4b, 0x06, 0x07] {
        let at = u64_at(&tail, end - 20 + 8)?;
        file.seek(SeekFrom::Start(at))?;
        let mut z = [0u8; 56];
        file.read_exact(&mut z)?;
        ensure!(z[..4] == [0x50, 0x4b, 0x06, 0x06], "a bad ZIP64 record");
        (count, size, offset) = (u64_at(&z, 32)?, u64_at(&z, 40)?, u64_at(&z, 48)?);
    }
    // (Added with care since 2026-12-24: a ZIP the player picks may say anything.)
    ensure!(size <= 64 << 20 && offset.checked_add(size).is_some_and(|end| end <= len), "a bad zip directory");
    file.seek(SeekFrom::Start(offset))?;
    let mut dir = vec![0u8; size as usize];
    file.read_exact(&mut dir)?;
    let mut entries = Vec::new();
    let mut at = 0usize;
    for _ in 0..count {
        ensure!(dir.get(at..at + 4) == Some(&[0x50, 0x4b, 0x01, 0x02][..]), "a bad zip entry");
        let (locked, method, crc) = (u16_at(&dir, at + 8)? & 1 != 0, u16_at(&dir, at + 10)?, u32_at(&dir, at + 16)?);
        let (mut compressed, mut size) = (u64::from(u32_at(&dir, at + 20)?), u64::from(u32_at(&dir, at + 24)?));
        let (name_len, extra_len, note_len) = (usize::from(u16_at(&dir, at + 28)?), usize::from(u16_at(&dir, at + 30)?), usize::from(u16_at(&dir, at + 32)?));
        let mut offset = u64::from(u32_at(&dir, at + 42)?);
        let name = String::from_utf8_lossy(dir.get(at + 46..at + 46 + name_len).context("zip cut short")?).replace('\\', "/");
        // ZIP64's sizes and place, in this order, for those that say so.
        let extra = dir.get(at + 46 + name_len..at + 46 + name_len + extra_len).context("zip cut short")?;
        let mut e = 0;
        while e + 4 <= extra.len() {
            let (id, n) = (u16_at(extra, e)?, usize::from(u16_at(extra, e + 2)?));
            if id == 1 {
                let mut f = e + 4;
                for field in [&mut size, &mut compressed, &mut offset] {
                    if *field == 0xFFFF_FFFF {
                        *field = u64_at(extra, f)?;
                        f += 8;
                    }
                }
            }
            e += 4 + n;
        }
        entries.push(Entry { name, method, locked, crc, compressed, size, offset });
        at += 46 + name_len + extra_len + note_len;
    }
    Ok(entries)
}

/// The bytes of `entry` (stored or deflated), at most `limit`.
fn zip_read(file: &mut (impl Read + Seek), entry: &Entry, limit: u64) -> Result<Vec<u8>> {
    ensure!(entry.size <= limit && entry.compressed <= limit.max(1 << 20) * 2, "{} exceeds the size limit", entry.name);
    file.seek(SeekFrom::Start(entry.offset))?;
    let mut head = [0u8; 30];
    file.read_exact(&mut head)?;
    ensure!(head[..4] == [0x50, 0x4b, 0x03, 0x04], "a bad zip entry for {}", entry.name);
    let skip = i64::from(u16_at(&head, 26)?) + i64::from(u16_at(&head, 28)?);
    file.seek(SeekFrom::Current(skip))?;
    let mut packed = vec![0u8; entry.compressed as usize];
    file.read_exact(&mut packed)?;
    match entry.method {
        0 => Ok(packed),
        8 => {
            let mut out = vec![0u8; entry.size as usize];
            let (got, rc) = zlib_rs::decompress_slice(&mut out, &packed, zlib_rs::InflateConfig { window_bits: -15 });
            ensure!(rc == zlib_rs::ReturnCode::Ok && got.len() as u64 == entry.size, "{} could not be unpacked", entry.name);
            Ok(out)
        }
        other => bail!("{} is packed in a way not read here ({other})", entry.name),
    }
}

// ---- SHA-256 (Windows' BCrypt) -----------------------------------------

struct Sha256 {
    algorithm: windows_sys::Win32::Security::Cryptography::BCRYPT_ALG_HANDLE,
    hash: windows_sys::Win32::Security::Cryptography::BCRYPT_HASH_HANDLE,
}

impl Sha256 {
    fn new() -> Result<Self> {
        use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALGORITHM, BCryptCreateHash, BCryptOpenAlgorithmProvider};
        let mut algorithm = std::ptr::null_mut();
        // SAFETY: a handle to be filled in; Windows' own provider.
        let status = unsafe { BCryptOpenAlgorithmProvider(&mut algorithm, BCRYPT_SHA256_ALGORITHM, std::ptr::null(), 0) };
        ensure!(status >= 0, "Windows' SHA-256 could not be opened ({status:#x})");
        let mut hash = std::ptr::null_mut();
        // SAFETY: our provider; the hash keeps its own memory.
        let status = unsafe { BCryptCreateHash(algorithm, &mut hash, std::ptr::null_mut(), 0, std::ptr::null(), 0, 0) };
        let made = Self { algorithm, hash: if status >= 0 { hash } else { std::ptr::null_mut() } };
        ensure!(status >= 0, "Windows' SHA-256 could not be started ({status:#x})");
        Ok(made)
    }

    fn update(&mut self, bytes: &[u8]) -> Result<()> {
        use windows_sys::Win32::Security::Cryptography::BCryptHashData;
        for piece in bytes.chunks(1 << 30) {
            // SAFETY: our hash, and bytes of that length.
            let status = unsafe { BCryptHashData(self.hash, piece.as_ptr(), piece.len() as u32, 0) };
            ensure!(status >= 0, "Windows' SHA-256 failed ({status:#x})");
        }
        Ok(())
    }

    fn finish(self) -> Result<String> {
        use windows_sys::Win32::Security::Cryptography::BCryptFinishHash;
        let mut out = [0u8; 32];
        // SAFETY: our hash; 32 bytes for SHA-256.
        let status = unsafe { BCryptFinishHash(self.hash, out.as_mut_ptr(), out.len() as u32, 0) };
        ensure!(status >= 0, "Windows' SHA-256 failed ({status:#x})");
        Ok(out.iter().map(|b| format!("{b:02x}")).collect())
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        use windows_sys::Win32::Security::Cryptography::{BCryptCloseAlgorithmProvider, BCryptDestroyHash};
        // SAFETY: handles of ours, each given back once.
        unsafe {
            if !self.hash.is_null() {
                BCryptDestroyHash(self.hash);
            }
            BCryptCloseAlgorithmProvider(self.algorithm, 0);
        }
    }
}

pub(super) fn sha256_of(bytes: &[u8]) -> Result<String> {
    let mut sha = Sha256::new()?;
    sha.update(bytes)?;
    sha.finish()
}

/// SHA-256 of what `source` gives, refused past `limit` bytes (vodka's).
pub(super) fn sha256_read(mut source: impl Read, limit: u64) -> Result<String> {
    let mut sha = Sha256::new()?;
    let mut buffer = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        let n = source.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        ensure!(total <= limit, "the file exceeds the size limit");
        sha.update(&buffer[..n])?;
    }
    sha.finish()
}

// ---- HTTPS (WinHTTP) ---------------------------------------------------

/// The hosts vodka's sources are on, and where GitHub sends its downloads.
fn allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
    host == "github.com" || host == "api.nuget.org" || host.ends_with(".githubusercontent.com") || host.ends_with(".nuget.org")
}

struct Handle(*mut std::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: a handle WinHTTP gave us, closed once.
            unsafe { windows_sys::Win32::Networking::WinHttp::WinHttpCloseHandle(self.0) };
        }
    }
}

/// GET `url` over HTTPS, giving `each` the bytes as they come with the whole
/// length where said; at most `limit` bytes. Redirects followed (HTTPS to
/// HTTPS), each only where it leads to one of the sources too.
fn http_get(url: &str, limit: u64, each: &mut dyn FnMut(&[u8], Option<u64>) -> Result<()>) -> Result<()> {
    web_get(url, limit, &allowed, each)
}

/// The most redirects followed for one address.
const HOPS: usize = 8;

/// [`http_get`] for the addresses `rule` lets through (2026-12-28, the
/// Marketplace asks the sites the player names). Every address on the way is
/// asked of `rule` before anything is sent to it.
pub(super) fn web_get(url: &str, limit: u64, rule: &dyn Fn(&str) -> bool, each: &mut dyn FnMut(&[u8], Option<u64>) -> Result<()>) -> Result<()> {
    let mut at = url.to_owned();
    for _ in 0..HOPS {
        ensure!(rule(&at), "not an address the launcher asks: {at}");
        match one_get(&at, limit, each)? {
            None => return Ok(()),
            Some(to) => at = super::market::join(&at, &to).with_context(|| format!("the download was sent elsewhere: {to}"))?,
        }
    }
    bail!("{url} was sent on too many times")
}

/// One request; where it is answered with another address, that.
fn one_get(url: &str, limit: u64, each: &mut dyn FnMut(&[u8], Option<u64>) -> Result<()>) -> Result<Option<String>> {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::Networking::WinHttp::*;
    let error = || {
        // SAFETY: no arguments.
        unsafe { GetLastError() }
    };
    let rest = url.strip_prefix("https://").context("not HTTPS")?;
    let (host, path) = rest.find('/').map_or((rest, "/"), |at| (&rest[..at], &rest[at..]));
    let wide = super::wide;
    let agent = wide(&format!("Mudskipper-Launcher/{}", env!("CARGO_PKG_VERSION")));
    // SAFETY: NUL-terminated texts; the system's proxy.
    let session = Handle(unsafe { WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, std::ptr::null(), std::ptr::null(), 0) });
    ensure!(!session.0.is_null(), "WinHTTP could not start (Windows error {})", error());
    // SAFETY: our session; milliseconds.
    unsafe { WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 60_000) };
    let host_w = wide(host);
    // SAFETY: our session and a NUL-terminated host.
    let connect = Handle(unsafe { WinHttpConnect(session.0, host_w.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0) });
    ensure!(!connect.0.is_null(), "{host} could not be reached (Windows error {})", error());
    let (verb, object) = (wide("GET"), wide(path));
    // SAFETY: our connection and NUL-terminated texts.
    let request = Handle(unsafe { WinHttpOpenRequest(connect.0, verb.as_ptr(), object.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), WINHTTP_FLAG_SECURE) });
    ensure!(!request.0.is_null(), "{host} could not be asked (Windows error {})", error());
    // (WinHTTP follows no redirect by itself: `web_get` asks its rule first.)
    let never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
    // SAFETY: our request; the value is ours and of the size said.
    let held = unsafe { WinHttpSetOption(request.0, WINHTTP_OPTION_REDIRECT_POLICY, (&raw const never).cast(), 4) };
    ensure!(held != 0, "{host} could not be asked (Windows error {})", error());
    // SAFETY: our request; no extra headers or body.
    let sent = unsafe { WinHttpSendRequest(request.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) != 0 && WinHttpReceiveResponse(request.0, std::ptr::null_mut()) != 0 };
    ensure!(sent, "{host} could not be reached (Windows error {})", error());
    let mut status = 0u32;
    let mut size = 4u32;
    // SAFETY: our request; the value and its size are ours.
    unsafe { WinHttpQueryHeaders(request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, std::ptr::null(), (&raw mut status).cast(), &mut size, std::ptr::null_mut()) };
    if matches!(status, 301 | 302 | 303 | 307 | 308) {
        let mut buffer = vec![0u16; 8192];
        let mut size = (buffer.len() * 2) as u32;
        // SAFETY: our request; the buffer and its size in bytes are ours.
        let said = unsafe { WinHttpQueryHeaders(request.0, WINHTTP_QUERY_LOCATION, std::ptr::null(), buffer.as_mut_ptr().cast(), &mut size, std::ptr::null_mut()) } != 0;
        ensure!(said, "{host} answered HTTP {status} without an address");
        return Ok(Some(String::from_utf16_lossy(&buffer[..(size as usize / 2).min(buffer.len())]).trim_end_matches('\0').to_owned()));
    }
    // (451 is what GitHub answers for a project it was made to block, 404 and 410 for one
    // that is gone: trying again does not help, and nothing on this PC is at fault.)
    ensure!(!matches!(status, 404 | 410 | 451), "{host} no longer has this file (HTTP {status}); everything else works without it");
    ensure!(status == 200, "{host} answered HTTP {status}");
    let mut length = 0u64;
    let mut size = 8u32;
    // SAFETY: as above.
    let said = unsafe { WinHttpQueryHeaders(request.0, WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64, std::ptr::null(), (&raw mut length).cast(), &mut size, std::ptr::null_mut()) } != 0;
    let length = said.then_some(length);
    if let Some(length) = length {
        ensure!(length <= limit, "{length} bytes is more than the {limit} allowed");
    }
    let mut bytes = vec![0u8; 256 << 10];
    let mut total = 0u64;
    loop {
        let mut read = 0u32;
        // SAFETY: our request and a buffer of that length.
        let ok = unsafe { WinHttpReadData(request.0, bytes.as_mut_ptr().cast(), bytes.len() as u32, &mut read) };
        ensure!(ok != 0, "the download broke off (Windows error {})", error());
        if read == 0 {
            break;
        }
        total += u64::from(read);
        ensure!(total <= limit, "more than the {limit} bytes allowed");
        each(&bytes[..read as usize], length)?;
    }
    if let Some(length) = length {
        ensure!(total == length, "the download was cut short ({total} of {length} bytes)");
    }
    Ok(None)
}

/// Opens the components folder in Explorer (made first).
pub(super) fn open_folder(window: HWND, dir: &Path) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let _ = std::fs::create_dir_all(dir);
    // SAFETY: NUL-terminated texts that live across the call.
    unsafe { ShellExecuteW(window, super::wide("open").as_ptr(), super::wide(&dir.to_string_lossy()).as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
}

/// Samples for the pictures (tests only).
#[cfg(test)]
pub(super) mod samples {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SHOWN: AtomicU32 = AtomicU32::new(0);
    static MAKER: Mutex<Option<Maker>> = Mutex::new(None);

    /// 0: the PC's own (no sample); 1: all verified; 2: some missing, one
    /// being installed, one failed; 3: still looking.
    pub(in crate::launcher) fn show(maker: Maker, n: u32) {
        SHOWN.store(n, Ordering::Relaxed);
        *MAKER.lock().unwrap() = Some(maker);
    }

    pub(super) fn shown() -> Option<View> {
        let n = SHOWN.load(Ordering::Relaxed);
        if n == 0 {
            return None;
        }
        view_of(MAKER.lock().unwrap().unwrap_or(Maker::NvidiaRtx), n)
    }

    /// The sample `n` for a card of `maker`'s, shown nowhere.
    pub(in crate::launcher) fn view_of(maker: Maker, n: u32) -> Option<View> {
        let (recommended, optional) = plan(maker);
        let built = |p: &'static Package, pack: &'static str| Row {
            id: p.id,
            title: p.title,
            detail: p.detail,
            status: Status::Verified,
            place: Place::BuiltIn(pack, Some(PathBuf::from("C:\\Users\\Player\\AppData\\Local\\mudskipper\\cmac-engine\\0123456789abcdef"))),
            missing: Vec::new(),
            mismatched: Vec::new(),
            uses: p.uses,
            job: None,
        };
        let folder = PathBuf::from("C:\\Users\\Player\\AppData\\Local\\mudskipper\\components");
        let away = |p: &'static Package, status: Status, job: Option<Job>| Row {
            status,
            place: Place::Folder(if p.folder.is_empty() { folder.clone() } else { folder.join(p.folder) }),
            missing: if status == Status::Missing { p.members.iter().map(|m| m.name).collect() } else { Vec::new() },
            job,
            ..built(p, "")
        };
        let mut v = View { known: n != 3, looking: n == 3, folder: folder.clone(), ..View::default() };
        if n == 3 {
            return Some(v);
        }
        v.recommended = recommended.iter().map(|p| built(p, if p.id.starts_with("dlss") { "dlss" } else if p.id == "fsr" { "fsr" } else { "cmac" })).collect();
        v.optional = optional.iter().map(|p| away(p, Status::Missing, None)).collect();
        if n == 2 {
            // (A card offered no optional ones, an AMD card's since
            // 2026-12-19: its recommended copy in a folder, so the sample
            // still shows Repair and Remove.)
            let none_optional = v.optional.is_empty();
            if let Some(first) = v.recommended.last_mut() {
                if none_optional && let Some(p) = package(first.id) {
                    *first = away(p, Status::NeedsRepair, None);
                }
                first.status = Status::NeedsRepair;
                first.mismatched = vec![first.title];
            }
            for (k, row) in v.optional.iter_mut().enumerate() {
                match k {
                    0 => (row.status, row.missing) = (Status::Verified, Vec::new()),
                    1 => row.job = Some(Job::Working(48 << 20, Some(120 << 20))),
                    2 => row.job = Some(Job::Failed("SHA-256 mismatch for nvngx_latewarp.dll".into())),
                    3 => row.job = Some(Job::Done(tf("launcher.parts.said.removed", &[&1]))),
                    _ => {}
                }
            }
        }
        Some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The components' own way to their files, with real ones: one sent on to
    /// another host, and one that is not there (2026-12-28). Run it by hand:
    /// `cargo test -p mudskipper over_the_net -- --ignored`.
    #[test]
    #[ignore = "asks the network"]
    fn a_component_is_fetched_over_the_net() {
        let get = |url: &str, limit: u64| {
            let (mut bytes, mut whole) = (Vec::new(), None);
            http_get(url, limit, &mut |chunk, all| {
                bytes.extend_from_slice(chunk);
                whole = all;
                Ok(())
            })
            .map(|()| (bytes, whole))
        };
        let zip = "https://github.com/libsdl-org/SDL/releases/download/release-3.4.20/SDL3-3.4.20-win32-x64.zip";
        let (bytes, whole) = get(zip, 64 << 20).unwrap();
        assert!(bytes.starts_with(b"PK") && whole.is_none_or(|all| all == bytes.len() as u64), "{} of {whole:?}", bytes.len());
        assert!(get(zip, 1000).is_err(), "more than was allowed");
        assert!(get("https://github.com/libsdl-org/SDL/releases/download/release-3.4.20/not-there.zip", 1 << 20).is_err());
        assert!(get("https://example.com/", 1 << 20).is_err(), "no source of the components");
    }

    /// A stored zip of `files` (method 0), as PKWARE's note has it.
    fn stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut dir = Vec::new();
        for (name, bytes) in files {
            let offset = out.len() as u32;
            let local = |v: &mut Vec<u8>, sig: u32| {
                v.extend_from_slice(&sig.to_le_bytes());
            };
            local(&mut out, 0x0403_4b50);
            out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(bytes);
            local(&mut dir, 0x0201_4b50);
            dir.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            dir.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            dir.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            dir.extend_from_slice(&(name.len() as u16).to_le_bytes());
            dir.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            dir.extend_from_slice(&offset.to_le_bytes());
            dir.extend_from_slice(name.as_bytes());
        }
        let at = out.len() as u32;
        out.extend_from_slice(&dir);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(dir.len() as u32).to_le_bytes());
        out.extend_from_slice(&at.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn a_zip_is_read_entry_by_entry() {
        let zip = stored_zip(&[("bin/x64/a.dll", b"first"), ("LICENSE.txt", b"second file")]);
        let mut cursor = std::io::Cursor::new(zip);
        let entries = zip_entries(&mut cursor).unwrap();
        assert_eq!(entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["bin/x64/a.dll", "LICENSE.txt"]);
        assert_eq!(zip_read(&mut cursor, &entries[1], 1 << 20).unwrap(), b"second file");
        assert!(zip_read(&mut cursor, &entries[1], 4).is_err(), "over the limit");
        assert!(zip_entries(&mut std::io::Cursor::new(b"not a zip at all, not at all".to_vec())).is_err());
    }

    /// (2026-12-22, the Benchmark page's scene tool.)
    #[test]
    fn a_whole_archive_stays_in_its_folder() {
        let dir = std::env::temp_dir().join(format!("mudskipper-unpack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        unpack(&mut std::io::Cursor::new(stored_zip(&[("a/b.txt", b"one"), ("a/c.txt", b"two")])), &dir).unwrap();
        assert_eq!(std::fs::read(dir.join("a").join("b.txt")).unwrap(), b"one");
        for bad in ["../x", "C:/x", "/x", "a/../../x"] {
            assert!(unpack(&mut std::io::Cursor::new(stored_zip(&[(bad, b"no")])), &dir).is_err(), "{bad}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// (2026-12-24, the Mods page's ZIP mods.) A ZIP is read whole, and one
    /// that is damaged or locked is refused.
    #[test]
    fn a_picked_zip_is_read_whole_or_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mod.zip");
        let files = vec![("a/one.ini".to_owned(), b"one".to_vec()), ("a/none.txt".to_owned(), Vec::new()), ("two.dat".to_owned(), b"two ".repeat(400))];
        crate::ziplogs::write_zip(&path, files.clone()).unwrap();
        assert_eq!(read_zip(&path).unwrap(), files);
        let whole = std::fs::read(&path).unwrap();
        // The first file's first byte: stored, so only its checksum tells.
        let mut bad = whole.clone();
        bad[30 + "a/one.ini".len()] ^= 1;
        std::fs::write(&path, &bad).unwrap();
        assert!(read_zip(&path).unwrap_err().to_string().contains("damaged"));
        let mut locked = whole;
        let at = locked.windows(4).position(|w| w == [0x50, 0x4b, 0x01, 0x02]).unwrap();
        locked[at + 8] |= 1;
        std::fs::write(&path, &locked).unwrap();
        assert!(read_zip(&path).unwrap_err().to_string().contains("password"));
        std::fs::write(&path, b"no archive").unwrap();
        assert!(read_zip(&path).is_err());
    }

    #[test]
    fn a_deflated_zip_entry_is_unpacked() {
        let data = b"deflated deflated deflated deflated deflated".repeat(40);
        let mut packed = vec![0u8; zlib_rs::compress_bound(data.len())];
        let config = zlib_rs::DeflateConfig { window_bits: -15, ..zlib_rs::DeflateConfig::new(6) };
        let (packed, rc) = zlib_rs::compress_slice(&mut packed, &data, config);
        assert_eq!(rc, zlib_rs::ReturnCode::Ok);
        let mut zip = stored_zip(&[("x.dll", packed)]);
        // Stored made deflated: its method and its size as unpacked.
        zip[8] = 8;
        let dir = zip.windows(4).position(|w| w == [0x50, 0x4b, 0x01, 0x02]).unwrap();
        zip[dir + 10] = 8;
        zip[dir + 24..dir + 28].copy_from_slice(&(data.len() as u32).to_le_bytes());
        let mut cursor = std::io::Cursor::new(zip);
        let entries = zip_entries(&mut cursor).unwrap();
        assert_eq!(zip_read(&mut cursor, &entries[0], 1 << 20).unwrap(), data);
    }

    #[test]
    fn sha256_is_windows_and_known() {
        assert_eq!(sha256_of(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(sha256_read(&b"abc"[..], 3).unwrap(), sha256_of(b"abc").unwrap());
        assert!(sha256_read(&b"abcd"[..], 3).is_err());
        assert!(verify("AB", "ab", "x").is_ok() && verify("ab", "cd", "x").is_err());
    }

    /// vodka's pins, every one SHA-256's length, from the sources vodka has.
    #[test]
    fn every_package_is_pinned_and_from_its_source() {
        for p in PACKAGES {
            for member in p.members {
                assert!(member.sha256.len() == 64 && member.sha256.bytes().all(|b| b.is_ascii_hexdigit()), "{} {}", p.id, member.name);
            }
            match &p.source {
                Source::Archive { url, pin } => {
                    assert!(allowed(url), "{url}");
                    assert!(pin.is_none_or(|pin| pin.len() == 64));
                }
                Source::Files { base } => assert!(allowed(base) && p.members.iter().all(|m| m.in_archive.is_empty())),
            }
        }
        assert!(!allowed("http://github.com/x") && !allowed("https://example.com/x"));
    }

    /// The plan: an RTX card's engine loads the Agility SDK, SDL3, DLSS and Ray Reconstruction;
    /// any other card's FidelityFX; NVIDIA's own are offered on NVIDIA alone.
    #[test]
    fn the_plan_follows_the_card() {
        let ids = |v: Vec<&Package>| v.iter().map(|p| p.id).collect::<Vec<_>>();
        let (rec, opt) = plan(Maker::NvidiaRtx);
        assert_eq!(ids(rec), ["agility", "sdl", "dlss", "dlss-rr"]);
        assert_eq!(opt.len(), PACKAGES.len() - 4);
        let (rec, opt) = plan(Maker::Amd);
        assert_eq!(ids(rec), ["fsr"]);
        assert!(opt.is_empty(), "Mudskipper's engine loads none of the optional ones");
        let (rec, opt) = plan(Maker::Other);
        assert_eq!(ids(rec), ["agility", "sdl", "fsr"]);
        assert_eq!(ids(opt), ["xess"]);
    }

    /// The components audit (2026-12-19): every optional component an engine
    /// can be told to load says where its switch is; only those no engine
    /// loads yet say so.
    #[test]
    fn each_loaded_component_says_where_its_switch_is() {
        for p in PACKAGES {
            let loaded = p.uses == Uses::Engine;
            // (DLSS Ray Reconstruction and Reflex 2 Frame Warp loaded by cmac since 2026-12-19.)
            assert!(loaded, "{}", p.id);
            assert_eq!(switch_place(p.id).is_some(), loaded && !matches!(p.id, "agility" | "sdl"), "{}", p.id);
        }
        let place = switch_place("mfg").unwrap();
        assert!(place.contains(t("launcher.mfg_unlocker.label")) && place.contains(t("look.tab.upscaling")), "{place}");
    }

    /// A component counts as installed where its program files are all in its
    /// folder (the INT8 runtime's in their subfolders).
    #[test]
    fn a_component_is_installed_with_all_its_programs() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(installed_in("dlss-int8", root.path()), None);
        let p = package("dlss-int8").unwrap();
        let dir = root.path().join("dlss-int8");
        for m in p.members.iter().filter(|m| m.name.ends_with(".dll")) {
            let file = member_path(&dir, m);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, b"x").unwrap();
        }
        assert_eq!(installed_in("dlss-int8", root.path()), Some(dir.clone()));
        std::fs::remove_file(dir.join("dlssg_sm86").join("backend").join("sm86_backend.dll")).unwrap();
        assert_eq!(installed_in("dlss-int8", root.path()), None);
        assert_eq!(installed_in("nothing", root.path()), None);
    }

    /// A component's row from its folder: missing, of another hash, verified;
    /// and removed again leaves another component's file in a shared folder.
    #[test]
    fn a_folder_component_is_verified_and_removed() {
        static ONE: [Member; 1] = [Member { name: "a.dll", in_archive: "", sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" }];
        static P: Package = Package { id: "t", title: "T", detail: "", folder: "x", source: Source::Files { base: "https://github.com/x" }, members: &ONE, nvidia: false, uses: Uses::Neither };
        let root = tempfile::tempdir().unwrap();
        let none: [(bool, Option<PathBuf>); 3] = Default::default();
        let at = |dir: &Path| row(&P, false, &Carried::new(), &none, dir, dir);
        assert_eq!(at(root.path()).status, Status::Missing);
        std::fs::create_dir_all(root.path().join("x")).unwrap();
        std::fs::write(root.path().join("x").join("a.dll"), b"abd").unwrap();
        assert_eq!(at(root.path()).status, Status::NeedsRepair);
        std::fs::write(root.path().join("x").join("a.dll"), b"abc").unwrap();
        assert_eq!(at(root.path()).status, Status::Verified);
        std::fs::write(root.path().join("x").join("other.dll"), b"o").unwrap();
        assert_eq!(uninstall(&P, &root.path().join("x")).unwrap(), 1);
        assert!(root.path().join("x").join("other.dll").is_file(), "another's file stays");
    }

    /// A component this program carries with the pinned hash is built in;
    /// its unpacked copy changed asks for a repair.
    #[test]
    fn a_carried_component_is_built_in() {
        let p = package("dlss").unwrap();
        let mut carried = Carried::new();
        carried.insert("nvngx_dlss.dll".into(), ("dlss", String::new(), p.members[0].sha256.to_owned()));
        let home = tempfile::tempdir().unwrap();
        let mut unpacked: [(bool, Option<PathBuf>); 3] = Default::default();
        let r = row(p, true, &carried, &unpacked, home.path(), home.path());
        assert_eq!((r.status, r.place), (Status::Verified, Place::BuiltIn("dlss", None)));
        unpacked[1] = (true, Some(home.path().to_path_buf()));
        std::fs::write(home.path().join("nvngx_dlss.dll"), b"changed").unwrap();
        assert_eq!(row(p, true, &carried, &unpacked, home.path(), home.path()).status, Status::NeedsRepair);
        // As optional, never taken for built in.
        assert!(matches!(row(p, false, &carried, &unpacked, home.path(), home.path()).place, Place::Folder(_)));
    }
}
