# Runs tests.js against worker.js in Edge without a window (it is on every PC with Windows, and nothing has to be installed). Nothing goes over the
# network: the channel and the database are made up in the tests.
$ErrorActionPreference = 'Stop'
$work = Join-Path ([IO.Path]::GetTempPath()) "mudskipper-report-tests-$PID"
[void][IO.Directory]::CreateDirectory($work)
try {
    $utf8 = New-Object Text.UTF8Encoding $false
    $worker = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'worker.js')).Replace('export default {', 'const worker = {').Replace('export function', 'function')
    $tests = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'tests.js'))
    # (Edge's own clock for the page runs ahead of what the page waits for: a timer that comes again and again holds it back.)
    $end = 'setInterval(() => {}, 1); const out = document.querySelector("pre"); tests((at) => { out.textContent = `RESULT stopped after: ${at}`; }).then((t) => { out.textContent = `RESULT ${t}`; }, (e) => { out.textContent = `RESULT broken: ${e.stack}`; });'
    [IO.File]::WriteAllText("$work\tests.html", "<!doctype html><meta charset=utf-8><pre>RESULT nothing ran</pre><script>onerror = (m, _, line) => { document.querySelector(`"pre`").textContent = `"RESULT broken: `" + m + `" in line `" + line; };</script><script>`n$worker`n$tests`n$end`n</script>", $utf8)
    $edge = @("${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe", "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $edge) { throw 'Edge is not here' }
    $page = 'file:///' + "$work\tests.html".Replace('\', '/')
    $run = Start-Process $edge -PassThru -Wait -WindowStyle Hidden -RedirectStandardOutput "$work\out.html" -RedirectStandardError "$work\err.txt" `
        -ArgumentList '--headless=new', '--disable-gpu', '--no-first-run', '--disable-extensions', "--user-data-dir=`"$work\profile`"", '--virtual-time-budget=20000', '--dump-dom', "`"$page`""
    $found = [regex]::Match([IO.File]::ReadAllText("$work\out.html", $utf8), '(?s)RESULT (.*?)</pre>')
    $said = if ($found.Success) { [Net.WebUtility]::HtmlDecode($found.Groups[1].Value) } else { "nothing came back (Edge ended with $($run.ExitCode))" }
    $said
    if ($said -notmatch '^\d+ passed, 0 failed') { exit 1 }
}
finally {
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
