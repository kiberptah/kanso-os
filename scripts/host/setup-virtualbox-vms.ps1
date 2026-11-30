#Requires -Version 5.1
<#
.SYNOPSIS
    Idempotently provisions Kanso OS VirtualBox VMs (`kanso-build` and `kanso-test`)
    and relocates the Arch Linux installer ISO into VirtualBox's `_isos` directory.
.DESCRIPTION
    Matches the Stage 0 Build & Test VM specs in docs/build-vm-guide.md:
      - kanso-build: 8 vCPUs, 16 GB RAM, 80 GB dynamic VDI, UEFI, NAT SSH 127.0.0.1:2222 -> 22
      - kanso-test : 4 vCPUs,  8 GB RAM, 40 GB dynamic VDI, UEFI, NAT SSH 127.0.0.1:2223 -> 22
#>

[CmdletBinding()]
param(
    [string]$ArchIsoSourceDir = "",
    [int]$BuildCpus = 8,
    [int]$BuildRamMB = 16384,
    [int]$BuildDiskMB = 81920,
    [int]$TestCpus = 4,
    [int]$TestRamMB = 8192,
    [int]$TestDiskMB = 40960
)

$ErrorActionPreference = "Stop"

if (-not $ArchIsoSourceDir) {
    $ArchIsoSourceDir = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..")).Path
}

$vboxManage = "C:\Program Files\Oracle\VirtualBox\VBoxManage.exe"
if (-not (Test-Path $vboxManage)) {
    $cmd = Get-Command VBoxManage -ErrorAction SilentlyContinue
    if ($cmd) {
        $vboxManage = $cmd.Source
    } else {
        throw "VBoxManage.exe not found. Ensure VirtualBox is installed."
    }
}

function Invoke-VBox {
    param([Parameter(Mandatory)][string[]]$ArgsList)
    & $vboxManage @ArgsList
    if ($LASTEXITCODE -ne 0) {
        throw "VBoxManage failed (exit $LASTEXITCODE): $($ArgsList -join ' ')"
    }
}

# Detect VirtualBox default VM folder
$sysProps = & $vboxManage list systemproperties
$vmRootLine = $sysProps | Where-Object { $_ -match "^Default machine folder:\s+(.+)$" } | Select-Object -First 1
if (-not $vmRootLine) {
    throw "Unable to determine VirtualBox default machine folder."
}
$vmRoot = ($vmRootLine -replace "^Default machine folder:\s+", "").Trim()
$isoDir = Join-Path $vmRoot "_isos"
New-Item -ItemType Directory -Force -Path $isoDir | Out-Null

# Locate or relocate latest archlinux-*.iso
$archIsoPath = $null
$sourceIsos = Get-ChildItem -Path $ArchIsoSourceDir -Filter "archlinux-*.iso" -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending
if ($sourceIsos) {
    $latestSrc = $sourceIsos[0]
    $destIso = Join-Path $isoDir $latestSrc.Name
    if (-not (Test-Path $destIso)) {
        Write-Host "[INFO] Moving $($latestSrc.Name) -> $destIso"
        Move-Item -Path $latestSrc.FullName -Destination $destIso
    } else {
        Write-Host "[INFO] ISO already present at $destIso"
    }
    $archIsoPath = $destIso
} else {
    $existingIsos = Get-ChildItem -Path $isoDir -Filter "archlinux-*.iso" -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending
    if ($existingIsos) {
        $archIsoPath = $existingIsos[0].FullName
        Write-Host "[INFO] Using existing Arch ISO: $archIsoPath"
    } else {
        Write-Warning "No archlinux-*.iso found in '$ArchIsoSourceDir' or '$isoDir'. Attach an Arch ISO to kanso-build manually."
    }
}

$existingVmsRaw = & $vboxManage list vms
function Test-VmExists([string]$Name) {
    return [bool]($existingVmsRaw | Where-Object { $_ -match ('^"' + [regex]::Escape($Name) + '"') })
}

function Ensure-KansoVm {
    param(
        [string]$Name,
        [int]$Cpus,
        [int]$RamMB,
        [int]$DiskMB,
        [int]$VramMB,
        [int]$SshHostPort,
        [string]$AttachIsoPath,
        [bool]$AudioEnabled
    )

    if (Test-VmExists $Name) {
        Write-Host "[SKIP] VM '$Name' already exists."
        return
    }

    Write-Host "[INFO] Creating VirtualBox VM '$Name' (${Cpus} vCPUs, ${RamMB} MB RAM, $([math]::Round($DiskMB/1024)) GB VDI, UEFI, SSH 127.0.0.1:${SshHostPort}->22)..."
    $vmDir = Join-Path $vmRoot $Name
    $vdiPath = Join-Path $vmDir "$Name.vdi"

    Invoke-VBox @("createvm", "--name", $Name, "--ostype", "ArchLinux_64", "--register")
    Invoke-VBox @(
        "modifyvm", $Name,
        "--firmware", "efi",
        "--cpus", "$Cpus",
        "--memory", "$RamMB",
        "--vram", "$VramMB",
        "--graphicscontroller", "vmsvga",
        "--chipset", "ich9",
        "--ioapic", "on",
        "--rtcuseutc", "on",
        "--boot1", "disk",
        "--boot2", "dvd",
        "--boot3", "none",
        "--boot4", "none",
        "--nic1", "nat",
        "--natpf1", "ssh,tcp,127.0.0.1,$SshHostPort,,22",
        "--clipboard-mode", "bidirectional",
        "--audio-enabled", $(if ($AudioEnabled) { "on" } else { "off" })
    )

    Invoke-VBox @("createmedium", "disk", "--filename", $vdiPath, "--size", "$DiskMB", "--format", "VDI", "--variant", "Standard")
    Invoke-VBox @("storagectl", $Name, "--name", "SATA", "--add", "sata", "--controller", "IntelAhci", "--portcount", "2", "--bootable", "on")
    Invoke-VBox @("storageattach", $Name, "--storagectl", "SATA", "--port", "0", "--device", "0", "--type", "hdd", "--medium", $vdiPath, "--nonrotational", "on", "--discard", "on")

    if ($AttachIsoPath) {
        Invoke-VBox @("storageattach", $Name, "--storagectl", "SATA", "--port", "1", "--device", "0", "--type", "dvddrive", "--medium", $AttachIsoPath)
    } else {
        Invoke-VBox @("storageattach", $Name, "--storagectl", "SATA", "--port", "1", "--device", "0", "--type", "dvddrive", "--medium", "emptydrive")
    }

    Write-Host "[PASS] VM '$Name' created."
}

Ensure-KansoVm -Name "kanso-build" -Cpus $BuildCpus -RamMB $BuildRamMB -DiskMB $BuildDiskMB -VramMB 32 -SshHostPort 2222 -AttachIsoPath $archIsoPath -AudioEnabled $false
Ensure-KansoVm -Name "kanso-test"  -Cpus $TestCpus  -RamMB $TestRamMB  -DiskMB $TestDiskMB  -VramMB 128 -SshHostPort 2223 -AttachIsoPath $null -AudioEnabled $true

Write-Host ""
Write-Host "Registered VirtualBox VMs:"
& $vboxManage list vms
