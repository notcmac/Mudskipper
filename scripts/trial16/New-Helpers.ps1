# 2026-12-17. Preserve the local 1.6 selector, offline test and component
# helper as source. Generate only in a new directory outside the checkout.
# Four independent repository names come from their stable GitHub IDs
# or from the previous kit. Package versions and digests stay fixed.
[CmdletBinding(DefaultParameterSetName='Offline')]
param(
    [Parameter(Mandatory)][string]$Destination,
    [Parameter(Mandatory, ParameterSetName='Offline')][string]$ExistingCatalogue,
    [Parameter(Mandatory, ParameterSetName='Lookup')][switch]$ResolveRepositories,
    [string]$Repository = (Get-Location).Path
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath $Repository).Path
$target = [IO.Path]::GetFullPath($Destination)
if ((Test-Path -LiteralPath $target) -or $target.StartsWith($root + '\', [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Choose a new directory outside the repository.'
}
$details = Join-Path $target 'Build-details'
$icon = Join-Path $root 'apps\mudskipper\assets\mudskipper.ico'
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$encoding = New-Object System.Text.UTF8Encoding($false)
function Write-TrialSource([string]$Name,[string]$Text) {
    [IO.File]::WriteAllText((Join-Path $details $Name), ($Text -replace "\r\n","`n") + "`n", $encoding)
}

$catalogue = @'
// 2026-12-17. vodka v0.7.7 runtimes.rs 6a4f304 (GPL-3.0-or-later). Menyoo SHA-256 from the v4.3.1 release.
internal partial class Components {
  static readonly Package[] Catalogue = {
    new Package("agility", "Direct3D 12 Agility SDK 1.620.2", "https://api.nuget.org/v3-flatcontainer/microsoft.direct3d.d3d12/1.620.2/microsoft.direct3d.d3d12.1.620.2.nupkg", "",
      new Part("D3D12Core.dll", "build/native/bin/x64/D3D12Core.dll", "70a6d47d335b4a15180544c01a35b84474522a369dc582d85fe057313a3aeaa0"),
      new Part("LICENSE.txt", "LICENSE.txt", "c30b054818f141f016901bbb6260069bed3bdb0ee30bbad52f389258ec1a50af")),
    new Package("sdl", "SDL3 3.4.20", "https://github.com/libsdl-org/SDL/releases/download/release-3.4.20/SDL3-3.4.20-win32-x64.zip", "",
      new Part("SDL3.dll", "SDL3.dll", "66844f10251cc1c10619ed5d8e4e3224f564900ee6d69ba87d63de782addae40"),
      new Part("sdl3-license.txt", "LICENSE.txt", "1c040b8271b37e5076359f8fd54240e371114112924d2df81ef87c7d6a1dfdfd")),
    new Package("dlss", "NVIDIA DLSS 310.9.16", "https://github.com/NVIDIA/DLSS/raw/9981c6350dc58c0ce21f024fd65e31e851c31689/lib/Windows_x86_64/rel", "",
      new Part("nvngx_dlss.dll", "", "d00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e")),
    new Package("dlss-rr", "NVIDIA DLSS Ray Reconstruction 310.9.16", "https://github.com/NVIDIA/DLSS/raw/9981c6350dc58c0ce21f024fd65e31e851c31689/lib/Windows_x86_64/rel", "",
      new Part("nvngx_dlssd.dll", "", "b49435ae346f227feafe7bbe937d88277ea0ee7323975ec06488f377fdb46cee")),
    new Package("dlss-nr", "DLSS 5 Neural Rendering 310.9.16 (RTX 50, NVIDIA-signed)", "https://github.com/PROJECT-1356886213/releases/download/NR-v0.10.11/dlss-unlocked-standalone-NR-v0.10.11.zip", "ccdaeed76f8a1cf4247909b11635b79aa23a727012a7baf867c8b4796f7488e4",
      new Part("nvngx_dlssnr.dll", "OptiScaler/streamline/nvngx_dlssnr.dll", "2bc19bc09a7b89dd44f73e2ac0108fcc586e2154bdd0830f242f4f040e28789f")),
    new Package("dlss-nr-compat", "DLSS 5 Neural Rendering 310.9.16 (RTX 20/30/40, unsigned openNR)", "https://github.com/PROJECT-1356886213/releases/download/NR-v0.10.11/dlss-unlocked-standalone-NR-v0.10.11.zip", "ccdaeed76f8a1cf4247909b11635b79aa23a727012a7baf867c8b4796f7488e4",
      new Part("nvngx_dlssnr.dll", "nvngx_dlssnr.dll", "cdfa6c1ec784867182164c7836f324f087b5c9f374d0c9fe46f54999feabf3ed")),
    new Package("dlss-int8", "DLSS INT8 Accelerator 0.4.3-bugfix2", "https://github.com/PROJECT-1360432710/releases/download/0.4.3-bugfix2/dlssg-release-0.4.3-bugfix2-x64.zip", "032735c063d372d52961ca4583d449fa2f800be74d5d6373da3ee9b574bc0860",
      new Part("dlssg_sm86.dll", "version.dll", "898190fe1521027cd6b3a2a881a2558a993be7dbf9c94ec90c6128e36f634a56"),
      new Part("dlssg_sm86/backend/sm86_backend.dll", "dlssg_sm86/backend/sm86_backend.dll", "2e73ff16db16cf75bd9aecfdbe918520c112db4595572602bab0be311e472fdb"),
      new Part("dlssg_sm86/kernels/fg_kernels.dll", "dlssg_sm86/kernels/fg_kernels.dll", "1b98a185873edefbfac0fbc2874b1da85289b84c963d340f87c7cc5e7eaff7b3"),
      new Part("dlssg_sm86/runtime/nvngx_dlssg.dll", "dlssg_sm86/runtime/nvngx_dlssg.dll", "cadee1aa6db3907babdc3285da2aebc4553d92b89c38ba3eae8abd8bba1bea72"),
      new Part("dlssg_sm86/sr/nvngx_dlss.dll", "dlssg_sm86/sr/nvngx_dlss.dll", "858ccff96360c3098db9264cd6f13d04a027e09b6ce7ad5bbc297570e824b4f2"),
      new Part("dlssg_sm86/sr/sr_kernels.dll", "dlssg_sm86/sr/sr_kernels.dll", "da77fb2ee39137145545511b68a179c85942b32615ddc615dcc4807a9c48801c"),
      new Part("dlssg_sm86/rr/nvngx_dlssd.dll", "dlssg_sm86/rr/nvngx_dlssd.dll", "8be37e0da7a04852a84e45315f7d231ca59a3c3c71f6b4ea9680e883966b3cbf"),
      new Part("dlssg_sm86/rr/rr_kernels.dll", "dlssg_sm86/rr/rr_kernels.dll", "66450c1e516c8341323adb95eb4b872b8165ee6bec0edc0c7919368c94d4cc7a"),
      new Part("THIRD_PARTY_NOTICES.txt", "THIRD_PARTY_NOTICES.txt", "4963071aad4988b4b2323a35eb36ae0fbb23faba3d50be03cf0d85313f5206b9")),
    new Package("fsr", "AMD FidelityFX 2.4.0", "https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/raw/7539ae8b6568ad29ed78a753404351daf3b5cca7/Kits/FidelityFX/signedbin", "",
      new Part("amd_fidelityfx_loader_dx12.dll", "", "e2191d3c0828be45eb8affd4e3ec0378f2293adc345b772a7170edcf3b021ecb"),
      new Part("amd_fidelityfx_upscaler_dx12.dll", "", "aad4fccccb29084a655f9a4f9f613bd22c8c03fb4a0f8840148cc6543b4ccace"),
      new Part("amd_fidelityfx_framegeneration_dx12.dll", "", "e6843252f58b0341a0d80f6a20bc0d840643ee95bc48c22cac08745344577bb6")),
    new Package("xess", "Intel XeSS 3.0.2", "https://github.com/intel/xess/releases/download/v3.0.2/XeSS_SDK_3.0.2.zip", "88b8a373f30e33f3558a77a93e634f11b8132fc3047ea1a8edeead32b8471990",
      new Part("libxess.dll", "bin/libxess.dll", "251659dd84a3e84de67c886a4186e01f3eca49b00641906fe38bb6b807e5d5b7"),
      new Part("libxess_fg.dll", "bin/libxess_fg.dll", "ec5e0c65e075570c6ede72618bb666d0be0c2e10b2ea9762c0fe8cb8e375ab27"),
      new Part("libxell.dll", "bin/libxell.dll", "d2030dcd694fda8f2ec7e044b13e6db8f0b56d4ba9113a5efad334e3f3ded8c7"),
      new Part("LICENSE.txt", "LICENSE.txt", "784be42c39a4a4d03cf85d88e15e59d75828fca773ce45b8dbfffbd7eaf208df")),
    new Package("streamline", "NVIDIA Streamline 2.14.16", "https://github.com/NVIDIA-RTX/Streamline/releases/download/v2.14.16/streamline-sdk-v2.14.16.zip", "32041e51db0cab709a271b72a352281b690c2abbd669a827809401a5dd23956b",
      new Part("sl.interposer.dll", "bin/x64/sl.interposer.dll", "b1d7395aebd7b9722841d64dcf7433680020b6a8e421f851c16d5ba0c2182edf"),
      new Part("sl.common.dll", "bin/x64/sl.common.dll", "38eea3b4209afc455636ea372b5933d65fcc13becec6c84d101dcfc4d8648f75"),
      new Part("sl.dlss_g.dll", "bin/x64/sl.dlss_g.dll", "3ed9538df724993bea8a050195a6a78b9c8c8a566d5b05ade477aab3c390e90f"),
      new Part("sl.reflex.dll", "bin/x64/sl.reflex.dll", "443577e869352436ff7ec8f4d9c90418d3e95368436ce219261e0f4f07a38122"),
      new Part("sl.pcl.dll", "bin/x64/sl.pcl.dll", "5698c38e722318681f215c9fe68e45b9bedd51378acc699d8eee26e961e57770"),
      new Part("nvngx_dlssg.dll", "bin/x64/nvngx_dlssg.dll", "8d59d49b36410dd6b62fef2503a5871d347415bd85d943fa0848563a95dd50c7")),
    new Package("mfg", "Universal MFG-Unlocker 1.7.3", "https://github.com/PROJECT-1350762381/releases/download/v1.7.3/MFGUnlocker-v1.7.3.zip", "004a22747fd00aa0ea906b5d9a6f2f7ef35578631b7f3849da73cba811cd1222",
      new Part("MFGUnlocker.dll", "MFGUnlocker.dll", "ae31d1d40ad47c017e7a61c94b40ee828475ebc544bf4a84711c70b7fa46db7c")),
    new Package("menyoo", "Menyoo DX12 4.3.1 (closed source)", "https://github.com/PROJECT-1475033909/releases/download/v4.3.1/Menyoo-DX12-v4.3.1-Windows-x64.zip", "",
      new Part("Menyoo-DX12-v4.3.1-Windows-x64.zip", "", "b10c54a61245d25622aab6ddca90e62f3e88004e08f414527b92a77dfb0a797e")),
    new Package("online", "Menyoo Online 4.3.1 (closed source)", "https://github.com/PROJECT-1475033909/releases/download/v4.3.1/Menyoo-Online-v4.3.1-Windows-x64.zip", "",
      new Part("Menyoo-Online-v4.3.1-Windows-x64.zip", "", "5512cfadbf68fe0ea3b8ec5f10790f4f7c41eaa818b06962148deb73894fca09")),
  };
}
'@

# 2026-12-17. Only copy a validated repository slug. Never evaluate text
# from a previous build or a remote response. The full catalog is pinned too.
$projects = @{
    '1350762381' = 'MFG-Unlocker'
    '1475033909' = 'menyoo-dx12'
    '1360432710' = 'dlssg_for_sm86'
    '1356886213' = 'dlss-unlocked'
}
if (!$ResolveRepositories) {
    $previous = [IO.File]::ReadAllText((Resolve-Path -LiteralPath $ExistingCatalogue).Path)
}
foreach ($id in $projects.Keys) {
    $name = $projects[$id]
    if ($ResolveRepositories) {
        $slug = & gh.exe api "repositories/$id" --jq .full_name
        if ($LASTEXITCODE -ne 0) { throw "Cannot resolve repository $id." }
    } else {
        $slug = [regex]::Match($previous, ('https://github.com/([A-Za-z0-9-]+/' + [regex]::Escape($name) + ')/')).Groups[1].Value
    }
    if ($slug -cnotmatch ('^[A-Za-z0-9-]+/' + [regex]::Escape($name) + '$')) { throw "Unexpected source for $id." }
    $catalogue = $catalogue.Replace("PROJECT-$id", $slug)
}
$null = New-Item -ItemType Directory -Path $details -Force
Write-TrialSource 'Catalogue.cs' $catalogue
if ((Get-FileHash -LiteralPath "$details\Catalogue.cs" -Algorithm SHA256).Hash -ne '51B815D4E80DA8DFE3B5A5F6FB191761B426F60CEA1AE141365AC04681872F39') {
    throw 'The catalogue differs from the reviewed version. Check upstream for a renamed or transferred project.'
}

Write-TrialSource 'Trial.cs' @'
// Local NVIDIA 1.6 trial selector, 2026-12-17. Only change the launched process.
// No profile imports, patches, runtime downloads or game discovery here.
// 2026-12-17. Rewritten from ours/Trial.cs of 2026-12-16 for the 1.6 trials.
// Mode names come from ours/trial16.rs plus r16-bundles as requested by the owner.
// No code from reference/ is used here.
using System;
using System.Collections.Specialized;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Diagnostics;
using System.Security.Cryptography;

class Trial {
    const string Key = "MUD_NV_TRIAL";

    class Choice {
        public readonly int Id;
        public readonly string Mode;
        public readonly string Label;
        public Choice(int id, string mode, string label) { Id = id; Mode = mode; Label = label; }
    }

    // 2026-12-17. One table of number, mode and label replaces the parallel
    // Modes and Labels arrays with null gaps. Why, a label could drift away
    // from its mode, which is how stale Rev 9 labels survived. Case, every 1.6
    // trial in ours/trial16.rs plus r16-bundles gets one fixed number. 1, 2, 3
    // and 9 follow the owner's mapping, the rest follow the trial16.rs order.
    static readonly Choice[] Choices = {
        new Choice(0, "", "Ordinary launch with saved settings"),
        new Choice(1, "r16-control", "Control, comparable with Rev 9, GI corrected"),
        new Choice(2, "r16-queue", "Queue, Reflex off and three buffers"),
        new Choice(3, "r16-best", "Combined trial, start here. Performance unmeasured"),
        new Choice(4, "r16-inline", "Required work inline"),
        new Choice(5, "r16-staged", "Reuse staged buffer descriptors"),
        new Choice(6, "r16-memory", "Slab heaps, binding trim and small card pools"),
        new Choice(7, "r16-reflections", "Keep compute and overlap, skip pass splits"),
        new Choice(8, "r16-feed", "Shorter feed wait"),
        new Choice(9, "r16-trace", "Trace of 3, not for scores"),
        new Choice(10, "r16-driver", "Driver warm-up"),
        new Choice(11, "r16-resident", "Keep graphics pipelines resident"),
        new Choice(12, "r16-direct", "Direct command lists without deferral"),
        new Choice(13, "r16-gi", "Translate GI"),
        new Choice(14, "r16-signals", "Translate signals"),
        new Choice(15, "r16-lighting", "Translate lighting"),
        new Choice(16, "r16-geometry", "Translate geometry"),
        new Choice(17, "r16-shadows", "Translate shadows"),
        new Choice(18, "r16-tables", "Reuse transient buffer tables"),
        new Choice(19, "r16-compact", "Compact prebuilt ray tracing data"),
        new Choice(20, "r16-workers", "Trial core and background worker layout"),
        new Choice(21, "r16-bundles", "Reuse packed tables within a live list"),
    };

    // 2026-12-17. Independent copy of the modes accepted by profile() in
    // ours/trial16.rs plus r16-bundles. Why, --check compares it with the table
    // above so a missing, extra or misspelled mode fails before handoff.
    // Case, the launcher returns no profile for an unknown mode.
    static readonly string[] Expected = {
        "r16-control", "r16-queue", "r16-inline", "r16-staged", "r16-memory",
        "r16-reflections", "r16-feed", "r16-driver", "r16-resident", "r16-direct",
        "r16-gi", "r16-signals", "r16-lighting", "r16-geometry", "r16-shadows",
        "r16-tables", "r16-compact", "r16-workers", "r16-best", "r16-trace",
        "r16-bundles"
    };

    // 2026-12-17. Easiest option first. The short first view is 3, 1, 2, 0
    // and then 9 for tracing. A lists everything with the same four on top.
    // Why, the owner wants one obvious choice and the rest out of the way.
    static readonly int[] Top = { 3, 1, 2, 0 };
    static readonly int[] FirstView = { 3, 1, 2, 0, 9 };
    static int[] AllView() {
        return Top.Concat(Choices.Select(c => c.Id).Except(Top).OrderBy(i => i)).ToArray();
    }

    static Choice Find(int id) { return Choices.FirstOrDefault(c => c.Id == id); }

    // 2026-12-17. Strict digits only, so "+3" or "3.0" do not start a trial.
    // Why, the old Int32.TryParse accepted signs. Case, a mistyped entry exits.
    static int Parse(string input) {
        int id;
        string s = (input ?? "").Trim();
        if (!Int32.TryParse(s, NumberStyles.None, CultureInfo.InvariantCulture, out id) || Find(id) == null) return -1;
        return id;
    }
    static bool IsAll(string input) {
        return String.Equals((input ?? "").Trim(), "a", StringComparison.OrdinalIgnoreCase);
    }

    // 2026-12-17. The new mudskipper.exe sits right next to Trial.exe and the
    // hash file stays Build-details\launcher.sha256. Why, the owner moved the
    // build alongside the selector. Case, desktop folder discovery is gone.
    // Hash check kept from ours/Trial.cs of 2026-12-16.
    static string Resolve() {
        string dir = AppDomain.CurrentDomain.BaseDirectory;
        string file = Path.Combine(dir, "mudskipper.exe");
        if (!File.Exists(file))
            throw new Exception("Expected mudskipper.exe next to Trial.exe.");
        string stamp = File.ReadAllText(Path.Combine(dir, "Build-details", "launcher.sha256")).Trim();
        using (var stream = File.OpenRead(file))
        using (var digest = SHA256.Create()) {
            var got = BitConverter.ToString(digest.ComputeHash(stream)).Replace("-", "");
            if (!String.Equals(got, stamp, StringComparison.OrdinalIgnoreCase))
                throw new Exception("This copy differs from the verified trial. Start it directly if the change was intentional.");
        }
        return file;
    }

    // 2026-12-17. The mode is written only into the child environment. Why,
    // no persistent or selector-wide change. Case, an inherited stale value
    // is always removed and 0 launches with no trial at all.
    static void SetMode(StringDictionary env, string mode) {
        env.Remove(Key);
        if (mode.Length > 0) env[Key] = mode;
    }
    static ProcessStartInfo Prepare(string file, string mode) {
        var p = new ProcessStartInfo(file) { UseShellExecute = false, WorkingDirectory = Path.GetDirectoryName(file) };
        SetMode(p.EnvironmentVariables, mode);
        return p;
    }

    static int passed;
    static void Require(bool ok, string what) {
        if (!ok) throw new Exception("Check failed, " + what + ".");
        ++passed;
    }

    // 2026-12-17. Focused tests run by --check without launching anything.
    // Why, the owner reviews the mapping before handoff. Case, mapping
    // integrity, views, labels, input parsing and the child environment.
    static int SelfTest(string file) {
        passed = 0;
        Require(Choices.Select(c => c.Id).Distinct().Count() == Choices.Length, "duplicate number");
        Require(Choices.Select(c => c.Mode).Distinct().Count() == Choices.Length, "duplicate mode");
        Require(Choices.All(c => c.Id >= 0 && c.Mode != null && !String.IsNullOrEmpty(c.Label)), "empty entry");
        Require(Find(0).Mode == "" && Find(1).Mode == "r16-control" && Find(2).Mode == "r16-queue" &&
            Find(3).Mode == "r16-best" && Find(9).Mode == "r16-trace", "pinned numbers");
        Require(Expected.Length == Choices.Length - 1 && Expected.Distinct().Count() == Expected.Length &&
            Expected.All(m => Choices.Count(c => c.Mode == m) == 1), "modes differ from trial16.rs plus r16-bundles");
        Require(Choices.All(c => c.Id == 0 || c.Mode.StartsWith("r16-", StringComparison.Ordinal)), "stale mode");

        Require(Find(1).Label.Contains("GI corrected") && Find(3).Label.Contains("unmeasured") &&
            Find(9).Label.Contains("not for scores"), "key labels");
        Require(Choices.All(c => c.Label.Length <= 60 && c.Label.IndexOf(';') < 0 && c.Label.IndexOf(':') < 0), "label style");

        Require(FirstView.SequenceEqual(new[] { 3, 1, 2, 0, 9 }) && FirstView.All(i => Find(i) != null), "first view");
        var all = AllView();
        Require(all.Length == Choices.Length && all.Distinct().Count() == all.Length &&
            all.Take(Top.Length).SequenceEqual(Top), "full view");

        Require(Parse("3") == 3 && Parse(" 1 ") == 1 && Parse("0") == 0 && Parse("9") == 9 && Parse("21") == 21, "valid input");
        Require(Parse(null) == -1 && Parse("") == -1 && Parse("22") == -1 && Parse("-1") == -1 &&
            Parse("+3") == -1 && Parse("3.0") == -1 && Parse("r16-best") == -1 && Parse("a") == -1, "invalid input");
        Require(IsAll("a") && IsAll(" A ") && !IsAll("all") && !IsAll(null), "A for all");

        var env = new StringDictionary();
        env[Key] = "r9-open";
        SetMode(env, "");
        Require(!env.ContainsKey(Key), "ordinary removes an inherited trial");
        SetMode(env, "r16-best");
        Require(env[Key] == "r16-best", "trial replaces the value");

        string before = Environment.GetEnvironmentVariable(Key);
        foreach (var c in Choices) {
            var p = Prepare(file, c.Mode);
            Require(p.FileName == file && p.WorkingDirectory == Path.GetDirectoryName(file) && !p.UseShellExecute &&
                (p.EnvironmentVariables[Key] ?? "") == c.Mode, "child setup for " + c.Id);
        }
        Require(Environment.GetEnvironmentVariable(Key) == before, "selector environment unchanged");
        return passed;
    }

    static void Show(int[] ids) {
        foreach (int i in ids) Console.WriteLine("  {0,2}   {1}", i, Find(i).Label);
    }

    static int Main(string[] args) {
        bool check = args.Length == 1 && args[0] == "--check";
        if (args.Length != 0 && !check) {
            Console.Error.WriteLine("Use no arguments, or --check to test without launching.");
            return 2;
        }
        try {
            if (check) {
                // 2026-12-17. Tests first, then the hash. Nothing is started.
                int n = SelfTest(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "mudskipper.exe"));
                Resolve();
                Console.WriteLine("Passed {0} checks and the hash for {1} choices without starting the launcher.", n, Choices.Length);
                return 0;
            }
            var file = Resolve();
            // 2026-12-17. Console text for 1.6. Why, no stale Rev 9 wording and
            // option 3 no longer uses Streamline Reflex. Source ours/trial16.rs.
            Console.Title = "Mudskipper NVIDIA 1.6";
            Console.WriteLine("MUDSKIPPER     NVIDIA 1.6     17 DEC 2026\n");
            Console.WriteLine("Choose 3 and click Play. Drive the same route for about five minutes.\n");
            Show(FirstView);
            Console.WriteLine("\nConnect the controller before Play. Use your usual route and settings.");
            Console.WriteLine("Trials request uncapped FPS, Quality K and sharpening 0.2. Options 2, 3 and 9 turn Reflex off.");
            Console.WriteLine("Frame generation, VSync and overlay off. Check for overrides in Extra.\n");
            Console.Write("Enter a number, A for all trials, or Enter to exit > ");
            string input = Console.ReadLine();
            if (IsAll(input)) {
                Console.WriteLine("\nAll trials. Compare each one with 1.\n");
                Show(AllView());
                Console.Write("\nEnter a number or press Enter to exit > ");
                input = Console.ReadLine();
            }
            int id = Parse(input);
            if (id < 0) return 0;
            if (Process.GetProcessesByName("cmac").Length + Process.GetProcessesByName("mudskipper").Length +
                Process.GetProcessesByName("vodka").Length > 0) throw new Exception("Close the other launcher or engine first.");
            Process.Start(Prepare(file, Find(id).Mode));
            return 0;
        } catch(Exception e) {
            Console.Error.WriteLine(e.Message);
            if (!check) {Console.WriteLine("Press Enter to close."); Console.ReadLine();}
            return 1;
        }
    }
}
'@

Write-TrialSource 'Components.cs' @'
// 2026-12-17. Ready Check for local trial packages. Pins and member paths
// from vodka 0.7.7 runtimes.rs, GPL-3.0-or-later. Explicit selection only.
// Install to a separate version directory. Nothing here loads downloaded code.
using System;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Net;
using System.Drawing;
using System.Security.Cryptography;
using System.Windows.Forms;
using System.Threading.Tasks;
using System.Diagnostics;
using System.Collections.Generic;

internal class Part {
    internal readonly string Name, Entry, Digest;
    public Part(string name,string entry,string digest){ Name=name; Entry=entry; Digest=digest; }
}
internal class Package {
    internal readonly string Id,Title,Url,Pin;
    internal readonly Part[] Files;
    internal bool Required {get {return Id=="agility"||Id=="sdl"||Id=="dlss"||Id=="streamline";}}
    public Package(string id,string title,string url,string pin,params Part[] files){
        Id=id; Title=title; Url=url; Pin=pin; Files=files;
    }
    public override string ToString(){return (Required?"Included    ":"Optional    ")+Title;}
}
internal partial class Components: Form {
    static readonly string Root=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"mudskipper","components","1.6");
    static string Hash(string path) {
        using(var file=File.OpenRead(path)) using(var sha=SHA256.Create())
            return BitConverter.ToString(sha.ComputeHash(file)).Replace("-","").ToLowerInvariant();
    }
    static string PathFor(string dir, string name){
        var file=Path.GetFullPath(Path.Combine(dir,name));
        if(Path.IsPathRooted(name)||name.Contains(":")||!file.StartsWith(Path.GetFullPath(dir)+Path.DirectorySeparatorChar,StringComparison.OrdinalIgnoreCase))
            throw new InvalidDataException("Invalid package path");
        return file;
    }
    static void Copy(Stream input,string path,long limit) {
        Directory.CreateDirectory(Path.GetDirectoryName(path));
        var b=new byte[131072]; int n;
        using(var output=new FileStream(path,FileMode.CreateNew,FileAccess.Write,FileShare.None))
            while((n=input.Read(b,0,b.Length))>0) {
                if((limit-=n)<0)throw new InvalidDataException("Size limit exceeded");
                output.Write(b,0,n);
            }
    }
    static void Download(string url,string path,long max){
        var req=(HttpWebRequest)WebRequest.Create(url);
        req.UserAgent="Mudskipper/1.6";req.Timeout=60000;req.ReadWriteTimeout=60000;
        using(var resp=(HttpWebResponse)req.GetResponse()) {
            if(resp.ResponseUri.Scheme!="https"||resp.StatusCode!=HttpStatusCode.OK||resp.ContentLength>max)
                throw new InvalidDataException("Unexpected response from source");
            using(var src=resp.GetResponseStream()) Copy(src,path,max);
        }
    }
    static bool Verified(Package pkg,string dir){
        return pkg.Files.All(f=>File.Exists(PathFor(dir,f.Name)) && Hash(PathFor(dir,f.Name))==f.Digest);
    }
    static void Install(Package pkg) {
        var dest=PathFor(Root,pkg.Id);
        if(Directory.Exists(dest)){
            if(!Verified(pkg,dest))throw new InvalidDataException("Files changed. Move the old folder aside first.");
            return;
        }
        var tmp=PathFor(Root,"stage-"+Guid.NewGuid().ToString("N"));
        var data=Path.Combine(tmp,"data");
        Directory.CreateDirectory(tmp);
        try {
            if(pkg.Files[0].Entry.Length==0){
                foreach(var f in pkg.Files)
                    Download(f.Name.EndsWith(".zip")?pkg.Url:pkg.Url+"/"+f.Name, PathFor(data,f.Name),192L<<20);
            } else {
                var archive=Path.Combine(tmp,"package.zip");
                Download(pkg.Url,archive,pkg.Id.StartsWith("dlss-nr")?745405590L:512L<<20);
                if(pkg.Pin!=""&&Hash(archive)!=pkg.Pin)throw new InvalidDataException("Archive digest mismatch");
                using(var zip=ZipFile.OpenRead(archive)) foreach(var f in pkg.Files){
                    var entry=zip.Entries.Single(x=>x.FullName.Replace('\\','/')==f.Entry);
                    using(var src=entry.Open())Copy(src,PathFor(data,f.Name),pkg.Id.StartsWith("dlss-nr")?276162560L:192L<<20);
                }
            }
            if(!Verified(pkg,data))throw new InvalidDataException("Member digest mismatch");
            Directory.Move(data,dest);
        } finally {
            // Only our random scratch directory under the versioned component store.
            if(Directory.Exists(tmp))Directory.Delete(tmp,true);
        }
    }
    readonly ListBox list=new ListBox();
    readonly Label state=new Label();
    readonly Button get=new Button(),folder=new Button();
    bool busy;
    Package Current {get{return (Package)list.SelectedItem;}}
    void Selection(){
        var x=Current;if(x==null)return;
        get.Enabled=!busy;
        get.Text=x.Required?"Get verified copy":"Get package";
        string info=x.Required?"Already supplied in this NVIDIA trial. A new copy stays separate.":
            x.Id=="online"||x.Id=="menyoo"?"Closed source. Contains network or graphics code. Saved as a ZIP only.":
            x.Id=="dlss-nr-compat"||x.Id=="mfg"||x.Id=="dlss-int8"?"Third-party compatibility code. May be unsigned or unsupported. Review before use.":
            "Optional runtime. Requires renderer support for this feature.";
        state.Text=info+Environment.NewLine+(Directory.Exists(PathFor(Root,x.Id))?"Stored locally. Select Get to check all files.":"Downloads stay isolated. No automatic activation.");
    }
    async void Fetch(object sender,EventArgs e){
        if(busy)return;
        var pkg=Current;busy=true;list.Enabled=get.Enabled=false;
        state.Text="Getting "+pkg.Title+Environment.NewLine+"Checking SHA-256 for each file before saving.";
        try{await Task.Run(()=>Install(pkg));state.Text="Verified "+pkg.Title+Environment.NewLine+"Saved in the "+pkg.Id+" folder. No active files changed.";}
        catch(Exception ex){state.Text="Package unavailable. "+ex.Message;}
        finally{busy=false;list.Enabled=get.Enabled=true;}
    }
    Components(){
        Text="Mudskipper  /  Ready Check";StartPosition=FormStartPosition.CenterScreen;
        AutoScaleMode=AutoScaleMode.Dpi;Font=new Font("Segoe UI",10.5f);
        BackColor=Color.FromArgb(30,21,38);ForeColor=Color.WhiteSmoke;ClientSize=new Size(780,570);
        MinimumSize=new Size(720,580);
        var label=new Label{Text="COMPONENTS",Font=new Font("Bahnschrift",19),ForeColor=Color.FromArgb(238,175,219)};
        label.SetBounds(24,18,690,45);Controls.Add(label);
        list.SetBounds(24,71,732,335);list.BorderStyle=BorderStyle.None;list.BackColor=Color.FromArgb(49,36,61);
        list.ForeColor=ForeColor;list.Anchor=AnchorStyles.Left|AnchorStyles.Right|AnchorStyles.Top|AnchorStyles.Bottom;
        list.IntegralHeight=false;list.HorizontalScrollbar=true;list.Items.AddRange(Catalogue);Controls.Add(list);
        state.SetBounds(24,420,732,70);state.Anchor=AnchorStyles.Bottom|AnchorStyles.Left|AnchorStyles.Right;Controls.Add(state);
        folder.Text="Open folder";folder.SetBounds(24,497,155,48);get.SetBounds(554,497,202,48);
        foreach(var b in new[]{folder,get}){
            b.FlatStyle=FlatStyle.Flat;b.BackColor=Color.FromArgb(82,52,96);
            b.Anchor=AnchorStyles.Bottom|(b==get?AnchorStyles.Right:AnchorStyles.Left);Controls.Add(b);
        }
        list.SelectedIndexChanged+=(s,e)=>Selection();list.SelectedIndex=0;
        folder.Click+=(s,e)=>{Directory.CreateDirectory(Root);Process.Start(new ProcessStartInfo(Root){UseShellExecute=true});};
        get.Click+=Fetch;FormClosing+=(s,e)=>{if(busy)e.Cancel=true;};
    }
    [STAThread] static int Main(string[] args){
        if(args.Length==1&&args[0]=="--check"){
            if(Catalogue.Length!=13||Catalogue.Select(x=>x.Id).Distinct().Count()!=13)return 1;
            foreach(var p in Catalogue){
                if(!p.Url.StartsWith("https://")||p.Files.Length==0||p.Id=="dlss-latewarp")return 2;
                foreach(var f in p.Files){PathFor(Root,f.Name);if(f.Digest.Length!=64||!f.Digest.All(Uri.IsHexDigit))return 3;}
            }
            try{PathFor(Root,@"..\outside");return 4;}catch(InvalidDataException){}
            return 0;
        }
        ServicePointManager.SecurityProtocol=SecurityProtocolType.Tls12;
        Application.EnableVisualStyles();Application.Run(new Components());return 0;
    }
}
'@

Write-TrialSource 'Verify-components.cs' @'
// 2026-12-17. Exercise the exact package helper's private IO boundaries offline.
// No network request, new process, native module or live store is used.
using System;
using System.IO;
using System.Reflection;
using System.Linq;
using System.Collections;
using System.Text;
class Verify {
    static Type manager;
    static int checks=0;
    static void Check(bool value,string label){if(!value)throw new Exception(label);checks++;}
    static object Field(object o,string name){return o.GetType().GetField(name,BindingFlags.NonPublic|BindingFlags.Instance).GetValue(o);}
    static object Call(string method,params object[] args){return manager.GetMethod(method,BindingFlags.NonPublic|BindingFlags.Static).Invoke(null,args);}
    static void Reject(string method,params object[] args){
        try{Call(method,args);}
        catch(TargetInvocationException ex){if(ex.InnerException is InvalidDataException || ex.InnerException is IOException || ex.InnerException is NotSupportedException){checks++;return;}throw;}
        throw new Exception("accepted bad "+method);
    }
    static void Main(string[] args){
        manager=Assembly.LoadFrom(args[0]).GetType("Components",true);
        var root=Path.GetFullPath(args[1]);
        var dll=Path.GetFullPath(args[2]);
        var catalog=(Array)manager.GetField("Catalogue",BindingFlags.NonPublic|BindingFlags.Static).GetValue(null);
        Check(catalog.Length==13,"catalog");
        var tmp=Directory.CreateDirectory(Path.Combine(Path.GetTempPath(),"mud-qa-"+Guid.NewGuid().ToString("N"))).FullName;
        try{
            int bundled=0;
            foreach(object p in catalog) {
                var id=(string)Field(p,"Id");
                Check(id!="dlss-latewarp","removed");
                Check(((string)Field(p,"Url")).StartsWith("https://"),"source");
                var pin=(string)Field(p,"Pin");
                Check(pin.Length==0 || (pin.Length==64 && pin.All(Uri.IsHexDigit)),"zip digest");
                foreach(object f in (Array)Field(p,"Files")){
                    var name=(string)Field(f,"Name");
                    var item=(string)Call("PathFor",tmp,name);
                    Check(item.StartsWith(tmp+Path.DirectorySeparatorChar),"destination");
                    if(!name.EndsWith(".dll"))continue;
                    var loc=id=="agility"?Path.Combine(dll,"D3D12"):id=="sdl"?dll:(id=="dlss"||id=="streamline")?root:null;
                    if(loc==null)continue;
                    Check((string)Call("Hash",Path.Combine(loc,name))==(string)Field(f,"Digest"),"bundled digest "+name);
                    bundled++;
                }
                if(id=="dlss"){
                    Check(!(bool)Call("Verified",p,tmp),"missing");
                    var test=Path.Combine(tmp,"nvngx_dlss.dll");
                    File.WriteAllText(test,"bad file");
                    Check(!(bool)Call("Verified",p,tmp),"tampered");
                    File.Copy(Path.Combine(root,"nvngx_dlss.dll"),test,true);
                    Check((bool)Call("Verified",p,tmp),"good bytes");
                }
            }
            Check(bundled==9,"9 files");
            foreach(string path in new[]{@"..\bad","sub/../../bad", @"C:\other", "\\\\invalid\\folder", "s:bogus", "f.dll:stream"})Reject("PathFor",tmp,path);
            var contents=Encoding.ASCII.GetBytes("abcdefgh");
            var good=Path.Combine(tmp,"bounded");
            Call("Copy",new MemoryStream(contents),good,8L);
            Check(File.ReadAllBytes(good).SequenceEqual(contents),"copy");
            Reject("Copy",new MemoryStream(contents),good,8L);
            Reject("Copy",new MemoryStream(contents),Path.Combine(tmp,"too-large"),7L);
            Console.WriteLine("{0} offline checks passed, {1} embedded runtime DLL digests match",checks,bundled);
        }finally{Directory.Delete(tmp,true);}
    }
}
'@

& $csc /nologo /target:exe /codepage:65001 /optimize+ /platform:x64 /win32icon:"$icon" /out:"$target\Trial.exe" "$details\Trial.cs"
if ($LASTEXITCODE -ne 0) { throw 'Selector compilation failed.' }
& $csc /nologo /target:winexe /codepage:65001 /optimize+ /platform:x64 /win32icon:"$icon" /out:"$target\Components.exe" /reference:System.IO.Compression.dll /reference:System.IO.Compression.FileSystem.dll "$details\Components.cs" "$details\Catalogue.cs"
if ($LASTEXITCODE -ne 0) { throw 'Component manager compilation failed.' }
& $csc /nologo /target:exe /codepage:65001 /platform:x64 /out:"$details\Verify-components.exe" "$details\Verify-components.cs"
if ($LASTEXITCODE -ne 0) { throw 'Component checks failed to compile.' }
$test = Start-Process -FilePath "$target\Components.exe" -ArgumentList '--check' -WindowStyle Hidden -Wait -PassThru
if ($test.ExitCode -ne 0) { throw 'Catalog self-test failed.' }
& "$details\Verify-components.exe" "$target\Components.exe" "$root\dlss" "$root\nvidia\cmac\target\release"
if ($LASTEXITCODE -ne 0) { throw 'Bundled component verification failed.' }
