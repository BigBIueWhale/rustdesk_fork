# scripts/build-windows.ps1 -- Windows x86_64 .exe/.msi build (R-B7/B9, sec12.2).
#
# Runs inside the nested disposable Windows 11 guest. The guest has no network
# during compilation; provision-windows-vm.sh stages the complete offline inputs.
#
# One mode, the good one (R-B9): assert the EXACT pinned versions, then abort; fail
# loud; no fallbacks. NOT run as part of "fork creation".
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# --- Pins (the Windows subset of scripts/pins.env, kept in sync) -------------
$RUST_VERSION    = '1.75'
$FLUTTER_VERSION = '3.47.9'
$LLVM_VERSION    = '15.0.6'
$LLVM_RC_EXE     = 'C:\Program Files\LLVM\bin\llvm-rc.exe'
$LLVM_READOBJ_EXE = 'C:\Program Files\LLVM\bin\llvm-readobj.exe'
$LLVM_RC_SHA256  = 'f1c4e01ae6214be7e1326e6290ee96b3cd7d36e690f400a16b5e33ad3aa36f29'
$PYTHON_VERSION  = '3.11.9'
$PYTHON_EXE      = 'C:\Program Files\Python311\python.exe'
$OLEFILE_SHA256  = '543c7da2a7adadf21214938bb79c83ea12b473a4b6ee4ad4bf854e7715e13d1f'
$WIX_VERSION     = '4.0.5'
$WIX_AUTHOR_CERT_SHA256 = '0DB368BC1A5A9E19CC9E036B490B7C4A4D3DFB941C0781B4F22F218BE0B54986'
$WIX_REPOSITORY_CERT_SHA256 = '5A2901D6ADA3D18260B9C6DFE2133C95D74B9EEF6AE0E5DC334C8454D1477DF4'
$WIX_PACKAGES = @(
    [PSCustomObject]@{
        Name = 'wixtoolset.firewall.wixext.4.0.5.nupkg'
        Size = [Int64]330923
        Sha256 = 'd722cd6d5d262736fc9220fa1d287147c244fd5c2b21065bf192935d8e45d8e3'
    },
    [PSCustomObject]@{
        Name = 'wixtoolset.heat.4.0.5.nupkg'
        Size = [Int64]5018595
        Sha256 = '6c137c6a7d6b724169ff47832d080bf75009f24cda656d5644585031ebbe66d8'
    },
    [PSCustomObject]@{
        Name = 'wixtoolset.netfx.wixext.4.0.5.nupkg'
        Size = [Int64]1577895
        Sha256 = 'e09e0e121c482cba3e77521f83f9820f232dd0ab65199f66398efdef3f7b2e46'
    },
    [PSCustomObject]@{
        Name = 'wixtoolset.sdk.4.0.5.nupkg'
        Size = [Int64]18626823
        Sha256 = '917009bef10f430ee72c4401f70ffcb36562a53f41ea027b8dcacba5e9886a6f'
    },
    [PSCustomObject]@{
        Name = 'wixtoolset.ui.wixext.4.0.5.nupkg'
        Size = [Int64]793813
        Sha256 = '313cc0a9b2c2e90661a6ab56f46a08ce551ed64673cbef95ceab6508690147a1'
    },
    [PSCustomObject]@{
        Name = 'wixtoolset.util.wixext.4.0.5.nupkg'
        Size = [Int64]891963
        Sha256 = 'b63e40584d3b5ceb23607586ad720ae0288bad2c8699a0a07cd3260591d1292e'
    }
)
$SRC = $env:RUSTDESK_SOURCE_ROOT
$script:OFFLINE = $null
$VCPKG_BASELINE = '120deac3062162151622ca4860575a33844ba10b'
$LIBVPX_SOURCE_REF = 'v1.15.2'
$LIBVPX_SOURCE_SHA512 = '824fe8719e4115ec359ae0642f5e1cea051d458f09eb8c24d60858cf082f66e411215e23228173ab154044bafbdfbb2d93b589bb726f55b233939b91f928aae0'
$LIBVPX_FIX_COMMIT = 'd5f35ac8d93cba7f7a3f7ddb8f9dc8bd28f785e1'
$LIBVPX_PATCH_SHA512 = '2980e0504e207047d55e6c98dcc55c2a3c06315b4ec04d59c42d786657e03ba0e1c73a0718ac6635990aac25fc642b204a1d56e13501ce2bd9625996ad0310d8'
$LIBYUV_COMMIT = '0faf8dd0e004520a61a603a4d2996d5ecc80dc3f'
$LIBYUV_SHA512 = 'be6b343ab6c62e8f2d1571fedf25f5facbf7cd7fe8e1cc4949dab7549ad15f962c91ea43bf567785e54382d7689514f6b66d61bd56b3f38ba54ef51c5fd0da9b'

function Die($msg) { Write-Error "[harness:FATAL] $msg"; exit 1 }
function Assert-Version($expect, $actual, $what) {
    # $actual may be a MULTI-LINE command capture: `flutter --version` and `clang --version` return a PSObject[]
    # of lines. `-notmatch` over an array returns the non-matching ELEMENTS (a truthy list), so the check tripped
    # even though one line carries the version (rustc's single-line output happened to pass). Flatten first.
    $actual = ($actual | Out-String)
    if ($actual -notmatch [regex]::Escape($expect)) {
        Die "$what version mismatch: expected '$expect', got '$actual' -- pin from pins.env, do not upgrade in place"
    }
    Write-Host "[harness] $what OK: $expect"
}

function Get-OrdinaryPathItem([string]$Path, [bool]$RequireLeaf) {
    $full = [IO.Path]::GetFullPath($Path)
    if ($full -cne $Path) { Die "path is not canonical: $Path" }
    $root = [IO.Path]::GetPathRoot($full)
    if ([string]::IsNullOrEmpty($root)) { Die "path has no volume root: $Path" }
    $current = $root
    foreach ($component in @($full.Substring($root.Length) -split '\\' | Where-Object { $_.Length -gt 0 })) {
        $current = Join-Path $current $component
        if (-not (Test-Path -LiteralPath $current)) { Die "path component is absent: $current" }
        $item = Get-Item -LiteralPath $current -Force
        if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
            Die "path traverses a reparse point: $current"
        }
    }
    $result = Get-Item -LiteralPath $full -Force
    if ($RequireLeaf -and $result.PSIsContainer) { Die "path is not a file: $Path" }
    if (-not $RequireLeaf -and -not $result.PSIsContainer) { Die "path is not a directory: $Path" }
    return $result
}

function Invoke-BoundedNativeProcess {
    param(
        [string]$Path,
        [string[]]$ArgumentList,
        [string]$WorkingDirectory,
        [int]$TimeoutSeconds,
        [string]$Description
    )
    $executable = (Get-OrdinaryPathItem ([IO.Path]::GetFullPath($Path)) $true).FullName
    $working = (Get-OrdinaryPathItem ([IO.Path]::GetFullPath($WorkingDirectory)) $false).FullName
    if ($TimeoutSeconds -lt 1 -or $TimeoutSeconds -gt 1800) {
        Die "$Description timeout is outside the build bound"
    }
    foreach ($argument in $ArgumentList) {
        if ($null -eq $argument -or $argument.Length -eq 0 -or
            $argument.IndexOfAny([char[]]@(0, 9, 10, 13, 32, 34)) -ge 0) {
            Die "$Description contains an argument that requires ambiguous command-line quoting"
        }
    }
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $executable
    $start.Arguments = $ArgumentList -join ' '
    $start.WorkingDirectory = $working
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $process = [Diagnostics.Process]::new()
    $process.StartInfo = $start
    $timedOut = $false
    $taskkillExit = $null
    $exitCode = $null
    try {
        if (-not $process.Start()) { Die "$Description did not start" }
        if (-not $process.WaitForExit($TimeoutSeconds * 1000)) {
            $timedOut = $true
            $taskkill = Join-Path $env:SystemRoot 'System32\taskkill.exe'
            [void](Get-OrdinaryPathItem $taskkill $true)
            & $taskkill /PID ([string]$process.Id) /T /F
            $taskkillExit = $LASTEXITCODE
            if (-not $process.WaitForExit(10000)) {
                $process.Kill()
                [void]$process.WaitForExit(10000)
            }
        } else {
            $exitCode = [int]$process.ExitCode
        }
    } finally {
        $process.Dispose()
    }
    if ($timedOut) {
        Die "$Description exceeded its ${TimeoutSeconds}-second deadline (taskkill exit=$taskkillExit)"
    }
    return $exitCode
}

function Assert-WixPackageSource([string]$Path) {
    [void](Get-OrdinaryPathItem $Path $false)
    $actual = @(Get-ChildItem -LiteralPath $Path -Force | Sort-Object -Property Name)
    if ($actual.Count -ne $WIX_PACKAGES.Count) {
        Die "WiX local-package source contains $($actual.Count) entries, expected exactly $($WIX_PACKAGES.Count)"
    }
    for ($index = 0; $index -lt $WIX_PACKAGES.Count; $index++) {
        $expected = $WIX_PACKAGES[$index]
        $entry = $actual[$index]
        if ($entry.Name -cne $expected.Name) {
            Die "WiX local-package source inventory differs at entry ${index}: expected $($expected.Name), got $($entry.Name)"
        }
        if ($entry.PSIsContainer -or
            ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
            Die "WiX local-package source entry is not an ordinary file: $($entry.FullName)"
        }
        $ordinary = Get-OrdinaryPathItem $entry.FullName $true
        if ($ordinary.Length -ne $expected.Size) {
            Die "WiX local-package source entry size mismatch: $($expected.Name)"
        }
        $digest = (Get-FileHash -LiteralPath $ordinary.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($digest -cne $expected.Sha256) {
            Die "WiX local-package source entry SHA-256 mismatch: $($expected.Name)"
        }
    }
}

function Assert-WixGlobalPackages([string]$Path) {
    [void](Get-OrdinaryPathItem $Path $false)
    $expectedIds = @(
        $WIX_PACKAGES |
            ForEach-Object { $_.Name.Substring(0, $_.Name.Length - ".${WIX_VERSION}.nupkg".Length) } |
            Sort-Object
    )
    $actual = @(Get-ChildItem -LiteralPath $Path -Force | Sort-Object -Property Name)
    if ($actual.Count -ne $expectedIds.Count) {
        Die "fresh WiX global-packages directory contains $($actual.Count) package IDs, expected exactly $($expectedIds.Count)"
    }
    for ($index = 0; $index -lt $expectedIds.Count; $index++) {
        if (-not $actual[$index].PSIsContainer -or
            ($actual[$index].Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0 -or
            $actual[$index].Name -cne $expectedIds[$index]) {
            Die "fresh WiX global-packages inventory differs at package ID entry $index"
        }
    }
    foreach ($package in $WIX_PACKAGES) {
        $packageId = $package.Name.Substring(0, $package.Name.Length - ".${WIX_VERSION}.nupkg".Length)
        $idRoot = Join-Path $Path $packageId
        [void](Get-OrdinaryPathItem $idRoot $false)
        $versions = @(Get-ChildItem -LiteralPath $idRoot -Force)
        if ($versions.Count -ne 1 -or -not $versions[0].PSIsContainer -or
            ($versions[0].Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0 -or
            $versions[0].Name -cne $WIX_VERSION) {
            Die "fresh WiX global-packages entry is not the one exact $WIX_VERSION version: $packageId"
        }
        $versionRoot = $versions[0].FullName
        foreach ($metadataName in @('.nupkg.metadata', "$packageId.nuspec", "$packageId.$WIX_VERSION.nupkg", "$packageId.$WIX_VERSION.nupkg.sha512")) {
            $metadata = Get-OrdinaryPathItem (Join-Path $versionRoot $metadataName) $true
            if ($metadata.Length -le 0) {
                Die "fresh WiX global-packages entry is incomplete: $packageId/$metadataName"
            }
        }
        $cachedPackage = Get-OrdinaryPathItem (Join-Path $versionRoot "$packageId.$WIX_VERSION.nupkg") $true
        if ($cachedPackage.Length -ne $package.Size -or
            (Get-FileHash -LiteralPath $cachedPackage.FullName -Algorithm SHA256).Hash.ToLowerInvariant() -cne $package.Sha256) {
            Die "fresh WiX global-packages package bytes differ from the pinned local source: $packageId"
        }
    }
}

function Get-JsonInt64([object]$Value, [string]$Description) {
    if ($null -eq $Value -or -not ($Value -is [int] -or $Value -is [long])) {
        throw "$Description is not a JSON integer"
    }
    return [Int64]$Value
}

function Assert-PowerShellSourceParsing {
    foreach ($relative in @(
        'scripts\run-build.ps1',
        'scripts\build-windows.ps1',
        'scripts\windows-installed-service-probe.ps1',
        'scripts\windows-full-peer-presentation-controller.ps1',
        'scripts\windows-full-peer-presentation-fixture.ps1',
        'scripts\flutter-presentation-probe-windows-focus-sink.ps1'
    )) {
        $path = Join-Path $SRC $relative
        $tokens = $null
        $errors = $null
        $ast = [Management.Automation.Language.Parser]::ParseFile($path, [ref]$tokens, [ref]$errors)
        if ($null -eq $ast -or $errors.Count -ne 0) {
            $messages = @($errors | ForEach-Object { $_.Message }) -join '; '
            Die "PowerShell 5.1 source parse failed for ${relative}: $messages"
        }
    }
}

function Read-MsiRows($Database, [string]$Sql, [string[]]$Kinds) {
    $view = $null
    $viewClosed = $false
    $rows = New-Object 'System.Collections.Generic.List[object]'
    try {
        $view = $Database.GetType().InvokeMember(
            'OpenView',
            [System.Reflection.BindingFlags]::InvokeMethod,
            $null,
            $Database,
            @($Sql)
        )
        [void]$view.GetType().InvokeMember(
            'Execute',
            [System.Reflection.BindingFlags]::InvokeMethod,
            $null,
            $view,
            @()
        )
        while ($true) {
            $record = $view.GetType().InvokeMember(
                'Fetch',
                [System.Reflection.BindingFlags]::InvokeMethod,
                $null,
                $view,
                @()
            )
            if ($null -eq $record) { break }
            try {
                $values = [object[]]::new($Kinds.Count)
                for ($index = 0; $index -lt $Kinds.Count; $index++) {
                    $kind = $Kinds[$index]
                    $member = if ($kind -ceq 'integer') { 'IntegerData' } elseif ($kind -ceq 'string') { 'StringData' } else { throw "unknown MSI field kind: $kind" }
                    $value = $record.GetType().InvokeMember(
                        $member,
                        [System.Reflection.BindingFlags]::GetProperty,
                        $null,
                        $record,
                        @($index + 1)
                    )
                    if ($kind -ceq 'integer') {
                        if ($null -eq $value -or -not ($value -is [int] -or $value -is [long]) -or
                            [Int64]$value -eq [Int32]::MinValue) {
                            throw "MSI query returned a null or non-integral value at field $($index + 1)"
                        }
                    } elseif ($value -isnot [string]) {
                        throw "MSI query returned a non-string value at field $($index + 1)"
                    }
                    $values[$index] = $value
                }
                [void]$rows.Add([PSCustomObject]@{ Values = $values })
            } finally {
                [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($record)
            }
        }
        [void]$view.GetType().InvokeMember(
            'Close',
            [System.Reflection.BindingFlags]::InvokeMethod,
            $null,
            $view,
            @()
        )
        $viewClosed = $true
    } finally {
        if ($null -ne $view) {
            if (-not $viewClosed) {
                try {
                    [void]$view.GetType().InvokeMember('Close', [System.Reflection.BindingFlags]::InvokeMethod, $null, $view, @())
                } catch {
                    [Console]::Error.WriteLine("MSI VIEW CLEANUP FAILURE: $($_.Exception.Message)")
                }
            }
            [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($view)
        }
    }
    return $rows.ToArray()
}

function Get-MsiStreamSha256($Database, [string]$Name, [Int64]$ExpectedSize) {
    if ($Name -cnotmatch '^[A-Za-z_][A-Za-z0-9_.]{0,61}$' -or $ExpectedSize -le 0) {
        Die 'MSI embedded cabinet stream name or expected size is invalid'
    }
    $view = $null
    $record = $null
    $sha = [Security.Cryptography.SHA256]::Create()
    $viewClosed = $false
    try {
        $sql = "SELECT ``Data`` FROM ``_Streams`` WHERE ``Name`` = '$Name'"
        $view = $Database.GetType().InvokeMember(
            'OpenView',
            [System.Reflection.BindingFlags]::InvokeMethod,
            $null,
            $Database,
            @($sql)
        )
        [void]$view.GetType().InvokeMember('Execute', [System.Reflection.BindingFlags]::InvokeMethod, $null, $view, @())
        $record = $view.GetType().InvokeMember('Fetch', [System.Reflection.BindingFlags]::InvokeMethod, $null, $view, @())
        if ($null -eq $record) { Die "MSI embedded cabinet stream is absent: $Name" }
        $sizeValue = $record.GetType().InvokeMember(
            'DataSize',
            [System.Reflection.BindingFlags]::GetProperty,
            $null,
            $record,
            @(1)
        )
        if ($null -eq $sizeValue -or -not ($sizeValue -is [int] -or $sizeValue -is [long])) {
            throw 'MSI embedded cabinet stream size is not an integer'
        }
        $size = [Int64]$sizeValue
        if ($size -ne $ExpectedSize) { Die "MSI embedded cabinet stream size is $size, expected $ExpectedSize" }
        $encoding = [Text.Encoding]::GetEncoding(
            28591,
            [Text.EncoderFallback]::ExceptionFallback,
            [Text.DecoderFallback]::ExceptionFallback
        )
        $remaining = $size
        while ($remaining -gt 0) {
            $count = [Math]::Min([Int64](1024 * 1024), $remaining)
            $chunk = $record.GetType().InvokeMember(
                'ReadStream',
                [System.Reflection.BindingFlags]::InvokeMethod,
                $null,
                $record,
                @(1, [int]$count, 1)
            )
            if ($chunk -isnot [string]) { throw 'MSI embedded cabinet stream returned a non-string chunk' }
            $bytes = $encoding.GetBytes($chunk)
            if ($bytes.Length -le 0 -or $bytes.Length -gt $remaining) {
                Die 'MSI embedded cabinet stream returned an invalid chunk length'
            }
            [void]$sha.TransformBlock($bytes, 0, $bytes.Length, $bytes, 0)
            $remaining -= $bytes.Length
        }
        $extra = $record.GetType().InvokeMember(
            'ReadStream',
            [System.Reflection.BindingFlags]::InvokeMethod,
            $null,
            $record,
            @(1, 1, 1)
        )
        if ($null -ne $extra) {
            if ($extra -isnot [string]) { throw 'MSI embedded cabinet stream returned an invalid EOF result' }
            if ($extra.Length -ne 0) { Die 'MSI embedded cabinet stream exceeds its declared size' }
        }
        $second = $view.GetType().InvokeMember('Fetch', [System.Reflection.BindingFlags]::InvokeMethod, $null, $view, @())
        if ($null -ne $second) {
            [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($second)
            Die "MSI embedded cabinet stream is duplicated: $Name"
        }
        [void]$sha.TransformFinalBlock([byte[]]::new(0), 0, 0)
        $digest = (($sha.Hash | ForEach-Object { $_.ToString('x2') }) -join '')
        [void]$view.GetType().InvokeMember('Close', [System.Reflection.BindingFlags]::InvokeMethod, $null, $view, @())
        $viewClosed = $true
        return $digest
    } finally {
        if ($null -ne $record) { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($record) }
        if ($null -ne $view) {
            if (-not $viewClosed) {
                try {
                    [void]$view.GetType().InvokeMember('Close', [System.Reflection.BindingFlags]::InvokeMethod, $null, $view, @())
                } catch {
                    [Console]::Error.WriteLine("MSI VIEW CLEANUP FAILURE: $($_.Exception.Message)")
                }
            }
            [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($view)
        }
        $sha.Dispose()
    }
}

function Assert-PythonToolchain {
    if (-not (Test-Path -LiteralPath $PYTHON_EXE -PathType Leaf)) {
        Die "pinned Python executable is absent: $PYTHON_EXE"
    }
    $pythonItem = Get-OrdinaryPathItem $PYTHON_EXE $true
    $pythonDirectory = Split-Path -Parent $PYTHON_EXE
    $python3 = Join-Path $pythonDirectory 'python3.exe'
    if (-not (Test-Path -LiteralPath $python3 -PathType Leaf)) { Die 'pinned Python python3.exe companion is absent' }
    $python3Item = Get-OrdinaryPathItem $python3 $true
    if ((Get-FileHash -LiteralPath $pythonItem.FullName -Algorithm SHA256).Hash -cne
        (Get-FileHash -LiteralPath $python3Item.FullName -Algorithm SHA256).Hash) {
        Die 'pinned Python executables are not byte-identical'
    }
    $env:PATH = "$pythonDirectory;$env:PATH"
    foreach ($commandName in @('python.exe', 'python3.exe')) {
        $command = Get-Command $commandName -CommandType Application -ErrorAction Stop | Select-Object -First 1
        $expected = if ($commandName -ceq 'python.exe') { $PYTHON_EXE } else { $python3 }
        if ($command.Source -cne $expected) {
            Die "$commandName resolved to $($command.Source), expected $expected"
        }
    }
    foreach ($executable in @($PYTHON_EXE, $python3)) {
        $reported = ((& $executable --version 2>&1) | Out-String).Trim()
        if ($LASTEXITCODE -ne 0 -or $reported -cne "Python $PYTHON_VERSION") {
            Die "Python version mismatch for ${executable}: expected Python $PYTHON_VERSION, got '$reported'"
        }
    }
}

function Assert-BuildIdentity {
    $requiredEnvironment = @(
        'RUSTDESK_SOURCE_ROOT',
        'RUSTDESK_SOURCE_COMMIT',
        'RUSTDESK_SOURCE_TREE',
        'RUSTDESK_SOURCE_MANIFEST_SHA256',
        'RUSTDESK_OFFLINE_MANIFEST_SHA256',
        'RUSTDESK_FORK_VERSION',
        'RUSTDESK_BUILD_RUN_ID',
        'RUSTDESK_TARGET',
        'SOURCE_DATE_EPOCH'
    )
    foreach ($name in $requiredEnvironment) {
        $value = [Environment]::GetEnvironmentVariable($name)
        if ([string]::IsNullOrEmpty($value)) {
            Die "required build identity environment variable is absent: $name"
        }
        if ($value.IndexOfAny([char[]]@(0, 10, 13)) -ge 0) {
            Die "build identity environment variable contains a control character: $name"
        }
    }
    if ($env:RUSTDESK_SOURCE_COMMIT -cnotmatch '^(?:[0-9a-f]{40}|[0-9a-f]{64})$') {
        Die 'RUSTDESK_SOURCE_COMMIT is not canonical'
    }
    if ($env:RUSTDESK_SOURCE_TREE -cnotmatch '^(?:[0-9a-f]{40}|[0-9a-f]{64})$') {
        Die 'RUSTDESK_SOURCE_TREE is not canonical'
    }
    foreach ($name in @('RUSTDESK_SOURCE_MANIFEST_SHA256', 'RUSTDESK_OFFLINE_MANIFEST_SHA256')) {
        if ([Environment]::GetEnvironmentVariable($name) -cnotmatch '^[0-9a-f]{64}$') {
            Die "$name is not canonical"
        }
    }
    if ($env:RUSTDESK_FORK_VERSION -cnotmatch '^[0-9]+\.[0-9]+\.[0-9]+-hardened\.[0-9]+$') {
        Die 'RUSTDESK_FORK_VERSION is not canonical'
    }
    if ($env:RUSTDESK_BUILD_RUN_ID -cnotmatch '^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}-[AB]$') {
        Die 'RUSTDESK_BUILD_RUN_ID is not canonical'
    }
    if ($env:RUSTDESK_TARGET -cne 'windows-x86_64') {
        Die 'RUSTDESK_TARGET is not windows-x86_64'
    }
    if ($env:SOURCE_DATE_EPOCH -cnotmatch '^[0-9]+$') {
        Die 'SOURCE_DATE_EPOCH is not canonical'
    }

    if (-not (Test-Path -LiteralPath $SRC -PathType Container)) {
        Die "source root is not a directory: $SRC"
    }
    [void](Get-OrdinaryPathItem $SRC $false)

    $identityPath = Join-Path $SRC '.source-identity.json'
    $manifestPath = Join-Path $SRC '.source-manifest.json'
    foreach ($required in @($identityPath, $manifestPath, (Join-Path $SRC '.source-date-epoch'), (Join-Path $SRC '.build-run-id'))) {
        if (-not (Test-Path -LiteralPath $required -PathType Leaf)) {
            Die "required source identity file is absent: $required"
        }
        [void](Get-OrdinaryPathItem $required $true)
    }
    $identity = Get-Content -LiteralPath $identityPath -Raw | ConvertFrom-Json
    $expectedFields = @(
        'base_manifest_sha256',
        'build_run_id',
        'fork_version',
        'format',
        'frb_manifest_sha256',
        'offline_manifest_sha256',
        'source_commit',
        'source_date_epoch',
        'source_manifest_sha256',
        'source_mode',
        'source_tree',
        'target'
    ) | Sort-Object
    $actualFields = @($identity.PSObject.Properties.Name | Sort-Object)
    if (($actualFields -join ',') -cne ($expectedFields -join ',') -or
        $identity.format -isnot [string] -or
        $identity.format -cne 'rustdesk-windows-source-identity-v1') {
        Die 'source identity schema is not exact'
    }
    foreach ($name in $expectedFields) {
        if ($identity.$name -isnot [string]) {
            Die "source identity field is not a JSON string: $name"
        }
    }
    $comparisons = @{
        source_commit = $env:RUSTDESK_SOURCE_COMMIT
        source_tree = $env:RUSTDESK_SOURCE_TREE
        source_manifest_sha256 = $env:RUSTDESK_SOURCE_MANIFEST_SHA256
        offline_manifest_sha256 = $env:RUSTDESK_OFFLINE_MANIFEST_SHA256
        fork_version = $env:RUSTDESK_FORK_VERSION
        build_run_id = $env:RUSTDESK_BUILD_RUN_ID
        target = $env:RUSTDESK_TARGET
        source_date_epoch = $env:SOURCE_DATE_EPOCH
    }
    foreach ($name in $comparisons.Keys) {
        if ($identity.$name -cne $comparisons[$name]) {
            Die "source identity does not match environment: $name"
        }
    }
    if ($identity.source_mode -cnotin @('head', 'worktree')) {
        Die 'source identity mode is invalid'
    }
    foreach ($name in @('base_manifest_sha256', 'frb_manifest_sha256')) {
        if ($identity.$name -cnotmatch '^[0-9a-f]{64}$') {
            Die "source identity hash is malformed: $name"
        }
    }
    $manifestHash = (Get-FileHash -LiteralPath $manifestPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($manifestHash -cne $env:RUSTDESK_SOURCE_MANIFEST_SHA256) {
        Die 'source manifest hash changed after guest verification'
    }
    if ((Get-Content -LiteralPath (Join-Path $SRC '.source-date-epoch') -Raw) -cne "$($env:SOURCE_DATE_EPOCH)$([char]10)") {
        Die 'source-date-epoch stamp is not exact'
    }
    if ((Get-Content -LiteralPath (Join-Path $SRC '.build-run-id') -Raw) -cne "$($env:RUSTDESK_BUILD_RUN_ID)$([char]10)") {
        Die 'build-run-id stamp is not exact'
    }
    if ((Get-Content -LiteralPath (Join-Path $SRC 'FORK_VERSION') -Raw) -cne "$($env:RUSTDESK_FORK_VERSION)$([char]10)") {
        Die 'FORK_VERSION does not exactly match the source identity'
    }

    $offlineDrives = @(
        Get-PSDrive -PSProvider FileSystem |
            Where-Object { Test-Path -LiteralPath (Join-Path $_.Root '.offline-input-manifest.json') -PathType Leaf }
    )
    if ($offlineDrives.Count -ne 1) {
        Die "OFFLINE media count is $($offlineDrives.Count), expected exactly one"
    }
    $script:OFFLINE = $offlineDrives[0].Root
    $offlineManifest = Join-Path $script:OFFLINE '.offline-input-manifest.json'
    $offlineHash = (Get-FileHash -LiteralPath $offlineManifest -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($offlineHash -cne $env:RUSTDESK_OFFLINE_MANIFEST_SHA256) {
        Die 'OFFLINE media manifest does not match source identity'
    }
    Write-Host "[harness] source identity OK: commit=$($env:RUSTDESK_SOURCE_COMMIT) tree=$($env:RUSTDESK_SOURCE_TREE)"
}

function Assert-DeterministicWindowsResource {
    $cargo = Get-Content -LiteralPath (Join-Path $SRC 'Cargo.toml') -Raw
    $buildRs = Get-Content -LiteralPath (Join-Path $SRC 'build.rs') -Raw
    $portableCargo = Get-Content -LiteralPath (Join-Path $SRC 'libs\portable\Cargo.toml') -Raw
    $portableBuild = Get-Content -LiteralPath (Join-Path $SRC 'libs\portable\build.rs') -Raw
    $producer = Get-Content -LiteralPath (Join-Path $SRC 'res\windows_resource.rs') -Raw
    foreach ($manifest in @($cargo, $portableCargo)) {
        if ($manifest -match '(?m)^\[package[.]metadata[.]winres\]$' -or
            $manifest -match '(?m)^winres\s*=') {
            Die 'Windows resource metadata would be emitted through nondeterministic winres HashMap iteration'
        }
    }
    foreach ($source in @($buildRs, $portableBuild, $producer)) {
        if ($source.Contains('winres::WindowsResource') -or
            $source.Contains('.set_icon(') -or
            $source.Contains('.set_manifest_file(') -or
            $source.Contains('.set_resource_file(')) {
            Die 'Windows resource build returned to a winres-generated or Microsoft-RC path'
        }
    }
    if (-not $buildRs.Contains('windows_resource::compile(version, &resource_root, "res/manifest.xml")') -or
        -not $portableBuild.Contains('windows_resource::compile(')) {
        Die 'root and portable crates do not share the ordered Windows resource producer'
    }
    if ([regex]::Matches($producer, [regex]::Escape('.parse::<u16>()?;')).Count -ne 3) {
        Die 'Windows resource version must have exactly three bounded numeric components'
    }
    foreach ($required in @(
        'env::var_os("RUSTDESK_LLVM_RC")',
        'Command::new(&llvm_rc)',
        '.arg("-no-preprocess")',
        '.arg("-C65001")',
        'println!("cargo:rustc-link-lib=dylib=resource")',
        'LLVM resource compiler changed its ordered RC input'
    )) {
        if (-not $producer.Contains($required)) { Die "Windows resource producer lacks: $required" }
    }
    $ordered = @(
        'VALUE "FileDescription", "RustDesk Remote Desktop"',
        'VALUE "FileVersion", "{version}"',
        'VALUE "LegalCopyright", "Copyright © 2025 Purslane Ltd. All rights reserved."',
        'VALUE "OriginalFilename", "rustdesk.exe"',
        'VALUE "ProductName", "RustDesk"',
        'VALUE "ProductVersion", "{version}"',
        'VALUE "Translation", 0x0409, 0x04b0',
        '1 ICON "res/icon.ico"',
        '1 24 "{manifest}"'
    )
    $position = -1
    foreach ($required in $ordered) {
        $position = $producer.IndexOf($required, $position + 1, [StringComparison]::Ordinal)
        if ($position -lt 0) {
            Die "Windows resource entry is absent or out of canonical order: $required"
        }
    }
}

function Find-ByteSequence([byte[]]$Bytes, [byte[]]$Needle, [int]$Start) {
    if ($Needle.Length -eq 0 -or $Start -lt 0) { return -1 }
    for ($offset = $Start; $offset -le $Bytes.Length - $Needle.Length; $offset++) {
        $matches = $true
        for ($index = 0; $index -lt $Needle.Length; $index++) {
            if ($Bytes[$offset + $index] -ne $Needle[$index]) {
                $matches = $false
                break
            }
        }
        if ($matches) { return $offset }
    }
    return -1
}

function Get-SingleCompiledWindowsResource([string]$PackageName) {
    $buildRoot = Join-Path $SRC 'target\release\build'
    $candidates = @(
        Get-ChildItem -LiteralPath $buildRoot -Directory | Where-Object { $_.Name -clike "${PackageName}-*" } |
            ForEach-Object { Join-Path $_.FullName 'out\resource.lib' } |
            Where-Object { Test-Path -LiteralPath $_ -PathType Leaf }
    )
    if ($candidates.Count -ne 1) {
        Die "compiled Windows resource count for $PackageName is $($candidates.Count), expected exactly one"
    }
    [void](Get-OrdinaryPathItem $candidates[0] $true)
    return $candidates[0]
}

function Assert-CompiledWindowsResource([string]$Path, [string]$Description) {
    $item = Get-OrdinaryPathItem $Path $true
    if ($item.Length -le 32 -or $item.Length -gt 1048576) {
        Die "$Description compiled resource size is outside the bounded contract: $($item.Length)"
    }
    $bytes = [IO.File]::ReadAllBytes($Path)
    $previous = -1
    foreach ($key in @('FileDescription', 'FileVersion', 'LegalCopyright', 'OriginalFilename', 'ProductName', 'ProductVersion')) {
        $needle = [Text.Encoding]::Unicode.GetBytes($key + [char]0)
        $position = Find-ByteSequence $bytes $needle 0
        if ($position -le $previous) { Die "$Description compiled VERSIONINFO key is absent or out of order: $key" }
        if ((Find-ByteSequence $bytes $needle ($position + 2)) -ne -1) {
            Die "$Description compiled VERSIONINFO key is duplicated: $key"
        }
        $previous = $position
    }
    $savedPreference = $ErrorActionPreference
    try {
        $ErrorActionPreference = 'Continue'
        $readobj = (& $LLVM_READOBJ_EXE $Path 2>&1 | Out-String)
        $readobjExit = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $savedPreference
    }
    if ($readobjExit -ne 0) { Die "$Description compiled resource is rejected by llvm-readobj (exit $readobjExit)" }
    foreach ($marker in @(
        'Resource type (int): VERSIONINFO (ID 16)',
        'Resource type (int): ICON (ID 3)',
        'Resource type (int): GROUP_ICON (ID 14)',
        'Resource type (int): MANIFEST (ID 24)'
    )) {
        if (-not $readobj.Contains($marker)) { Die "$Description compiled resource lacks: $marker" }
    }
    if ([regex]::Matches($readobj, 'Resource type \(int\): VERSIONINFO \(ID 16\)').Count -ne 1 -or
        [regex]::Matches($readobj, 'Resource type \(int\): GROUP_ICON \(ID 14\)').Count -ne 1 -or
        [regex]::Matches($readobj, 'Resource type \(int\): MANIFEST \(ID 24\)').Count -ne 1) {
        Die "$Description compiled resource has a non-canonical singleton resource count"
    }
    $hash = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Host "[harness] $Description compiled resource OK: sha256=$hash"
}

function Get-CargoPackageVersion([string]$ManifestPath) {
    $contents = Get-Content -LiteralPath $ManifestPath -Raw
    $matches = [regex]::Matches($contents, '(?m)^version = "([0-9]+[.][0-9]+[.][0-9]+)"$')
    if ($matches.Count -ne 1) { Die "Cargo package version count is $($matches.Count), expected one: $ManifestPath" }
    return $matches[0].Groups[1].Value
}

function Assert-WindowsExecutableVersionInfo([string]$Path, [string]$Version, [string]$Description) {
    $versionInfo = (Get-OrdinaryPathItem $Path $true).VersionInfo
    $expected = [ordered]@{
        FileDescription = 'RustDesk Remote Desktop'
        FileVersion = $Version
        LegalCopyright = "Copyright $([char]0x00A9) 2025 Purslane Ltd. All rights reserved."
        OriginalFilename = 'rustdesk.exe'
        ProductName = 'RustDesk'
        ProductVersion = $Version
    }
    foreach ($entry in $expected.GetEnumerator()) {
        $actual = [string]$versionInfo.PSObject.Properties[$entry.Key].Value
        if ($actual -cne [string]$entry.Value) {
            Die "$Description VERSIONINFO mismatch for $($entry.Key): $actual"
        }
    }
}

# Setup runs as administrator from a folder that others can write to, so no import may be looked up there.
# libs/portable/build.rs sets the linker options; this checks what the linker made of them.
function Assert-SetupImports([string]$Path) {
    $lines = @(& $LLVM_READOBJ_EXE --coff-imports --coff-load-config $Path)
    if ($LASTEXITCODE -ne 0) { Die "llvm-readobj cannot read the imports of $Path" }
    $table = ''
    $imports = @{ Import = @(); DelayImport = @() }
    foreach ($line in $lines) {
        if ($line -cmatch '^(Import|DelayImport) \{$') { $table = $Matches[1] }
        elseif ($line -cmatch '^  Name: (.+)$' -and $table) { $imports[$table] += $Matches[1].ToLowerInvariant() }
        elseif ($line -cmatch '^\S') { $table = '' }
    }
    if ($imports.Import -cnotcontains 'kernel32.dll') { Die 'setup import table is unreadable' }
    if ($imports.DelayImport -cnotcontains 'msi.dll') { Die 'setup does not delay-load msi.dll' }
    # Windows never looks for these beside a program: ntdll is always mapped, the others are KnownDLLs, and it
    # resolves an API set name before it searches any folder. libs/portable/build.rs delay-loads the rest.
    $allowed = @('kernel32.dll', 'ntdll.dll', 'advapi32.dll', 'user32.dll', 'shell32.dll', 'ole32.dll',
        'oleaut32.dll', 'ws2_32.dll')
    foreach ($name in $imports.Import) {
        if ($allowed -cnotcontains $name -and $name -cnotmatch '^api-ms-win-[a-z0-9-]+\.dll$') {
            Die "setup imports $name, which Windows may look up beside setup"
        }
    }
    if (@($lines | Where-Object { $_ -cmatch '^\s*DependentLoadFlags: 0x800$' }).Count -ne 1) {
        Die 'setup does not restrict its imports to System32 (DependentLoadFlags 0x800)'
    }
    $text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($Path))
    if ($text.IndexOf('Microsoft.Windows.Common-Controls', [StringComparison]::OrdinalIgnoreCase) -ge 0) {
        Die 'setup names the Common-Controls assembly, which Windows can take from a folder beside setup'
    }
    Write-Host "[harness] setup imports OK: static=$($imports.Import -join ',') delayed=$($imports.DelayImport -join ',')"
}

function Assert-MachineCredentialDesign {
    $config = Get-Content -LiteralPath (Join-Path $SRC 'libs\hbb_common\src\config.rs') -Raw
    $platform = Get-Content -LiteralPath (Join-Path $SRC 'src\platform\windows.rs') -Raw
    $ipc = Get-Content -LiteralPath (Join-Path $SRC 'src\ipc.rs') -Raw
    $auth = Get-Content -LiteralPath (Join-Path $SRC 'src\ipc\auth.rs') -Raw
    $password = Get-Content -LiteralPath (Join-Path $SRC 'src\ipc\password.rs') -Raw
    $core = Get-Content -LiteralPath (Join-Path $SRC 'src\core_main.rs') -Raw

    foreach ($required in @('NtCreateFile', 'RootDirectory = parent', 'FILE_OPEN_REPARSE_POINT', 'NtSetInformationFile', 'NtFlushBuffersFile', 'GetVolumeInformationByHandleW', 'FlushFileBuffers', 'verify_machine_root_handle', 'windows_machine_config::store')) {
        if (-not $config.Contains($required)) { Die "machine credential root gate missing Config primitive: $required" }
    }
    if ($config -match '(?i)ServiceProfiles|LocalService|systemprofile') {
        Die 'machine credential root must not depend on a Windows service profile'
    }
    foreach ($required in @('FOLDERID_ProgramData', 'SERVICE_OWNED_SERVER_ARG', 'initialize_windows_service_owned_root')) {
        if (-not $platform.Contains($required)) { Die "machine credential root gate missing Windows role/root binding: $required" }
    }
    foreach ($required in @('SensitivePassword', 'WindowsUserOwnedPasswordAdmission', 'WindowsServiceOwnedPasswordAdmission', 'begin_windows_user_owned_password_mutation', 'windows_credential_client_decision', 'windows_credential_queue_uncertainty_status', 'windows_credential_lost_reply_stop_and_apply_remain_consistent', 'windows_credential_operation_bound_failures_remain_terminal_during_recovery')) {
        if (-not $ipc.Contains($required)) { Die "machine credential secret-lifetime gate missing: $required" }
    }
    foreach ($required in @('REQUEST_HEADER_BYTES: usize = 36', 'STATUS_FRAME_BYTES: usize = 32', 'ACK_FRAME_BYTES: usize = 28', 'FixedSensitiveBody', 'try_reserve_exact', 'zeroize_sensitive_bytes', 'SensitiveStackBytes', 'encode_ack', 'decode_ack')) {
        if (-not $password.Contains($required)) { Die "raw password protocol gate missing: $required" }
    }
    $passwordTests = $password.IndexOf("`n#[cfg(test)]`nmod tests {")
    if ($passwordTests -lt 0) { Die 'raw password protocol test boundary is missing' }
    $passwordProduction = $password.Substring(0, $passwordTests)
    foreach ($forbidden in @('BytesCodec', 'Framed<', 'serde_json', 'Serialize for SensitivePassword', 'Deserialize for SensitivePassword')) {
        if ($passwordProduction.Contains($forbidden)) { Die "raw password protocol depends on forbidden generic framing/serialization: $forbidden" }
    }
    foreach ($required in @('classify_during_shutdown', 'windows_credential_queue_uncertainty_status', 'WindowsUserOwnedPasswordRequest', 'WindowsServiceOwnedPasswordRequest', 'WindowsSensitivePasswordRequestSender', 'start_windows_user_owned_password_listener', 'start_windows_service_owned_password_listener', 'FILE_FLAG_FIRST_PIPE_INSTANCE', 'PIPE_REJECT_REMOTE_CLIENTS', 'WINDOWS_SENSITIVE_PIPE_MAX_INSTANCES: u32 = 1', 'preauthorize_windows_sensitive_pipe_client', 'windows_sensitive_pipe_kernel_sddl', 'pipe.ensure_kernel_dacl_retained().and_then', 'GetSecurityInfo', 'ipc::password::decode_ack', 'windows-sensitive-ipc-client-supervisor', 'Ok(worker) => match worker.join()')) {
        if (-not $platform.Contains($required)) { Die "machine credential finality gate missing: $required" }
    }
    if ($platform -notmatch 'GENERIC_READ\.0\s*\|\s*FILE_WRITE_DATA\.0\s*\|\s*FILE_WRITE_ATTRIBUTES\.0') {
        Die 'Windows sensitive pipe client lacks the exact message-mode access rights'
    }
    foreach ($required in @('PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE', 'stable_active_session_principal', 'windows_sensitive_pipe_security_at_deadline', 'preauthorize_windows_sensitive_pipe_client', 'into_user_owned_password_admission', 'into_service_owned_password_admission', 'self.revalidate(pipe, deadline)?')) {
        if (-not $auth.Contains($required)) { Die "Windows sensitive peer proof gate missing: $required" }
    }
    if ($platform.Contains('pub(crate) fn start_windows_sensitive_password_listener') -or $platform.Contains('pub(crate) struct WindowsSensitivePasswordRequest')) {
        Die 'Windows sensitive password listener still exposes the generic endpoint/request authority surface'
    }
    $handlerStart = $platform.IndexOf('fn handle_windows_sensitive_password_pipe')
    $handlerEnd = $platform.IndexOf('fn enqueue_windows_sensitive_password_request', $handlerStart)
    if ($handlerStart -lt 0 -or $handlerEnd -le $handlerStart) { Die 'Windows sensitive password handler boundary is missing' }
    $handler = $platform.Substring($handlerStart, $handlerEnd - $handlerStart)
    $handlerOrder = @(
        'ipc::preauthorize_windows_sensitive_pipe_client(',
        'pipe.read_message(&mut header_bytes.0',
        'ipc::authorize_windows_sensitive_pipe_client(',
        'pipe.read_message(request.body_mut()',
        'proof.into_user_owned_password_admission(pipe.handle.0, deadline)',
        'WindowsUserOwnedPasswordRequest {',
        'proof.into_service_owned_password_admission(pipe.handle.0, deadline)',
        'WindowsServiceOwnedPasswordRequest {',
        'pipe.write_message(&response.0',
        'ipc::password::decode_ack'
    ) | ForEach-Object { $handler.IndexOf($_) }
    if ($handlerOrder -contains -1) { Die 'Windows sensitive password handler is missing an authority/wire stage' }
    for ($i = 1; $i -lt $handlerOrder.Count; $i++) {
        if ($handlerOrder[$i - 1] -ge $handlerOrder[$i]) { Die 'Windows sensitive password authority/wire stages are out of order' }
    }
    $proofStart = $auth.IndexOf('impl WindowsSensitivePipeClientProof')
    $proofEnd = $auth.IndexOf('pub(crate) fn preauthorize_windows_sensitive_pipe_client', $proofStart)
    if ($proofStart -lt 0 -or $proofEnd -le $proofStart) { Die 'Windows final client proof boundary is missing' }
    $proof = $auth.Substring($proofStart, $proofEnd - $proofStart)
    $proofOrder = @('self.process.fresh_identity()', 'self.process.live_token_proof()', 'windows_named_pipe_client_token_proof', 'windows_sensitive_pipe_security_at_deadline') | ForEach-Object { $proof.IndexOf($_) }
    if ($proofOrder -contains -1) { Die 'Windows final client proof is missing a required live sample' }
    for ($i = 1; $i -lt $proofOrder.Count; $i++) {
        if ($proofOrder[$i - 1] -ge $proofOrder[$i]) { Die 'Windows final client proof samples are out of order' }
    }
    foreach ($required in @('SensitivePassword::new', 'SensitivePasswordInput', 'zeroize_sensitive_bytes', 'confirmation.zeroize()', 'set_permanent_password_sensitive')) {
        if (-not $core.Contains($required)) { Die "password CLI secret-lifetime gate missing: $required" }
    }
    Write-Host '[harness] machine credential root/secret source gates OK'
}

function Get-LibvpxNativeKey($root) {
    $overlayRoot = (Get-Item -LiteralPath (Join-Path $root 'res\vcpkg\libvpx')).FullName
    $lines = @(
        "VCPKG_BASELINE=$VCPKG_BASELINE",
        "LIBVPX_SOURCE_REF=$LIBVPX_SOURCE_REF",
        "SHA512_LIBVPX_SOURCE=$LIBVPX_SOURCE_SHA512",
        "LIBVPX_FIX_COMMIT=$LIBVPX_FIX_COMMIT",
        "SHA512_LIBVPX_PATCH=$LIBVPX_PATCH_SHA512"
    )
    $files = Get-ChildItem -LiteralPath $overlayRoot -Recurse -File | ForEach-Object {
        [PSCustomObject]@{
            FullName = $_.FullName
            Relative = ('res/vcpkg/libvpx/' + $_.FullName.Substring($overlayRoot.Length + 1).Replace('\','/'))
        }
    } | Sort-Object -Property Relative -CaseSensitive
    foreach ($file in $files) {
        $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        $lines += "$hash  $($file.Relative)"
    }
    $bytes = [Text.Encoding]::UTF8.GetBytes(($lines -join "`n") + "`n")
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        return (($sha.ComputeHash($bytes) | ForEach-Object { $_.ToString('x2') }) -join '')
    } finally {
        $sha.Dispose()
    }
}

function Preflight {
    Assert-BuildIdentity
    Assert-PowerShellSourceParsing
    Assert-DeterministicWindowsResource
    if (Test-Path (Join-Path $SRC '.gitmodules')) { Die "hbb_common must be absorbed in-tree, not a submodule (R-R1)" }
    Assert-Version $RUST_VERSION    (rustc --version)              'rustc'
    Assert-Version $RUST_VERSION    (cargo --version)              'cargo'
    # Flutter takes its engine from the server that this variable names.
    if (Test-Path Env:FLUTTER_STORAGE_BASE_URL) { Die 'FLUTTER_STORAGE_BASE_URL must not redirect the Flutter engine' }
    Assert-Version $FLUTTER_VERSION (flutter --version)            'flutter'
    Assert-Version $LLVM_VERSION    (clang --version)              'clang/LLVM'
    if (Test-Path Env:RUSTDESK_LLVM_RC) {
        if ($env:RUSTDESK_LLVM_RC -cne $LLVM_RC_EXE) { Die 'inherited RUSTDESK_LLVM_RC is not the pinned path' }
    }
    $llvmRc = Get-OrdinaryPathItem $LLVM_RC_EXE $true
    $llvmReadobj = Get-OrdinaryPathItem $LLVM_READOBJ_EXE $true
    if ($llvmRc.VersionInfo.ProductVersion -cne $LLVM_VERSION -or
        $llvmRc.VersionInfo.FileVersion -cne $LLVM_VERSION -or
        $llvmReadobj.VersionInfo.ProductVersion -cne $LLVM_VERSION -or
        $llvmReadobj.VersionInfo.FileVersion -cne $LLVM_VERSION) {
        Die 'LLVM resource tools do not carry the pinned 15.0.6 file/product version'
    }
    $llvmRcHash = (Get-FileHash -LiteralPath $LLVM_RC_EXE -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($llvmRcHash -cne $LLVM_RC_SHA256) { Die "llvm-rc digest mismatch: $llvmRcHash" }
    $env:RUSTDESK_LLVM_RC = $LLVM_RC_EXE
    Assert-PythonToolchain
    Assert-MachineCredentialDesign
    # WiX, MSVC and vcpkg are provisioned by provision-windows-vm.sh to the pins.
    Write-Host "[harness] preflight OK -- Windows x64, offline, features flutter -- software codec (sec3.2)"
}

function Build {
    Set-Location $SRC
    $msiDist = Join-Path $SRC 'flutter\build\windows\x64\runner\Release'
    $msiBuiltOut = Join-Path $SRC 'res\msi\Package\bin\x64\Release\en-us\Package.msi'
    $canonicalMsiDir = Join-Path $SRC 'target\canonical-msi'
    $msiCanonicalizerInput = Join-Path $canonicalMsiDir 'canonicalizer-input.msi'
    $msiOut = Join-Path $canonicalMsiDir 'rustdesk.msi'
    $msiContract = Join-Path $canonicalMsiDir 'cabinet-contract.json'
    $rustLibrary = Join-Path $SRC 'target\release\librustdesk.dll'
    $setupOut = Join-Path $SRC 'target\release\rustdesk-portable-packer.exe'
    $setupPayloadDir = Join-Path $SRC 'target\rustdesk-setup-payload'
    $setupPayloadMsi = Join-Path $setupPayloadDir 'rustdesk-installer.msi'
    $legacyStagedMsi = Join-Path $msiDist 'rustdesk-installer.msi'
    $artifactDir = Join-Path $SRC 'dist'
    $flutterBuildRoot = Join-Path $SRC 'flutter\build\windows\x64'
    $textureCoreTest = Join-Path $flutterBuildRoot 'texture_rgba_renderer_core_test\texture_rgba_renderer_windows_core_test.exe'
    $staleFiles = @(
        $msiBuiltOut,
        $msiOut,
        $msiContract,
        $setupOut,
        $legacyStagedMsi,
        $textureCoreTest,
        (Join-Path $artifactDir 'rustdesk-setup.exe'),
        (Join-Path $artifactDir 'rustdesk-setup.exe.sha256'),
        (Join-Path $artifactDir 'rustdesk.msi'),
        (Join-Path $artifactDir 'rustdesk.msi.sha256')
    )
    foreach ($path in $staleFiles) {
        if (Test-Path -LiteralPath $path) {
            [void](Get-OrdinaryPathItem $path $true)
            Remove-Item -LiteralPath $path -Force
        }
    }
    if (Test-Path -LiteralPath $canonicalMsiDir) {
        $canonicalItem = Get-OrdinaryPathItem $canonicalMsiDir $false
        if (@(Get-ChildItem -LiteralPath $canonicalMsiDir -Force).Count -ne 0) {
            Die "canonical MSI output directory is not an empty ordinary directory: $canonicalMsiDir"
        }
        Remove-Item -LiteralPath $canonicalMsiDir -Force
    }
    if (Test-Path -LiteralPath $setupPayloadDir) {
        [void](Get-OrdinaryPathItem $setupPayloadDir $false)
        Remove-Item -LiteralPath $setupPayloadDir -Recurse -Force
    }
    # R-B2 PE determinism: /Brepro makes the MSVC linker stamp a CONTENT-HASH into the PE TimeDateStamp instead
    # of the wall-clock build time. Inject it via the LINK env var, which EVERY link.exe invocation in the build
    # honors -- rustc's link (librustdesk.dll + rustdesk-portable-packer.exe), the flutter runner (rustdesk.exe),
    # and the plugin DLLs. Without it those PE timestamps drift every build, and since the portable packer
    # brotli-compresses the flutter build dir INTO the final .exe, the deltas amplify across ~97% of it (proved:
    # build#1 4a7dbe4d vs build#2 7e08ce99, identical source). SOURCE_DATE_EPOCH only fixes the build.rs
    # BUILD_DATE string, not PE headers -- both are needed for R-B2.
    $env:LINK = '/Brepro'
    Write-Host "[harness] R-B2: LINK=/Brepro (reproducible PE TimeDateStamp across rustc + flutter MSVC links)"

    # --- locate the OFFLINE UDF media (cargo-vendor + its source map + pub-cache), attached by
    # build-windows-vm.sh; drive letters are dynamic, so detect by content. -----------------------
    $offline = $script:OFFLINE
    if ([string]::IsNullOrEmpty($offline)) { Die 'OFFLINE media identity was not established during preflight' }
    Write-Host "[harness] offline caches on $offline (cargo-vendor + pub-cache)"

    $vpxMedia = Join-Path $offline 'vcpkg-distfiles'
    $vpxSource = Join-Path $vpxMedia "libvpx-$LIBVPX_SOURCE_REF.tar.gz"
    $vpxPatch = Join-Path $vpxMedia "libvpx-$LIBVPX_FIX_COMMIT.patch"
    $vpxKeyFile = Join-Path $vpxMedia 'libvpx-native-key.txt'
    $yuvSource = Join-Path $vpxMedia "libyuv-$LIBYUV_COMMIT.tar.gz"
    foreach ($required in @($vpxSource, $vpxPatch, $vpxKeyFile, $yuvSource)) {
        if (-not (Test-Path -LiteralPath $required -PathType Leaf)) { Die "offline codec input missing: $required" }
    }
    if ((Get-FileHash -LiteralPath $yuvSource -Algorithm SHA512).Hash.ToLowerInvariant() -ne $LIBYUV_SHA512) { Die 'offline libyuv source SHA512 mismatch' }
    if ((Get-FileHash -LiteralPath $vpxSource -Algorithm SHA512).Hash.ToLowerInvariant() -ne $LIBVPX_SOURCE_SHA512) { Die 'offline libvpx source SHA512 mismatch' }
    if ((Get-FileHash -LiteralPath $vpxPatch -Algorithm SHA512).Hash.ToLowerInvariant() -ne $LIBVPX_PATCH_SHA512) { Die 'offline libvpx security patch SHA512 mismatch' }
    $expectedVpxKey = (Get-Content -LiteralPath $vpxKeyFile -Raw).Trim()
    if ($expectedVpxKey -notmatch '^[0-9a-f]{64}$') { Die "offline libvpx native key is malformed: $expectedVpxKey" }
    $actualVpxKey = Get-LibvpxNativeKey $SRC
    if ($actualVpxKey -ne $expectedVpxKey) { Die "libvpx overlay/source key mismatch: media=$expectedVpxKey source=$actualVpxKey" }

    $vpxDistfiles = 'C:\vcpkg-distfiles'
    if (Test-Path -LiteralPath $vpxDistfiles) { Remove-Item -LiteralPath $vpxDistfiles -Recurse -Force }
    New-Item -ItemType Directory -Path $vpxDistfiles | Out-Null
    Copy-Item -LiteralPath $vpxSource -Destination $vpxDistfiles
    Copy-Item -LiteralPath $vpxPatch -Destination $vpxDistfiles
    Copy-Item -LiteralPath $yuvSource -Destination $vpxDistfiles
    $env:RUSTDESK_VCPKG_DISTFILES_DIR = $vpxDistfiles
    $env:VCPKG_KEEP_ENV_VARS = 'RUSTDESK_VCPKG_DISTFILES_DIR'
    $env:VCPKG_BINARY_SOURCES = 'clear'
    $env:X_VCPKG_ASSET_SOURCES = 'clear;x-block-origin'
    $env:VCPKG_DOWNLOADS = 'C:\vcpkg-build-downloads'
    if (Test-Path -LiteralPath $env:VCPKG_DOWNLOADS) { Remove-Item -LiteralPath $env:VCPKG_DOWNLOADS -Recurse -Force }
    New-Item -ItemType Directory -Path $env:VCPKG_DOWNLOADS | Out-Null
    Copy-Item -LiteralPath $vpxSource -Destination (Join-Path $env:VCPKG_DOWNLOADS (Split-Path -Leaf $vpxSource))
    Copy-Item -LiteralPath $vpxPatch -Destination (Join-Path $env:VCPKG_DOWNLOADS (Split-Path -Leaf $vpxPatch))
    # Origins are blocked, so the cached name must be the FILENAME that the libyuv port requests.
    Copy-Item -LiteralPath $yuvSource -Destination (Join-Path $env:VCPKG_DOWNLOADS "libyuv-$($LIBYUV_COMMIT.Substring(0, 8)).tar.gz")
    $vpxToolManifest = Join-Path $SRC 'res\vcpkg\libvpx\windows-tools.sha512'
    $vpxToolMedia = Join-Path $vpxMedia 'windows-tools'
    $toolEntries = Get-Content -LiteralPath $vpxToolManifest | Where-Object { $_ -notmatch '^\s*$' }
    if ($toolEntries.Count -ne 32) { Die "libvpx Windows tool manifest must contain exactly 32 entries, found $($toolEntries.Count)" }
    foreach ($entry in $toolEntries) {
        $toolMatch = [regex]::Match($entry, '^([0-9a-f]{128})  ([A-Za-z0-9._~+-]+)$')
        if (-not $toolMatch.Success) { Die "malformed libvpx Windows tool manifest entry: $entry" }
        $toolHash = $toolMatch.Groups[1].Value
        $toolName = $toolMatch.Groups[2].Value
        $toolSource = Join-Path $vpxToolMedia $toolName
        if (-not (Test-Path -LiteralPath $toolSource -PathType Leaf)) { Die "offline libvpx build tool missing: $toolName" }
        if ((Get-FileHash -LiteralPath $toolSource -Algorithm SHA512).Hash.ToLowerInvariant() -ne $toolHash) { Die "offline libvpx build tool SHA512 mismatch: $toolName" }
        $cacheName = $toolName
        if ($toolName -ceq 'mingw-w64-x86_64-pkgconf-1~2.4.3-1-any.pkg.tar.zst') {
            $cacheName = "msys2-$toolName"
        } elseif ($toolName -ceq '7zr.exe') {
            $cacheName = "$($toolHash.Substring(0, 8))-$toolName"
        }
        Copy-Item -LiteralPath $toolSource -Destination (Join-Path $env:VCPKG_DOWNLOADS $cacheName)
    }
    Write-Host '[harness] libvpx offline acquisition closure verified: 25 MSYS2 runtime packages + MinGW pkgconf + pinned NASM/CMake/Ninja/7-Zip/PowerShell Core tools'

    $vpxInstalledKey = 'C:\vcpkg\installed\x64-windows-static\.rustdesk-libvpx-native-key'
    $vpxLib = 'C:\vcpkg\installed\x64-windows-static\lib\vpx.lib'
    $vpxAbi = 'C:\vcpkg\installed\x64-windows-static\share\libvpx\vcpkg_abi_info.txt'
    Write-Host "[harness] rebuilding libvpx 1.15.2#1 from verified offline source + $LIBVPX_FIX_COMMIT"
    & 'C:\vcpkg\vcpkg.exe' remove --recurse 'libvpx:x64-windows-static' --classic
    if ($LASTEXITCODE -ne 0) { Die "vcpkg remove stale libvpx failed ($LASTEXITCODE)" }
    foreach ($stale in @(
        'C:\vcpkg\buildtrees\libvpx',
        'C:\vcpkg\packages\libvpx_x64-windows-static',
        'C:\vcpkg\installed\x64-windows-static\include\vpx',
        'C:\vcpkg\installed\x64-windows-static\lib\vpx.lib',
        'C:\vcpkg\installed\x64-windows-static\debug\lib\vpx.lib',
        'C:\vcpkg\installed\x64-windows-static\share\libvpx',
        'C:\vcpkg\installed\x64-windows-static\share\unofficial-libvpx',
        $vpxInstalledKey
    )) {
        if (Test-Path -LiteralPath $stale) {
            Remove-Item -LiteralPath $stale -Recurse -Force
        }
    }
    if ((Test-Path -LiteralPath $vpxLib -PathType Leaf) -or
        (Test-Path -LiteralPath $vpxAbi -PathType Leaf)) {
        Die 'stale compiled libvpx bytes remain after mandatory removal'
    }
    & 'C:\vcpkg\vcpkg.exe' install "--overlay-ports=$SRC\res\vcpkg" --triplet x64-windows-static libvpx --classic
    if ($LASTEXITCODE -ne 0) { Die "offline vcpkg libvpx rebuild failed ($LASTEXITCODE)" }
    if (-not (Test-Path -LiteralPath $vpxLib -PathType Leaf) -or
        -not (Test-Path -LiteralPath $vpxAbi -PathType Leaf)) {
        Die 'vcpkg reported success without a rebuilt libvpx library and ABI metadata'
    }
    Set-Content -LiteralPath $vpxInstalledKey -Value $expectedVpxKey -Encoding ASCII -NoNewline
    if ((Get-Content -LiteralPath $vpxInstalledKey -Raw).Trim() -ne $expectedVpxKey) { Die 'installed libvpx native key does not match the verified overlay/source key' }

    # The golden image compiled libyuv from the port it was provisioned with. Rebuild it from this source.
    $yuvLib = 'C:\vcpkg\installed\x64-windows-static\lib\yuv.lib'
    $yuvAbi = 'C:\vcpkg\installed\x64-windows-static\share\libyuv\vcpkg_abi_info.txt'
    Write-Host "[harness] rebuilding libyuv 1857#1 from verified offline source + overlay patches"
    & 'C:\vcpkg\vcpkg.exe' remove --recurse 'libyuv:x64-windows-static' --classic
    if ($LASTEXITCODE -ne 0) { Die "vcpkg remove stale libyuv failed ($LASTEXITCODE)" }
    foreach ($stale in @(
        'C:\vcpkg\buildtrees\libyuv',
        'C:\vcpkg\packages\libyuv_x64-windows-static',
        'C:\vcpkg\installed\x64-windows-static\include\libyuv',
        'C:\vcpkg\installed\x64-windows-static\include\libyuv.h',
        'C:\vcpkg\installed\x64-windows-static\lib\yuv.lib',
        'C:\vcpkg\installed\x64-windows-static\debug\lib\yuvd.lib',
        'C:\vcpkg\installed\x64-windows-static\share\libyuv'
    )) {
        if (Test-Path -LiteralPath $stale) {
            Remove-Item -LiteralPath $stale -Recurse -Force
        }
    }
    if ((Test-Path -LiteralPath $yuvLib -PathType Leaf) -or
        (Test-Path -LiteralPath $yuvAbi -PathType Leaf)) {
        Die 'stale compiled libyuv bytes remain after mandatory removal'
    }
    # The port compiles with clang-cl. vcpkg searches LLVMInstallDir before every other source, but
    # clears it from the build environment unless it is named here.
    foreach ($compiler in @('C:\Program Files\LLVM\bin\clang.exe', 'C:\Program Files\LLVM\bin\clang-cl.exe')) {
        [void](Get-OrdinaryPathItem $compiler $true)
    }
    $env:LLVMInstallDir = 'C:\Program Files\LLVM'
    $env:VCPKG_KEEP_ENV_VARS = 'RUSTDESK_VCPKG_DISTFILES_DIR;LLVMInstallDir'
    & 'C:\vcpkg\vcpkg.exe' install "--overlay-ports=$SRC\res\vcpkg" --triplet x64-windows-static libyuv --classic
    if ($LASTEXITCODE -ne 0) { Die "offline vcpkg libyuv rebuild failed ($LASTEXITCODE)" }
    if (-not (Test-Path -LiteralPath $yuvLib -PathType Leaf) -or
        -not (Test-Path -LiteralPath $yuvAbi -PathType Leaf)) {
        Die 'vcpkg reported success without a rebuilt libyuv library and ABI metadata'
    }
    Remove-Item -LiteralPath Env:LLVMInstallDir

    $olefileWheel = Join-Path $offline 'python-wheels\olefile-0.47-py2.py3-none-any.whl'
    if (-not (Test-Path -LiteralPath $olefileWheel -PathType Leaf)) { Die "offline olefile wheel missing: $olefileWheel" }
    $olefileItem = Get-OrdinaryPathItem $olefileWheel $true
    if ($olefileItem.Length -le 0) { Die 'offline olefile wheel is empty' }
    $olefileDigest = (Get-FileHash -LiteralPath $olefileWheel -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($olefileDigest -cne $OLEFILE_SHA256) {
        Die "offline olefile wheel SHA-256 mismatch: $olefileDigest"
    }
    $olefileProbe = @'
import os, sys, zipimport
wheel = os.path.normcase(os.path.abspath(sys.argv[1]))
sys.path.insert(0, wheel)
import olefile
loader = olefile.__loader__
if not isinstance(loader, zipimport.zipimporter):
    raise SystemExit('olefile did not load through the verified wheel')
if os.path.normcase(os.path.abspath(loader.archive)) != wheel:
    raise SystemExit('olefile loader archive is not the verified wheel')
if olefile.__version__ != '0.47':
    raise SystemExit('olefile version is not 0.47')
'@
    & $PYTHON_EXE -I -S -c $olefileProbe $olefileWheel
    if ($LASTEXITCODE -ne 0) { Die "verified olefile wheel import failed ($LASTEXITCODE)" }
    $isolatedOlefileRunner = @'
import os, runpy, sys, zipimport
wheel = os.path.normcase(os.path.abspath(sys.argv[1]))
script = sys.argv[2]
arguments = sys.argv[3:]
expected_options = ['--output', '--contract-out', '--fork-version', '--source-commit', '--source-tree', '--target']
if os.path.normcase(os.path.normpath(script)) != os.path.normcase(os.path.normpath(r'scripts\canonicalize-msi.py')):
    raise SystemExit('MSI canonicalizer script argument is not exact')
if len(arguments) != 13 or arguments[1::2] != expected_options or any(not argument for argument in arguments):
    raise SystemExit('MSI canonicalizer argument vector is not exact')
sys.path.insert(0, wheel)
import olefile
loader = olefile.__loader__
if not isinstance(loader, zipimport.zipimporter) or os.path.normcase(os.path.abspath(loader.archive)) != wheel:
    raise SystemExit('olefile authority escaped the verified wheel')
if olefile.__version__ != '0.47':
    raise SystemExit('olefile version is not 0.47')
sys.argv = [script] + arguments
runpy.run_path(script, run_name='__main__')
'@

    # --- cargo: a build-time CARGO_HOME wired to the vendored crate set (R-B10). DON'T touch the
    # repo's TRACKED .cargo/config.toml (it carries the windows rustflags); cargo MERGES this over it.
    # The AUTHORITATIVE [source.*] map is cargo-vendor-config.toml (crates-io + every rustdesk git
    # dep); rewrite its `directory =` to the vendor drive + prepend [net] offline -- like build-debian.
    $env:CARGO_HOME = 'C:\cargo-home'
    New-Item -ItemType Directory -Force -Path $env:CARGO_HOME | Out-Null
    # R-B2 (drive-letter determinism): the OFFLINE CD's drive letter is NON-DETERMINISTIC across builds
    # (build A enumerated it as E:, build B as F: -- Windows orders the attached SCSI/SATA media in a
    # varying sequence). cargo bakes the vendored-crate SOURCE PATHS into the PEs it compiles (panic
    # strings, #[track_caller] locations, debug info) -- and the .cargo/config.toml rustflags note above
    # confirms librustdesk.dll is exactly that cargo PE. So a drive-letter shift changes path bytes in
    # that DLL, which the portable packer brotli-amplifies into rustdesk-setup.exe AND WiX CAB-packs
    # into the .msi -> both differ build-to-build.
    # Copy the vendor to a FIXED path on C: (always the system drive) and point cargo there, so the
    # embedded source paths are byte-identical every build regardless of the CD's drive letter.
    $vendorDir = 'C:/cargo-vendor'
    if (Test-Path 'C:\cargo-vendor') { Remove-Item -Recurse -Force 'C:\cargo-vendor' }
    Write-Host "[harness] copying cargo-vendor from $offline to C:\cargo-vendor (R-B2: drive-letter-stable embedded paths)"
    Copy-Item -Recurse -Force (Join-Path $offline 'cargo-vendor') 'C:\cargo-vendor'
    $cargoCfg  = "[net]`r`noffline = true`r`n"
    $cargoCfg += ((Get-Content (Join-Path $offline 'cargo-vendor-config.toml') -Raw) -replace 'directory = .*', "directory = `"$vendorDir`"")
    Set-Content -Encoding ASCII -Path (Join-Path $env:CARGO_HOME 'config.toml') -Value $cargoCfg

    # --- pub: PUB_CACHE as a copy of the attached cache; pre-resolve the project OFFLINE. TWO steps:
    # (1) `dart pub get --offline` -- the proven Dart-level resolve (writes .dart_tool/package_config.json;
    #     the build-log shows "Got dependencies!" with no advisory/handshake error, so --offline is clean here).
    # (2) `flutter pub get --offline` -- the FLUTTER-level pub get, which ALSO runs flutter's plugin injection
    #     and so GENERATES flutter/windows/flutter/generated_plugins.cmake (+ generated_plugin_registrant).
    # `flutter build windows` is shimmed with --no-pub below to dodge its ONLINE in-build pub get, so the
    # injection MUST happen here -- otherwise the windows runner CMake aborts: "could not find requested file:
    # flutter/generated_plugins.cmake" (CMakeLists.txt:71). We keep the bare `dart pub get` as the proven base
    # and add the flutter one only for the injection; both are --offline + CI=true. `flutter` here is the REAL
    # flutter (the --no-pub shim is not on PATH until below). The golden's flutter_tools is pre-resolved.
    # Dart 3.13 records in the root of the cache which projects use it, also with --offline, and the media is
    # read-only. A fixed path also keeps the drive letter of the media out of every generated file.
    if (Test-Path 'C:\pub-cache') { Remove-Item -Recurse -Force 'C:\pub-cache' }
    Copy-Item -Recurse -Force (Join-Path $offline 'pub-cache') 'C:\pub-cache'
    $env:PUB_CACHE = 'C:\pub-cache'
    $env:CI = 'true'
    $env:FLUTTER_SUPPRESS_ANALYTICS = 'true'
    git config --global --add safe.directory '*'
    $pubLock = Join-Path $SRC 'flutter\pubspec.lock'
    $pubLockBefore = (Get-FileHash -Algorithm SHA256 $pubLock).Hash
    Push-Location (Join-Path $SRC 'flutter')
    & dart pub get --offline --enforce-lockfile
    if ($LASTEXITCODE -ne 0) { Pop-Location; Die "dart pub get --offline (project) failed ($LASTEXITCODE) -- pub-cache may lack a windows-only package" }
    & flutter pub get --offline --enforce-lockfile
    if ($LASTEXITCODE -ne 0) { Pop-Location; Die "flutter pub get --offline (plugin injection) failed ($LASTEXITCODE) -- generated_plugins.cmake will be absent; the flutter wrapper may have reached pub.dev for advisories" }
    Pop-Location
    $pubLockAfter = (Get-FileHash -Algorithm SHA256 $pubLock).Hash
    if ($pubLockBefore -ne $pubLockAfter) { Die "flutter\pubspec.lock changed during offline pub resolution; regenerate/commit it under the pinned Flutter SDK" }

    # --- the flutter offline shim: build.py runs `flutter build windows --release`, whose IN-PROCESS
    # pub get drives ONLINE; shadow `flutter` earlier on PATH with a shim that appends --no-pub to
    # `build` (the project is already resolved above). FRB is NOT run here -- the bridges are
    # generated inside the verifier VM (frb-codegen.sh) and staged on the BUILD CD into $SRC (R-B7).
    $shim = 'C:\flutter-shim'
    New-Item -ItemType Directory -Force -Path $shim | Out-Null
    $env:REAL_FLUTTER = 'C:\flutter\bin\flutter.bat'
    @'
@echo off
if /I "%~1"=="build" (
    "%REAL_FLUTTER%" %* --no-pub
) else (
    "%REAL_FLUTTER%" %*
)
'@ | Set-Content -Encoding ASCII (Join-Path $shim 'flutter.bat')
    $env:PATH = "$shim;$env:PATH"

    # R-B10: arm the offline-build network canary (build.rs). The per-build VM is --network=none, so the
    # canary's probe connect fails (no-op) and the build proceeds; if the VM ever had network during a
    # build, the canary panics rather than risk a leaked compile-time fetch breaking R-B2 reproducibility.
    $env:RUSTDESK_CANARY_OFFLINE = '1'

    # Authoritative native-Windows runtime gate for the terminal-focused Rust library suite. Use the
    # same pinned cargo, offline vendor map, lockfile, and flutter feature set as the artifact build;
    # the broad terminal_ filter includes both terminal_helper and terminal_service tests.
    Write-Host "[harness] testing terminal Rust library suite -- Windows x64, cargo $RUST_VERSION, offline/locked, features flutter"
    cargo test --offline --locked --lib --features flutter --color never terminal_
    if ($LASTEXITCODE -ne 0) { Die "terminal Rust library suite failed (exit $LASTEXITCODE) -- Windows runtime tests must pass before build.py --flutter" }

    Write-Host "[harness] testing Windows service supervision Rust library suite -- Windows x64, cargo $RUST_VERSION, offline/locked, features flutter"
    cargo test --offline --locked --lib --features flutter --color never windows_service_
    if ($LASTEXITCODE -ne 0) { Die "Windows service supervision Rust library suite failed (exit $LASTEXITCODE) -- Windows runtime tests must pass before build.py --flutter" }

    Write-Host "[harness] testing Windows helper launch and exact CM generation ownership -- Windows x64, cargo $RUST_VERSION, offline/locked, features flutter"
    cargo test --offline --locked --lib --features flutter --color never process_launch_tests
    if ($LASTEXITCODE -ne 0) { Die "Windows helper launch suite failed (exit $LASTEXITCODE) -- native process identity and exact CM launch tests must pass before build.py --flutter" }
    cargo test --offline --locked --lib --features flutter --color never cm_process_generation_tests
    if ($LASTEXITCODE -ne 0) { Die "Exact CM generation ownership suite failed (exit $LASTEXITCODE) -- generation selection and retirement tests must pass before build.py --flutter" }

    Write-Host "[harness] probing same-user CM authentication, reconnect, parent-death, and replacement lifecycle -- Windows x64, named pipe only"
    cargo run --offline --locked --example windows_cm_lifecycle_probe --features "flutter,windows-cm-lifecycle-probe" --color never
    if ($LASTEXITCODE -ne 0) { Die "Windows CM lifecycle probe failed (exit $LASTEXITCODE) -- exact generation authentication and kill-on-owner-close must pass before build.py --flutter" }

    Write-Host "[harness] testing terminal CM stream and controlled clipboard-route ownership -- Windows x64, cargo $RUST_VERSION, offline/locked, features flutter"
    cargo test --offline --locked --lib --features flutter --color never r_s11it_ -- --test-threads=1
    if ($LASTEXITCODE -ne 0) { Die "Terminal CM stream ownership suite failed (exit $LASTEXITCODE) -- first-Login activation and route finality must pass before build.py --flutter" }
    cargo test --offline --locked -p clipboard --lib --color never r_s11it_ -- --test-threads=1
    if ($LASTEXITCODE -ne 0) { Die "Controlled clipboard-route allocation suite failed (exit $LASTEXITCODE) -- refused IDs must not mint resources before build.py --flutter" }

    Write-Host "[harness] testing exact-generation CM and privacy activation ownership -- Windows x64, cargo $RUST_VERSION, offline/locked, features flutter"
    cargo test --offline --locked --lib --features flutter --color never r_s11iu_ -- --test-threads=1
    if ($LASTEXITCODE -ne 0) { Die "Exact-generation CM/privacy ownership suite failed (exit $LASTEXITCODE) -- stale owners, timed-out activation, and exact teardown must pass before build.py --flutter" }
    cargo test --offline --locked --manifest-path libs\privacy_cover\Cargo.toml --target-dir target --color never
    if ($LASTEXITCODE -ne 0) { Die "Privacy cover suite failed (exit $LASTEXITCODE) -- desktop, screen layout, and exit reason decisions must pass before build.py --flutter" }

    cargo test --offline --locked --lib --features flutter --color never windows_credential_
    if ($LASTEXITCODE -ne 0) { Die "Windows credential state-machine suite failed (exit $LASTEXITCODE) -- Windows runtime tests must pass before build.py --flutter" }
    cargo test --offline --locked --lib --features flutter --color never windows_replica_
    if ($LASTEXITCODE -ne 0) { Die "Windows credential replica suite failed (exit $LASTEXITCODE) -- Windows runtime tests must pass before build.py --flutter" }
    cargo test --offline --locked -p hbb_common --lib --color never windows_service_owned_root
    if ($LASTEXITCODE -ne 0) { Die "Windows machine credential root suite failed (exit $LASTEXITCODE) -- Windows Config APIs must pass before build.py --flutter" }

    Write-Host "[harness] testing Windows SAS Rust library suite -- Windows x64, cargo $RUST_VERSION, offline/locked, features flutter"
    cargo test --offline --locked --lib --features flutter --color never windows_sas_
    if ($LASTEXITCODE -ne 0) { Die "Windows SAS Rust library suite failed (exit $LASTEXITCODE) -- Windows runtime tests must pass before build.py --flutter" }

    Write-Host "[harness] testing bounded Windows RDP-sharing client ownership -- Windows x64, cargo $RUST_VERSION, offline/locked, features flutter"
    $shareRdpClientTests = @(Select-String -Path (Join-Path $SRC 'src\ipc.rs') -Pattern '^\s*fn r_s11ir_')
    if ($shareRdpClientTests.Count -ne 4) { Die "Expected exactly four R-S11ir Windows client-owner regressions, found $($shareRdpClientTests.Count)" }
    cargo test --offline --locked --lib --features flutter --color never r_s11ir_ -- --test-threads=1
    if ($LASTEXITCODE -ne 0) { Die "Windows RDP-sharing client ownership suite failed (exit $LASTEXITCODE) -- serial admission, result, timeout, and worker finality must pass before build.py --flutter" }

    Write-Host "[harness] testing password finality and desktop input lifecycle -- Windows x64, cargo $RUST_VERSION, offline/locked, features flutter"
    cargo test --offline --locked --lib --features flutter --color never password_mutation
    if ($LASTEXITCODE -ne 0) { Die "Password mutation finality suite failed (exit $LASTEXITCODE) -- Windows runtime tests must pass before build.py --flutter" }
    cargo test --offline --locked --lib --features flutter --color never desktop_input_queue_tests
    if ($LASTEXITCODE -ne 0) { Die "Desktop input lifecycle suite failed (exit $LASTEXITCODE) -- Windows runtime tests must pass before build.py --flutter" }

    # --- the sec3.2 x64-windows build: CPU-only software codec, no hwcodec/vram (R-R2b) ---
    # Under $ErrorActionPreference='Stop' a NATIVE command's non-zero exit does NOT auto-throw, so check
    # $LASTEXITCODE explicitly -- otherwise a failed build (e.g. "Python was not found" -> exit 9009) slips
    # through and Emit-Artifacts reports "complete" with no .exe.
    & $PYTHON_EXE build.py --flutter
    if ($LASTEXITCODE -ne 0) { Die "build.py --flutter failed (exit $LASTEXITCODE) -- Python missing/not on PATH, or the cargo/flutter build errored (see above)" }

    # R-S11fp: the portable callback-core test uses a deliberately small Flutter
    # registrar shim. Build and execute the same production source and test body
    # against this artifact build's pinned Flutter Windows wrapper before any
    # package can be emitted. EXCLUDE_FROM_ALL keeps the test out of the product.
    # CMake is supplied by the pinned Visual Studio Build Tools installation, but it is not on the
    # golden guest's PATH. Resolve that exact installation just as the later MSI step resolves
    # MSBuild; do not fall back to an ambient executable with the same name.
    $vsw = 'C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe'
    [void](Get-OrdinaryPathItem $vsw $true)
    $vsPath = (& $vsw -products * -latest -property installationPath 2>$null | Select-Object -First 1)
    if (-not $vsPath) { Die "vswhere found no VS install (need VS BuildTools with CMake and MSBuild)" }
    [void](Get-OrdinaryPathItem $vsPath $false)
    $cmakeExe = Join-Path $vsPath 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
    [void](Get-OrdinaryPathItem $cmakeExe $true)
    # Flutter's generated flutter_assemble target is deliberately phony. The complete product build
    # above has already built its exact DLL/import library and wrapper in this same tree; asking
    # MSBuild to rebuild project references here would rerun asset assembly and collide with its own
    # existing flutter_assets. Compile/link only the excluded test project against those completed
    # pinned outputs.
    & $cmakeExe --build $flutterBuildRoot --config Release --target texture_rgba_renderer_windows_core_test -- /p:BuildProjectReferences=false
    if ($LASTEXITCODE -ne 0) { Die "native Windows texture callback-core build failed (exit $LASTEXITCODE) -- the production core must compile against the pinned Flutter wrapper" }
    if (-not (Test-Path -LiteralPath $textureCoreTest -PathType Leaf)) {
        Die "native Windows texture callback-core test was not produced at $textureCoreTest"
    }
    [void](Get-OrdinaryPathItem $textureCoreTest $true)
    $textureCoreExit = Invoke-BoundedNativeProcess `
        -Path $textureCoreTest `
        -ArgumentList ([string[]]@()) `
        -WorkingDirectory (Split-Path -Parent $textureCoreTest) `
        -TimeoutSeconds 60 `
        -Description 'native Windows texture callback-core test'
    if ($textureCoreExit -ne 0) { Die "native Windows texture callback-core test failed (exit $textureCoreExit)" }
    Write-Host '[harness] native Windows texture callback core passed against the pinned Flutter wrapper'

    $applicationResource = Get-SingleCompiledWindowsResource 'rustdesk'
    Assert-CompiledWindowsResource $applicationResource 'RustDesk library'
    $applicationVersion = Get-CargoPackageVersion (Join-Path $SRC 'Cargo.toml')
    Assert-WindowsExecutableVersionInfo $rustLibrary $applicationVersion 'RustDesk library'

    # --- the WiX v4 .msi (R-B7/B9) -- build it before the portable packer so the exact Package.msi
    # can be embedded in rustdesk-setup.exe. This mirrors upstream's flutter-build.yml "Build msi"
    # (preprocess.py --arp -d <dist>; restore; msbuild msi.sln). NO .NET SDK needed -- VS msbuild +
    # .NET Framework (golden) + the WiX NuGet build it.
    # OFFLINE: the exact signed WixToolset.Sdk + five .wixext .nupkg files are a
    # read-only local package source on the UDF media. Verify their bytes, require
    # the pinned WiX author/repository signers, and let NuGet perform one locked
    # restore into a fresh guest-owned global-packages directory. The acquisition
    # side never fabricates or ships NuGet's mutable expanded-cache state.
    $wixSrc = Join-Path $offline 'wix-nuget-packages'
    Assert-WixPackageSource $wixSrc
    [void](Get-OrdinaryPathItem $env:TEMP $false)
    $wixPkgs = Join-Path $env:TEMP "rustdesk-wix-nuget-$($env:RUSTDESK_BUILD_RUN_ID)"
    if (Test-Path -LiteralPath $wixPkgs) {
        Die ".msi: run-scoped WiX global-packages path is already occupied: $wixPkgs"
    }
    New-Item -ItemType Directory -Path $wixPkgs | Out-Null
    [void](Get-OrdinaryPathItem $wixPkgs $false)
    $env:NUGET_PACKAGES = $wixPkgs
    $env:NUGET_CERT_REVOCATION_MODE = 'offline'
    $env:DOTNET_NUGET_SIGNATURE_VERIFICATION = 'true'
    # WixToolset.Sdk is itself a NuGet-resolved MSBuild SDK. Its resolver evaluates the project
    # before RestoreConfigFile can affect the ordinary restore target, so the exact signed-source
    # configuration must be discoverable through NuGet's solution-directory hierarchy. This source
    # tree is one run-scoped throwaway guest copy; the occupied-path check and CreateNew below keep
    # the fixed resolver filename fail-closed.
    $nugetCfg = Join-Path $SRC 'res\msi\NuGet.Config'
    if (Test-Path -LiteralPath $nugetCfg) {
        Die ".msi: run-scoped WiX NuGet config path is already occupied: $nugetCfg"
    }
    $wixSourceXml = [Security.SecurityElement]::Escape($wixSrc)
    $nugetConfigContent = @"
<?xml version="1.0" encoding="utf-8"?>
<configuration>
  <config>
    <add key="globalPackagesFolder" value="$wixPkgs" />
    <add key="signatureValidationMode" value="require" />
    <add key="updatePackageLastAccessTime" value="false" />
  </config>
  <packageSources>
    <clear />
    <add key="offline-wix" value="$wixSourceXml" />
  </packageSources>
  <packageSourceMapping>
    <clear />
    <packageSource key="offline-wix">
      <package pattern="WixToolset.*" />
    </packageSource>
  </packageSourceMapping>
  <trustedSigners>
    <author name="WiX Toolset">
      <certificate fingerprint="$WIX_AUTHOR_CERT_SHA256" hashAlgorithm="SHA256" allowUntrustedRoot="false" />
    </author>
    <repository name="nuget.org" serviceIndex="https://api.nuget.org/v3/index.json">
      <certificate fingerprint="$WIX_REPOSITORY_CERT_SHA256" hashAlgorithm="SHA256" allowUntrustedRoot="false" />
    </repository>
  </trustedSigners>
</configuration>
"@
    $nugetConfigBytes = [Text.UTF8Encoding]::new($false).GetBytes($nugetConfigContent)
    $nugetConfigStream = $null
    try {
        $nugetConfigStream = [IO.File]::Open(
            $nugetCfg,
            [IO.FileMode]::CreateNew,
            [IO.FileAccess]::Write,
            [IO.FileShare]::None
        )
        $nugetConfigStream.Write($nugetConfigBytes, 0, $nugetConfigBytes.Length)
        $nugetConfigStream.Flush($true)
    } finally {
        if ($null -ne $nugetConfigStream) {
            $nugetConfigStream.Dispose()
        }
    }
    [void](Get-OrdinaryPathItem $nugetCfg $true)
    $nugetCfgBefore = (Get-FileHash -LiteralPath $nugetCfg -Algorithm SHA256).Hash
    $wixLock = Join-Path $SRC 'res\msi\Package\packages.lock.json'
    $wixLockItem = Get-OrdinaryPathItem $wixLock $true
    if ($wixLockItem.Length -le 0) { Die '.msi: committed NuGet lock file is empty' }
    $wixLockBefore = (Get-FileHash -LiteralPath $wixLock -Algorithm SHA256).Hash
    if (-not (Test-Path (Join-Path $msiDist 'rustdesk.exe') -PathType Leaf)) { Die ".msi: flutter dist (rustdesk.exe) not at $msiDist -- build.py --flutter should produce it" }
    if (-not (Test-Path (Join-Path $msiDist 'rustdesk-privacy-cover.exe') -PathType Leaf)) { Die ".msi: the privacy cover is not at $msiDist -- without it the installed service cannot offer privacy mode" }
    # msbuild lives in the same already-validated VS install dir, NOT on PATH by default (the golden
    # has no CI "Add MSBuild to PATH" step). Prepend only its exact directory.
    $msbuildDir = Join-Path $vsPath 'MSBuild\Current\Bin'
    $msbuildExe = Join-Path $msbuildDir 'MSBuild.exe'
    if (-not (Test-Path $msbuildExe -PathType Leaf)) { Die ".msi: MSBuild.exe not under $msbuildDir" }
    [void](Get-OrdinaryPathItem $msbuildExe $true)
    $env:PATH = "$msbuildDir;$env:PATH"
    $env:MSBUILDDISABLENODEREUSE = '1'
    Push-Location (Join-Path $SRC 'res\msi')
    & $PYTHON_EXE preprocess.py --arp -d $msiDist
    if ($LASTEXITCODE -ne 0) { Pop-Location; Die "res/msi/preprocess.py --arp failed ($LASTEXITCODE)" }
    $restoreExit = Invoke-BoundedNativeProcess `
        -Path $msbuildExe `
        -ArgumentList @(
            'msi.sln', '-t:restore', "-p:RestoreConfigFile=$nugetCfg", '-p:RestoreLockedMode=true',
            '-p:RestorePackagesWithLockFile=true', '-p:RestoreNoCache=true', '-p:NuGetAudit=false',
            '-p:Configuration=Release', '-p:Platform=x64', '/nodeReuse:false', '/maxCpuCount:1'
        ) `
        -WorkingDirectory (Get-Location).Path `
        -TimeoutSeconds 600 `
        -Description 'locked offline WiX restore'
    if ($restoreExit -ne 0) { Pop-Location; Die "msbuild -t:restore (signed WiX NuGet, OFFLINE from $wixSrc) failed ($restoreExit) -- local source, package signature, or lock authority did not validate" }
    Assert-WixPackageSource $wixSrc
    Assert-WixGlobalPackages $wixPkgs
    $nugetCfgAfter = (Get-FileHash -LiteralPath $nugetCfg -Algorithm SHA256).Hash
    if ($nugetCfgAfter -cne $nugetCfgBefore) {
        Pop-Location
        Die '.msi: run-scoped NuGet configuration changed during locked offline restore'
    }
    $wixLockAfter = (Get-FileHash -LiteralPath $wixLock -Algorithm SHA256).Hash
    if ($wixLockAfter -cne $wixLockBefore) {
        Pop-Location
        Die '.msi: committed NuGet lock file changed during locked offline restore'
    }
    $msiBuildExit = Invoke-BoundedNativeProcess `
        -Path $msbuildExe `
        -ArgumentList @(
            'msi.sln', "-p:RestoreConfigFile=$nugetCfg", '-p:Configuration=Release', '-p:Platform=x64',
            '/p:TargetVersion=Windows10', '/nodeReuse:false', '/maxCpuCount:1'
        ) `
        -WorkingDirectory (Get-Location).Path `
        -TimeoutSeconds 600 `
        -Description 'WiX MSI build'
    if ($msiBuildExit -ne 0) { Pop-Location; Die "msbuild msi.sln (WiX .msi build) failed ($msiBuildExit)" }
    Pop-Location
    if (-not (Test-Path -LiteralPath $msiBuiltOut -PathType Leaf)) { Die ".msi: expected output not produced at $msiBuiltOut" }
    $msiBuiltItem = Get-OrdinaryPathItem $msiBuiltOut $true
    if ($msiBuiltItem.Length -le 0) { Die ".msi: output is empty at $msiBuiltOut" }
    New-Item -ItemType Directory -Path $canonicalMsiDir | Out-Null
    $canonicalDirectoryItem = Get-OrdinaryPathItem $canonicalMsiDir $false
    if (@(Get-ChildItem -LiteralPath $canonicalMsiDir -Force).Count -ne 0) {
        Die 'canonical MSI output directory is not a fresh ordinary directory'
    }
    $msiBuiltHash = (Get-FileHash -LiteralPath $msiBuiltOut -Algorithm SHA256).Hash
    [IO.File]::Copy($msiBuiltOut, $msiCanonicalizerInput, $false)
    $msiCanonicalizerInputItem = Get-OrdinaryPathItem $msiCanonicalizerInput $true
    $msiCanonicalizerInputHash = (Get-FileHash -LiteralPath $msiCanonicalizerInput -Algorithm SHA256).Hash
    if ($msiCanonicalizerInputItem.Length -ne $msiBuiltItem.Length -or
        $msiCanonicalizerInputHash -cne $msiBuiltHash) {
        Die '.msi: distinct canonicalizer input copy does not match the WiX output'
    }
    $msiCanonicalizerArguments = @(
        'scripts\canonicalize-msi.py',
        $msiCanonicalizerInput,
        '--output',
        $msiOut,
        '--contract-out',
        $msiContract,
        '--fork-version',
        $env:RUSTDESK_FORK_VERSION,
        '--source-commit',
        $env:RUSTDESK_SOURCE_COMMIT,
        '--source-tree',
        $env:RUSTDESK_SOURCE_TREE,
        '--target',
        $env:RUSTDESK_TARGET
    )
    & $PYTHON_EXE -I -S -c $isolatedOlefileRunner $olefileWheel @msiCanonicalizerArguments
    if ($LASTEXITCODE -ne 0) { Die ".msi: pre-embed canonicalization failed ($LASTEXITCODE)" }
    if ((Get-FileHash -LiteralPath $msiBuiltOut -Algorithm SHA256).Hash -cne $msiBuiltHash -or
        (Get-FileHash -LiteralPath $msiCanonicalizerInput -Algorithm SHA256).Hash -cne $msiBuiltHash) {
        Die '.msi: WiX output or canonicalizer input changed during canonicalization'
    }
    Remove-Item -LiteralPath $msiCanonicalizerInput -Force
    if (Test-Path -LiteralPath $msiCanonicalizerInput) {
        Die '.msi: canonicalizer input was not removed after verification'
    }
    foreach ($canonicalOutput in @($msiOut, $msiContract)) {
        if (-not (Test-Path -LiteralPath $canonicalOutput -PathType Leaf) -or
            (Get-OrdinaryPathItem $canonicalOutput $true).Length -le 0) {
            Die "canonical MSI output is absent, empty, or a reparse point: $canonicalOutput"
        }
    }
    $installer = $null
    $database = $null
    try {
        $installer = New-Object -ComObject WindowsInstaller.Installer
        $database = $installer.OpenDatabase([string]$msiOut, [int]0)
        if ($null -eq $database) { Die ".msi: Windows Installer could not open $msiOut as an MSI database" }
        $cabinetContract = Get-Content -LiteralPath $msiContract -Raw | ConvertFrom-Json
        $contractFields = @($cabinetContract.PSObject.Properties.Name | Sort-Object)
        if (($contractFields -join ',') -cne 'cabinet_sha256,cabinet_size,files,format' -or
            $cabinetContract.format -isnot [string] -or
            $cabinetContract.format -cne 'rustdesk-msi-cabinet-contract-v1' -or
            $cabinetContract.cabinet_sha256 -isnot [string] -or
            $cabinetContract.cabinet_sha256 -cnotmatch '^[0-9a-f]{64}$' -or
            $cabinetContract.files -isnot [Array]) {
            Die 'canonical MSI cabinet contract schema is not exact'
        }
        $cabinetSize = Get-JsonInt64 $cabinetContract.cabinet_size 'canonical cabinet size'
        if ($cabinetSize -le 0 -or $cabinetSize -gt [Int32]::MaxValue) {
            Die 'canonical MSI cabinet size is outside the Windows Installer stream range'
        }
        $contractFiles = $cabinetContract.files
        if ($contractFiles.Count -le 0 -or $contractFiles.Count -gt 32767) {
            Die 'canonical MSI cabinet contract file count is invalid'
        }
        $expectedOffset = [Int64]0
        for ($index = 0; $index -lt $contractFiles.Count; $index++) {
            $entry = $contractFiles[$index]
            $entryFields = @($entry.PSObject.Properties.Name | Sort-Object)
            if (($entryFields -join ',') -cne 'folder,id,offset,sequence,size' -or $entry.id -isnot [string]) {
                Die "canonical MSI cabinet contract entry is invalid at sequence $($index + 1)"
            }
            $folder = Get-JsonInt64 $entry.folder "canonical cabinet folder at sequence $($index + 1)"
            $sequence = Get-JsonInt64 $entry.sequence "canonical cabinet sequence $($index + 1)"
            $offset = Get-JsonInt64 $entry.offset "canonical cabinet offset at sequence $($index + 1)"
            $size = Get-JsonInt64 $entry.size "canonical cabinet size at sequence $($index + 1)"
            if ($folder -ne 0 -or $sequence -ne ($index + 1) -or $offset -ne $expectedOffset -or
                $size -lt 0 -or $size -gt [UInt32]::MaxValue -or
                $entry.id -cnotmatch '^[A-Za-z_][A-Za-z0-9_.]{0,71}$' -or
                $expectedOffset -gt ([Int64][UInt32]::MaxValue - $size)) {
                Die "canonical MSI cabinet contract entry is invalid at sequence $($index + 1)"
            }
            $expectedOffset += $size
        }

        $mediaRows = @(Read-MsiRows $database 'SELECT `DiskId`, `LastSequence`, `Cabinet` FROM `Media` ORDER BY `DiskId`' @('integer', 'integer', 'string'))
        if ($mediaRows.Count -ne 1 -or
            [Int64]$mediaRows[0].Values[0] -ne 1 -or
            [Int64]$mediaRows[0].Values[1] -ne $contractFiles.Count) {
            Die 'MSI Media table does not describe one exact all-files cabinet'
        }
        $zeroRows = @(Read-MsiRows $database "SELECT ``File`` FROM ``File`` WHERE ``File`` = '__rustdesk_absent__'" @('string'))
        if ($zeroRows.Count -ne 0) { Die 'MSI query zero-row behavior is invalid' }
        $identityVersion = [string](& $PYTHON_EXE -I -S scripts\package-identity.py msi_version)
        if ($LASTEXITCODE -ne 0) { Die 'FORK_VERSION has no Windows Installer version' }
        $versionRows = @(Read-MsiRows $database "SELECT ``Value`` FROM ``Property`` WHERE ``Property`` = 'ProductVersion'" @('string'))
        if ($versionRows.Count -ne 1 -or $versionRows[0].Values[0] -cne $identityVersion) {
            Die 'MSI ProductVersion differs from FORK_VERSION'
        }
        $cabinetReference = $mediaRows[0].Values[2]
        if ($cabinetReference -cnotmatch '^#[A-Za-z_][A-Za-z0-9_.]{0,61}$') {
            Die 'MSI Media table cabinet is not one canonical case-sensitive embedded stream reference'
        }
        $cabinetStream = $cabinetReference.Substring(1)
        $cabinetDigest = Get-MsiStreamSha256 $database $cabinetStream $cabinetSize
        if ($cabinetDigest -cne $cabinetContract.cabinet_sha256) {
            Die 'MSI Media/_Streams cabinet bytes do not match the structurally validated cabinet'
        }

        $fileRows = @(Read-MsiRows $database 'SELECT `File`, `FileSize`, `Sequence` FROM `File` ORDER BY `Sequence`' @('string', 'integer', 'integer'))
        if ($fileRows.Count -ne $contractFiles.Count) {
            Die 'MSI File table count does not match the cabinet contract'
        }
        for ($index = 0; $index -lt $contractFiles.Count; $index++) {
            $row = $fileRows[$index].Values
            $entry = $contractFiles[$index]
            if ($row[0] -cne $entry.id -or
                [Int64]$row[1] -ne (Get-JsonInt64 $entry.size 'canonical cabinet File size') -or
                [Int64]$row[2] -ne (Get-JsonInt64 $entry.sequence 'canonical cabinet File sequence')) {
                Die "MSI File table does not match cabinet order/id/size at sequence $($index + 1)"
            }
        }

        # The service creates and protects its own directories (R-S11h). An installer that did would
        # follow whatever a user had put at that name in ProgramData.
        $programDataRows = @(Read-MsiRows $database "SELECT ``Directory`` FROM ``Directory`` WHERE ``Directory`` = 'CommonAppDataFolder'" @('string'))
        if ($programDataRows.Count -ne 0) { Die 'MSI must not place anything below ProgramData' }
        $tableNames = @(Read-MsiRows $database 'SELECT `Name` FROM `_Tables`' @('string') | ForEach-Object { $_.Values[0] })
        if ($tableNames -cnotcontains 'File') { Die 'MSI table list is unreadable' }
        foreach ($permissionTable in @('LockPermissions', 'MsiLockPermissionsEx', 'Wix4SecureObject')) {
            if ($tableNames -ccontains $permissionTable) { Die "MSI must not set permissions: $permissionTable" }
        }
    } catch {
        Die ".msi: Windows Installer validation failed for ${msiOut}: $($_.Exception.Message)"
    } finally {
        if ($null -ne $database) { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($database) }
        if ($null -ne $installer) { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($installer) }
    }
    Write-Host "[harness] .msi built (R-B7): $msiOut"

    # Generate from a dedicated one-file payload directory. The packer output is deleted before
    # invocation, so a failed cargo build cannot be mistaken for this build's setup.exe.
    $packExit = $null
    try {
        if (Test-Path -LiteralPath $setupPayloadDir) { Die ".msi: unexpected payload directory already exists at $setupPayloadDir" }
        New-Item -ItemType Directory -Path $setupPayloadDir | Out-Null
        Copy-Item -LiteralPath $msiOut -Destination $setupPayloadMsi
        $sourceMsiHash = (Get-FileHash -LiteralPath $msiOut -Algorithm SHA256).Hash
        $payloadMsiHash = (Get-FileHash -LiteralPath $setupPayloadMsi -Algorithm SHA256).Hash
        if ($sourceMsiHash -ne $payloadMsiHash) { Die ".msi: setup payload copy hash mismatch at $setupPayloadMsi" }
        $env:CARGO_NET_OFFLINE = 'true'
        Push-Location (Join-Path $SRC 'libs\portable')
        try {
            cargo build --offline --locked --release -p rustdesk-portable-packer
            $packExit = $LASTEXITCODE
            if ($packExit -eq 0 -and
                ((Get-FileHash -LiteralPath $setupPayloadMsi -Algorithm SHA256).Hash -ne $payloadMsiHash -or
                 (Get-FileHash -LiteralPath $msiOut -Algorithm SHA256).Hash -ne $sourceMsiHash)) {
                Die '.msi: canonical MSI or setup payload changed during packaging'
            }
        } finally {
            Pop-Location
        }
    } finally {
        if (Test-Path -LiteralPath $setupPayloadDir) {
            $payloadItem = Get-Item -LiteralPath $setupPayloadDir -Force
            if (-not $payloadItem.PSIsContainer -or ($payloadItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                Die "refusing to remove non-directory or reparse setup payload path: $setupPayloadDir"
            }
            Remove-Item -LiteralPath $setupPayloadDir -Recurse -Force
        }
    }
    if ($packExit -ne 0) { Die "Rust installer packaging failed (exit $packExit)" }
    if (-not (Test-Path -LiteralPath $setupOut -PathType Leaf)) { Die "portable packer did not produce $setupOut" }
    if ((Get-Item -LiteralPath $setupOut).Length -le 0) { Die "portable packer produced an empty file at $setupOut" }
    $portableResource = Get-SingleCompiledWindowsResource 'rustdesk-portable-packer'
    Assert-CompiledWindowsResource $portableResource 'RustDesk portable packer'
    $portableVersion = Get-CargoPackageVersion (Join-Path $SRC 'libs\portable\Cargo.toml')
    Assert-WindowsExecutableVersionInfo $setupOut $portableVersion 'RustDesk portable packer'
    if ($applicationVersion -cne $portableVersion) { Die 'root and portable crates have different versions' }
    Assert-SetupImports $setupOut

    Write-Host '[harness] testing redirected, bounded CPace probe credential ingress -- Windows x64, offline/locked'
    cargo test --offline --locked --example probe_client --features flutter --color never redirected_probe_password_is_bounded_and_line_framed
    if ($LASTEXITCODE -ne 0) { Die "redirected CPace probe credential-ingress test failed (exit $LASTEXITCODE)" }
    Write-Host '[harness] building release CPace probe for the disposable installed-SCM transaction -- Windows x64, offline/locked'
    cargo build --offline --locked --release --example probe_client --features flutter --color never
    if ($LASTEXITCODE -ne 0) { Die "release CPace probe build failed (exit $LASTEXITCODE)" }
    $installedServiceProbe = Join-Path $SRC 'target\release\examples\probe_client.exe'
    if (-not (Test-Path -LiteralPath $installedServiceProbe -PathType Leaf) -or
        (Get-OrdinaryPathItem $installedServiceProbe $true).Length -le 0) {
        Die "release CPace probe is absent or empty: $installedServiceProbe"
    }
    Write-Host "[harness] setup bootstrapper built with embedded MSI: $setupOut"
}

function Emit-Artifacts {
    $out = Join-Path $SRC 'dist'
    New-Item -ItemType Directory -Force -Path $out | Out-Null
    $setup = Join-Path $SRC 'target\release\rustdesk-portable-packer.exe'
    $msi = Join-Path $SRC 'target\canonical-msi\rustdesk.msi'
    $setupPayloadDir = Join-Path $SRC 'target\rustdesk-setup-payload'
    if (Test-Path -LiteralPath $setupPayloadDir) { Die "temporary setup payload was not removed: $setupPayloadDir" }
    if (-not (Test-Path -LiteralPath $setup -PathType Leaf)) { Die "setup bootstrapper missing at exact output path $setup" }
    if (-not (Test-Path -LiteralPath $msi -PathType Leaf)) { Die "MSI missing at exact output path $msi" }
    Copy-Item -LiteralPath $setup -Destination (Join-Path $out 'rustdesk-setup.exe')
    Copy-Item -LiteralPath $msi -Destination (Join-Path $out 'rustdesk.msi')
    # Record the pinned SHA-256 (R-B2): the tamper-evidence anchor in place of a
    # code signature, verified on the target over the operator's trusted channel.
    foreach ($artifact in @((Join-Path $out 'rustdesk-setup.exe'), (Join-Path $out 'rustdesk.msi'))) {
        $item = Get-Item -LiteralPath $artifact
        $h = (Get-FileHash -LiteralPath $artifact -Algorithm SHA256).Hash.ToLower()
        "$h  $($item.Name)" | Tee-Object -FilePath "$artifact.sha256"
    }
    Write-Host "[harness] build-windows.ps1 complete: $out"
}

function Build-FullPeerPresentationProbe {
    # This is runtime evidence, not an artifact candidate. Build the normal setup/MSI first, retain
    # an exact inventory of their published bytes, then replace only the disposable target/Flutter
    # build state with a loopback-confined probe-feature DLL. The copied probe bundle is kept under
    # target/ and the dist inventory must remain byte-for-byte unchanged.
    $dist = Join-Path $SRC 'dist'
    $releaseDll = Join-Path $SRC 'target\release\librustdesk.dll'
    $cargoLock = Join-Path $SRC 'Cargo.lock'
    $flutterRelease = Join-Path $SRC 'flutter\build\windows\x64\runner\Release'
    $probeOut = Join-Path $SRC 'target\windows-full-peer-presentation-probe'
    $receiptPath = Join-Path $probeOut 'probe-build-receipt.json'
    foreach ($path in @($dist, $cargoLock, $releaseDll, $flutterRelease)) {
        if (-not (Test-Path -LiteralPath $path)) {
            Die "full-peer presentation prerequisite is absent: $path"
        }
    }
    if (Test-Path -LiteralPath $probeOut) {
        Die "full-peer presentation output already exists: $probeOut"
    }

    $distBefore = [ordered]@{}
    foreach ($file in @(Get-ChildItem -LiteralPath $dist -Recurse -File -Force | Sort-Object -Property FullName)) {
        $relative = $file.FullName.Substring($dist.TrimEnd('\').Length + 1).Replace('\', '/')
        $distBefore[$relative] = [ordered]@{
            size = [Int64]$file.Length
            sha256 = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        }
    }
    if ($distBefore.Count -ne 4) {
        Die "full-peer presentation expected exactly four release dist files, found $($distBefore.Count)"
    }
    $expectedDistNames = @(
        'rustdesk-setup.exe',
        'rustdesk-setup.exe.sha256',
        'rustdesk.msi',
        'rustdesk.msi.sha256'
    )
    $actualDistNames = @($distBefore.Keys | Sort-Object -CaseSensitive)
    $canonicalDistNames = @($expectedDistNames | Sort-Object -CaseSensitive)
    if (($actualDistNames -join ',') -cne ($canonicalDistNames -join ',')) {
        Die "full-peer presentation release dist inventory is not exact: $(@($distBefore.Keys) -join ',')"
    }
    $lockBefore = (Get-FileHash -LiteralPath $cargoLock -Algorithm SHA256).Hash.ToLowerInvariant()
    $normalDllHash = (Get-FileHash -LiteralPath $releaseDll -Algorithm SHA256).Hash.ToLowerInvariant()

    Write-Host '[harness] building non-artifact Windows full-peer presentation bundle -- loopback-only listener, offline/locked'
    cargo build --offline --locked --release --lib --features 'flutter,windows-full-peer-presentation-probe' --color never
    if ($LASTEXITCODE -ne 0) {
        Die "full-peer presentation Rust library build failed (exit $LASTEXITCODE)"
    }
    $probeTargetDllHash = (Get-FileHash -LiteralPath $releaseDll -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($probeTargetDllHash -ceq $normalDllHash) {
        Die 'full-peer presentation feature build did not replace the normal target DLL'
    }
    & $PYTHON_EXE build.py --flutter --skip-cargo
    if ($LASTEXITCODE -ne 0) {
        Die "full-peer presentation Flutter bundle build failed (exit $LASTEXITCODE)"
    }
    foreach ($path in @(
        (Join-Path $flutterRelease 'rustdesk.exe'),
        (Join-Path $flutterRelease 'librustdesk.dll')
    )) {
        if (-not (Test-Path -LiteralPath $path -PathType Leaf) -or
            (Get-OrdinaryPathItem ([IO.Path]::GetFullPath($path)) $true).Length -le 0) {
            Die "full-peer presentation bundle output is absent or empty: $path"
        }
    }
    New-Item -ItemType Directory -Path $probeOut | Out-Null
    Get-ChildItem -LiteralPath $flutterRelease -Force |
        Copy-Item -Destination $probeOut -Recurse -Force

    $distAfter = [ordered]@{}
    foreach ($file in @(Get-ChildItem -LiteralPath $dist -Recurse -File -Force | Sort-Object -Property FullName)) {
        $relative = $file.FullName.Substring($dist.TrimEnd('\').Length + 1).Replace('\', '/')
        $distAfter[$relative] = [ordered]@{
            size = [Int64]$file.Length
            sha256 = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        }
    }
    if (($distBefore | ConvertTo-Json -Depth 4 -Compress) -cne
        ($distAfter | ConvertTo-Json -Depth 4 -Compress)) {
        Die 'full-peer presentation build changed the release dist inventory or bytes'
    }
    $lockAfter = (Get-FileHash -LiteralPath $cargoLock -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($lockAfter -cne $lockBefore) {
        Die 'Cargo.lock changed during the full-peer presentation probe build'
    }
    $receipt = [ordered]@{
        format = 'rustdesk-windows-full-peer-probe-build-v1'
        source_commit = [string]$env:RUSTDESK_SOURCE_COMMIT
        source_tree = [string]$env:RUSTDESK_SOURCE_TREE
        probe_features = 'flutter,windows-full-peer-presentation-probe'
        probe_listener_policy = '127.0.0.1:21118'
        release_artifacts_unchanged = $true
        cargo_lock_sha256 = $lockAfter
        normal_target_dll_sha256 = $normalDllHash
        probe_target_dll_sha256 = $probeTargetDllHash
        probe_bundle_exe_sha256 = (Get-FileHash -LiteralPath (Join-Path $probeOut 'rustdesk.exe') -Algorithm SHA256).Hash.ToLowerInvariant()
        probe_bundle_dll_sha256 = (Get-FileHash -LiteralPath (Join-Path $probeOut 'librustdesk.dll') -Algorithm SHA256).Hash.ToLowerInvariant()
        release_dist = $distAfter
    }
    $json = ($receipt | ConvertTo-Json -Depth 6 -Compress) + "`n"
    [IO.File]::WriteAllText($receiptPath, $json, (New-Object Text.UTF8Encoding($false)))
    Write-Host "[harness] full-peer presentation probe bundle built separately: $probeOut"
}

Preflight
Build
Emit-Artifacts
Build-FullPeerPresentationProbe
