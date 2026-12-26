# Development-only. Uses a generated AAC signal and a temporary app profile.
$ErrorActionPreference = 'Stop'
$audio = Join-Path ([IO.Path]::GetTempPath()) ("pearlite-{0}.m4a" -f [Guid]::NewGuid())
$previous = $env:PEARLITE_TEST_AUDIO
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    & ffmpeg -hide_banner -loglevel error -f lavfi -i 'sine=frequency=357:duration=12:sample_rate=44100' -af 'volume=0.01' -c:a aac -movflags +faststart $audio
    if ($LASTEXITCODE -ne 0) { throw 'Could not generate AAC fixture.' }
    $env:PEARLITE_TEST_AUDIO = ([Uri]$audio).AbsoluteUri
    foreach ($test in @('native_audio', 'window_queue')) {
        & cargo test --locked --lib $test -- --ignored --nocapture
        if ($LASTEXITCODE -ne 0) { throw "Failed $test" }
    }
} finally {
    $env:PEARLITE_TEST_AUDIO = $previous
    if (Test-Path -LiteralPath $audio) { Remove-Item -LiteralPath $audio }
    Pop-Location
}
