[CmdletBinding()]
param(
    [string]$ArchiveCache,
    [switch]$Multilingual
)
$ErrorActionPreference = 'Stop'
if ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64') { throw 'The speech pack requires x64 Windows.' }
$root = Join-Path $env:LOCALAPPDATA 'Freefall\speech'
$stage = Join-Path $root ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $stage -Force | Out-Null
$base = 'https://github.com/k2-fsa/sherpa-onnx/releases/download'
$runtime = 'sherpa-onnx-v2.0.4-win-x64-shared-MT-Release-lib'
$zipformer = 'sherpa-onnx-streaming-zipformer-en-2023-06-26'
$kokoro = 'kokoro-int8-multi-lang-v1_0'
$nemotron = 'sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-160ms-int8-2026-06-11'
$wake = 'sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01'
$wakeSuffix = 'epoch-12-avg-2-chunk-16-left-64.int8.onnx'
$zipSuffix = 'epoch-99-avg-1-chunk-16-left-128.int8.onnx'

function Install-Component($Name, $Tag, $Asset, $Hash, $Files, $Subdir = '') {
    $target = Join-Path $root $Name
    if (Test-Path -LiteralPath $target) {
        foreach ($file in $Files.Keys) {
            if (!(Test-Path -LiteralPath (Join-Path $target $file) -PathType Leaf)) {
                throw "Incomplete speech component in $target. Move the directory out of the speech pack and retry."
            }
        }
        Write-Host "$Name already installed."
        return
    }
    $archive = Join-Path $stage "$Asset.tar.bz2"
    $cached = if ($ArchiveCache) { Join-Path $ArchiveCache "$Asset.tar.bz2" }
    if ($cached -and (Test-Path -LiteralPath $cached -PathType Leaf)) {
        $archive = $cached
    } else {
        Write-Host "Downloading $Asset"
        curl.exe --fail --location --silent --show-error --retry 2 --output $archive "$base/$Tag/$Asset.tar.bz2"
        if ($LASTEXITCODE) { throw "Download failed for $Asset." }
    }
    if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $Hash) {
        throw "Checksum mismatch for $Asset."
    }
    tar.exe -xf $archive -C $stage
    if ($LASTEXITCODE) { throw "Extraction failed for $Asset." }
    $source = Join-Path $stage $Asset
    if ($Subdir) { $source = Join-Path $source $Subdir }
    $prepared = New-Item -ItemType Directory -Path (Join-Path $stage $Name)
    foreach ($file in $Files.Keys) {
        Move-Item -LiteralPath (Join-Path $source $Files[$file]) -Destination (Join-Path $prepared.FullName $file)
    }
    if ($Name -eq 'wake') {
        # SentencePiece tokens for HEY JARVIS from the pinned archive's BPE model.
        $boundary = [char]0x2581
        [IO.File]::WriteAllText((Join-Path $prepared.FullName 'keywords.txt'), "${boundary}HE Y ${boundary}JA R VI S" + [Environment]::NewLine)
    }
    Move-Item -LiteralPath $prepared.FullName -Destination $target
    Write-Host "Installed $Name."
}

try {
    Install-Component runtime v2.0.4 $runtime '895a0160132486804490370626028fc97eac9c2fa3fcf6284b838ebbe4d15050' @{
        'sherpa-onnx-c-api.dll'='sherpa-onnx-c-api.dll'
        'onnxruntime.dll'='onnxruntime.dll'
        'onnxruntime_providers_shared.dll'='onnxruntime_providers_shared.dll'
    } lib
    Install-Component zipformer asr-models $zipformer '639e25b578e9e997131402199419c13a941f8e4e198e2da1ce57dbf5cf401282' @{
        'encoder.onnx'="encoder-$zipSuffix"; 'decoder.onnx'="decoder-$zipSuffix"; 'joiner.onnx'="joiner-$zipSuffix"
        'tokens.txt'='tokens.txt'; 'README.md'='README.md'
    }
    Install-Component kokoro tts-models $kokoro '72c347230107ef8a31098ec4d468a605244beef5f1ed00db97efa13518800653' @{
        'model.onnx'='model.int8.onnx'; 'voices.bin'='voices.bin'; 'tokens.txt'='tokens.txt'
        'lexicon-gb-en.txt'='lexicon-gb-en.txt'; 'LICENSE'='LICENSE'; 'README.md'='README.md'
    }
    Install-Component wake kws-models $wake 'f170013b4716e41b62b9bfd809687c207cef798ef9bc6534d524e17af9b6561a' @{
        'encoder.onnx'="encoder-$wakeSuffix"; 'decoder.onnx'="decoder-$wakeSuffix"; 'joiner.onnx'="joiner-$wakeSuffix"
        'tokens.txt'='tokens.txt'; 'README.md'='README.md'
    }
    if ($Multilingual) {
        Install-Component nemotron asr-models $nemotron 'a81909a1780d84cff16d73c15e13e67d9d81d8839faf14870d507d8499f7a61a' @{
            'encoder.onnx'='encoder.int8.onnx'; 'decoder.onnx'='decoder.int8.onnx'; 'joiner.onnx'='joiner.int8.onnx'
            'tokens.txt'='tokens.txt'; 'README.md'='README.md'
        }
    }
} finally {
    $resolved = Get-Item -LiteralPath $stage
    if ($resolved.Parent.FullName -eq (Get-Item -LiteralPath $root).FullName -and $resolved.Name -match '^[0-9a-f]{32}$') {
        Remove-Item -LiteralPath $resolved.FullName -Recurse -Force
    }
}
