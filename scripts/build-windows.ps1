# Builds rustdesk.msi, rustdesk-setup.exe and rustdesk-viewer.exe on a Windows 11 without a network.
#
#     build-windows.ps1 [STEP...]     unpack natives program msi setup check; without a name, all of them
#     build-windows.ps1 test          the tests that say something only on Windows, on what was unpacked and compiled before
#
# The computer has the Build Tools of Visual Studio 2022 with C++, LLVM 15.0.6, Rust, Git and Python 3.11, all where their
# installers put them, and Flutter in C:\flutter. C:\wix holds the packages of WiX and the wheel of olefile, C:\natives the
# archives of the native libraries with make and nasm. On CDs come source.tar with the generated bridge, commit.txt with the
# commit and its tree, cargo-vendor.tar, cargo-vendor-config.toml and pub-cache.tar.
#
# Logs and products go to C:\out, and a failed step stops the build. `unpack` keeps what is already compiled. For a build that
# another one can be compared with, delete C:\src, C:\out, C:\inputs, C:\cargo-home and C:\vcpkg\installed before.
param([Parameter(ValueFromRemainingArguments = $true)][string[]]$Steps)
$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'
if (-not $Steps) { $Steps = 'unpack', 'natives', 'program', 'msi', 'setup', 'check' }
$S = 'C:\src'; $out = 'C:\out'; $app = "$S\flutter\build\windows\x64\runner\Release"
$tar = 'C:\Windows\System32\tar.exe'; $llvm = 'C:\Program Files\LLVM\bin'; $python = 'C:\Program Files\Python311\python.exe'
$env:VCPKG_ROOT = 'C:\vcpkg'; $env:LIBCLANG_PATH = $llvm; $env:RUSTDESK_LLVM_RC = "$llvm\llvm-rc.exe"
$env:CARGO_HOME = 'C:\cargo-home'; $env:CARGO_INCREMENTAL = '0'; $env:CARGO_TERM_COLOR = 'never'
$env:PUB_CACHE = 'C:\pub-cache'; $env:PUB_HOSTED_URL = 'https://pub.dev'; $env:CI = 'true'; $env:FLUTTER_SUPPRESS_ANALYTICS = 'true'
$env:LINK = '/Brepro'; $env:SOURCE_DATE_EPOCH = '1700000000'
# A compiler needs about 1 GiB.
$memory = (Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB
$env:CARGO_BUILD_JOBS = [string][Math]::Max(2, [Math]::Floor($memory) - 1)
New-Item -ItemType Directory $out -Force | Out-Null

function Log($text) { "$(Get-Date -Format HH:mm:ss) $text" | Tee-Object $out\build.log -Append }
function Die($text) { Log "FAILED $text"; exit 1 }
# Programs write progress to stderr, which PowerShell 5.1 would take for an error.
function Run($what, $log, [scriptblock]$do) {
    Log $what; $ErrorActionPreference = 'Continue'; $global:LASTEXITCODE = 0
    & $do 2>&1 | Out-File $out\$log -Encoding utf8 -Append
    if ($LASTEXITCODE -ne 0) { Die "$what ($LASTEXITCODE), see $log" }
}
function CdWith($file) {
    $drive = Get-PSDrive -PSProvider FileSystem | Where-Object { Test-Path ($_.Root + $file) } | Select-Object -First 1
    if (-not $drive) { Die "no CD has $file" }
    $drive.Root
}

function Unpack {
    $source = CdWith 'source.tar'; $packages = CdWith 'cargo-vendor.tar'
    $kept = @{ "$S\target" = 'C:\kept-target'; "$S\flutter\build" = 'C:\kept-flutter' }
    if (Test-Path $S) {
        foreach ($k in $kept.Keys) { if (Test-Path $k) { Move-Item $k $kept[$k] -Force } }
        cmd /c rmdir /s /q $S
    }
    New-Item -ItemType Directory $S | Out-Null
    Run 'source' 'unpack.log' { & $tar -xf "${source}source.tar" -C $S }
    foreach ($k in $kept.Keys) { if (Test-Path $kept[$k]) { Move-Item $kept[$k] $k } }
    Copy-Item "${source}commit.txt" $out -Force
    if (-not (Test-Path C:\cargo-vendor)) { Run 'crates' 'unpack.log' { & $tar -xf "${packages}cargo-vendor.tar" -C C:\ } }
    if (-not (Test-Path C:\pub-cache)) { Run 'Dart packages' 'unpack.log' { & $tar -xf "${packages}pub-cache.tar" -C C:\ } }
    New-Item -ItemType Directory C:\cargo-home -Force | Out-Null
    $config = (Get-Content "${packages}cargo-vendor-config.toml" -Raw) -replace 'directory = .*', 'directory = "C:/cargo-vendor"'
    Set-Content C:\cargo-home\config.toml "[net]`noffline = true`n$config" -Encoding ASCII
}

function Natives {
    $inputs = 'C:\inputs'
    if (Test-Path $inputs) { cmd /c rmdir /s /q $inputs }
    New-Item -ItemType Directory "$inputs\vcpkg-distfiles", "$inputs\make", "$inputs\nasm" | Out-Null
    Copy-Item C:\natives\libyuv-*.tar.gz $inputs
    Copy-Item C:\natives\libsodium-*.tar.gz, C:\natives\libvpx-*.tar.gz, C:\natives\opus-*.tar.gz "$inputs\vcpkg-distfiles"
    Run 'make' 'natives.log' { & $tar -xf C:\natives\windows-tools\msys2-make-4.4.1-2-x86_64.pkg.tar.zst -C "$inputs\make" }
    Run 'nasm' 'natives.log' { & $tar -xf C:\natives\windows-tools\nasm-2.16.03-win64.zip -C "$inputs\nasm" --strip-components 1 }
    if (Test-Path C:\vcpkg\installed) { cmd /c rmdir /s /q C:\vcpkg\installed }
    $path = $env:Path; $env:Path = "$inputs\make\usr\bin;$inputs\nasm;$path"
    Run 'native libraries' 'natives.log' {
        & 'C:\Program Files\Git\bin\bash.exe' /c/src/scripts/build-native-libraries.sh x64-windows-static /c/inputs /c/vcpkg
    }
    $env:Path = $path
}

# Both are installed by hand, and only rustup obeys rust-toolchain.toml.
function Versions {
    $pins = Get-Content "$S\scripts\pins.env"; Set-Location $S
    $pinned = @{}; foreach ($name in 'RUST_VERSION', 'FLUTTER_VERSION') { $pinned[$name] = ($pins | Select-String "^$name=""([^""]+)""").Matches[0].Groups[1].Value }
    $rust = "$(rustc --version)".Split(' ')[1]
    $flutter = (Get-Content C:\flutter\bin\cache\flutter.version.json -Raw | ConvertFrom-Json).frameworkVersion
    Log "Rust $rust, Flutter $flutter"
    if (-not "$rust.".StartsWith("$($pinned.RUST_VERSION).")) { Die "scripts\pins.env wants Rust $($pinned.RUST_VERSION)" }
    if ($flutter -ne $pinned.FLUTTER_VERSION) { Die "scripts\pins.env wants Flutter $($pinned.FLUTTER_VERSION)" }
}

# build.py also collects the licences and refuses programs that need what a fresh Windows does not have.
function Program {
    Versions
    Set-Location "$S\flutter"
    Run 'Dart packages' 'program.log' { flutter pub get --offline --enforce-lockfile }
    Set-Location $S
    Run 'program' 'program.log' { & $python build.py --flutter }
    if (-not (Test-Path "$app\rustdesk-privacy-cover.exe")) { Die 'the privacy cover is missing beside the program' }
    # The installed program and the viewer in a single file have a runner each, and neither may contain the other one.
    if (-not (Test-Path target\rustdesk-viewer-payload\rustdesk-viewer.exe) -or (Test-Path "$app\rustdesk-viewer.exe")) {
        Die 'the runner of the viewer is not where it belongs'
    }
}

function Msi {
    $vs = & 'C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe' -products * -latest -property installationPath
    Set-Location "$S\res\msi"
    Set-Content NuGet.Config -Encoding UTF8 ('<?xml version="1.0" encoding="utf-8"?><configuration><packageSources><clear />' +
        '<add key="wix" value="C:\wix" /></packageSources></configuration>')
    Run 'MSI sources' 'msi.log' { & $python preprocess.py --arp -d $app }
    Run 'MSI' 'msi.log' {
        & "$vs\MSBuild\Current\Bin\MSBuild.exe" msi.sln -restore -p:RestoreLockedMode=true -p:Configuration=Release `
            -p:Platform=x64 -p:TargetVersion=Windows10 -nodeReuse:false
    }
    # WiX writes the time and random numbers into the package. This replaces them by what the source gives.
    $commit, $tree = Get-Content $out\commit.txt -TotalCount 2
    $version = (Get-Content $S\FORK_VERSION -Raw).Trim()
    Copy-Item Package\bin\x64\Release\en-us\Package.msi $out\built.msi -Force
    # The canonicalizer leaves them read-only, and refuses to write over them.
    Remove-Item $out\rustdesk.msi, $out\rustdesk-msi.json -Force -ErrorAction SilentlyContinue
    $env:PYTHONPATH = (Get-Item C:\wix\olefile-*.whl).FullName
    Run 'canonical MSI' 'msi.log' {
        & $python $S\scripts\canonicalize-msi.py $out\built.msi --output $out\rustdesk.msi --contract-out $out\rustdesk-msi.json `
            --fork-version $version --source-commit $commit --source-tree $tree --target windows-x86_64
    }
    Remove-Item Env:PYTHONPATH, $out\built.msi
}

# Also the viewer in a single file: the package has a program for each.
function Setup {
    Set-Location $S
    New-Item -ItemType Directory target\rustdesk-setup-payload -Force | Out-Null
    Copy-Item $out\rustdesk.msi target\rustdesk-setup-payload\rustdesk-installer.msi -Force
    Run 'setup program' 'setup.log' { cargo build --offline --locked --release --package rustdesk-portable-packer }
    Copy-Item target\release\rustdesk-portable-packer.exe $out\rustdesk-setup.exe -Force
    Copy-Item target\release\rustdesk-viewer.exe $out\rustdesk-viewer.exe -Force
}

# What a program imports when it starts, and what later.
function Imports($path) {
    $lines = @(& "$llvm\llvm-readobj.exe" --file-headers --coff-imports --coff-load-config $path)
    if ($LASTEXITCODE -ne 0) { Die "$path is no program" }
    $found = @{ Import = @(); DelayImport = @(); Lines = $lines }; $table = ''
    foreach ($line in $lines) {
        if ($line -cmatch '^(Import|DelayImport) \{$') { $table = $Matches[1] }
        elseif ($table -and $line -cmatch '^  Name: (.+)$') { $found[$table] += $Matches[1].ToLowerInvariant() }
        elseif ($line -cmatch '^\S') { $table = '' }
    }
    $found
}

function MsiRows($database, $query) {
    $view = $database.GetType().InvokeMember('OpenView', 'InvokeMethod', $null, $database, @($query))
    $view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, @()) | Out-Null
    while ($row = $view.GetType().InvokeMember('Fetch', 'InvokeMethod', $null, $view, @())) {
        $row.GetType().InvokeMember('StringData', 'GetProperty', $null, $row, @(1))
    }
    $view.GetType().InvokeMember('Close', 'InvokeMethod', $null, $view, @()) | Out-Null
}

# Each of these faults would show only at somebody else's computer.
function Check {
    Set-Location $S
    # Only the libvpx in res\vcpkg has these texts. Another copy would decode frames of any size.
    $library = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes("$app\librustdesk.dll"))
    foreach ($text in 'Frame size beyond the allowed number of pixels', 'beyond allowed %d pixels') {
        if (-not $library.Contains($text)) { Die 'librustdesk.dll has another libvpx' }
    }

    # Setup runs as administrator from a folder that others can write to, and the viewer from any stick, so Windows must
    # not look for an import there. It never does for these. libs/portable/build.rs sets the linker options for the rest.
    $known = 'kernel32.dll', 'ntdll.dll', 'advapi32.dll', 'user32.dll', 'shell32.dll', 'ole32.dll', 'oleaut32.dll', 'ws2_32.dll'
    New-Item -ItemType Directory $out\setup -Force | Out-Null
    foreach ($program in @(@('rustdesk-setup.exe', 'msi.dll'), @('rustdesk-viewer.exe', 'bcrypt.dll'))) {
        $name, $delayed = $program
        Copy-Item $out\$name $out\setup
        $found = Imports $out\$name
        $strange = @($found.Import | Where-Object { $_ -notin $known -and $_ -notmatch '^api-ms-win-' })
        if ($found.Import -notcontains 'kernel32.dll' -or $strange) { Die "$name could load $strange from its own folder" }
        if ($found.DelayImport -notcontains $delayed -or -not ($found.Lines -match '^\s*DependentLoadFlags: 0x800$')) {
            Die "$name does not take its imports from System32 only"
        }
        $text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes("$out\$name"))
        if ($text.IndexOf('Microsoft.Windows.Common-Controls', [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            Die "$name names the Common-Controls assembly, which Windows can take from a folder beside it"
        }
    }
    Run 'imports of setup and viewer' 'check.log' { & $python scripts\windows-imports.py $out\setup }

    $installer = New-Object -ComObject WindowsInstaller.Installer
    $msi = $installer.GetType().InvokeMember('OpenDatabase', 'InvokeMethod', $null, $installer, @("$out\rustdesk.msi", 0))
    $version = & $python -I -S scripts\package-identity.py msi_version
    if ((MsiRows $msi "SELECT ``Value`` FROM ``Property`` WHERE ``Property`` = 'ProductVersion'") -cne $version) {
        Die "the MSI does not have version $version"
    }
    if (-not ((MsiRows $msi 'SELECT `FileName` FROM `File`') -match 'rustdesk-privacy-cover\.exe$')) { Die 'the MSI lacks the privacy cover' }
    # The service makes and protects its own directories (R-S11h). An installer that did would follow whatever a user
    # had put at that name in ProgramData.
    if (MsiRows $msi "SELECT ``Directory`` FROM ``Directory`` WHERE ``Directory`` = 'CommonAppDataFolder'") {
        Die 'the MSI places something below ProgramData'
    }
    $tables = MsiRows $msi 'SELECT `Name` FROM `_Tables`'
    if ($tables -notcontains 'File' -or ($tables | Where-Object { $_ -in 'LockPermissions', 'MsiLockPermissionsEx', 'Wix4SecureObject' })) {
        Die 'the MSI sets permissions'
    }
    Get-Item $out\rustdesk.msi, $out\rustdesk-setup.exe, $out\rustdesk-viewer.exe | ForEach-Object {
        Log "$($_.Name) $($_.Length) $((Get-FileHash $_.FullName).Hash.ToLowerInvariant())"
    }
}

# One at a time, like in scripts/fast: some tests share the password or count what the whole process has open.
function Test {
    Set-Location $S; $env:RUST_TEST_THREADS = '1'; $failed = @()
    foreach ($package in 'clipboard', 'hbb_common', 'rustdesk', 'rustdesk-portable-packer', 'rustdesk-msi-guard') {
        $global:LASTEXITCODE = 0; $ErrorActionPreference = 'Continue'
        # Setup asks for administrator rights, and its tests with it. The viewer does not.
        # The guard of the package is a workspace of its own. "@(...)" keeps a list: one word alone would become a text,
        # and splatting a text passes its letters.
        $what = @(switch ($package) {
            'rustdesk' { '--lib', '--features', 'flutter' }
            'rustdesk-portable-packer' { '--bin', 'rustdesk-viewer' }
            'rustdesk-msi-guard' { '--manifest-path', 'libs\msi_guard\Cargo.toml', '--target-dir', 'target' }
            default { '--lib' }
        })
        cargo test --offline --locked --package $package @what 2>&1 | Out-File $out\test-$package.log -Encoding utf8
        $result = Select-String -Path $out\test-$package.log -Pattern '^test result: .*' | Select-Object -Last 1
        Log "$package $($result.Matches.Value)"
        if ($LASTEXITCODE -ne 0) { $failed += $package }
    }
    if ($failed) { Die "tests of $failed, see the logs" }
}

$do = @{ unpack = 'Unpack'; natives = 'Natives'; program = 'Program'; msi = 'Msi'; setup = 'Setup'; check = 'Check'; test = 'Test' }
foreach ($step in $Steps) {
    if (-not $do[$step]) { Die "there is no step $step" }
    try { & $do[$step] } catch { Die "$step`: $_ $($_.ScriptStackTrace)" }
    Log "done: $step"
}
