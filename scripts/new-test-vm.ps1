<#
.SYNOPSIS
    Create a disposable Hyper-V Windows 11 VM for testing the RDP Wrapper.

.DESCRIPTION
    Builds a Generation 2 VM with Secure Boot and a virtual TPM (both required
    by Windows 11), attaches a Windows 11 ISO, and boots it so you can install
    Windows manually. After the OS is installed and updated, take a snapshot
    (this script can do that later with -CheckpointOnly) so you can roll back
    after each wrapper test.

    This script does NOT install the wrapper or disable any security feature.
    Run it from an ELEVATED PowerShell prompt on the Windows 11 Pro host.

.PARAMETER IsoPath
    Path to a Windows 11 x64 ISO (download from Microsoft).

.PARAMETER VMName
    Name for the VM. Default: RDPWrap-Test.

.PARAMETER Path
    Folder to hold the VM and its VHDX. Default: D:\VMs (falls back to the
    system drive if D: is absent).

.PARAMETER MemoryGB, CpuCount, DiskGB
    VM sizing. Defaults: 4 GB dynamic RAM, 2 vCPUs, 64 GB dynamic disk.

.PARAMETER CheckpointOnly
    Skip creation; just take a named snapshot of an existing VM (-VMName).

.PARAMETER Force
    Remove an existing VM of the same name and/or a stale .vhdx left by a failed
    run before creating the new one.

.EXAMPLE
    .\new-test-vm.ps1 -IsoPath C:\iso\Win11_24H2.iso

.EXAMPLE
    # After installing Windows in the VM and getting it clean:
    .\new-test-vm.ps1 -VMName RDPWrap-Test -CheckpointOnly
#>

[CmdletBinding()]
param(
    [string]$IsoPath,
    [string]$VMName = 'RDPWrap-Test',
    # Default to the fixed drive with the most free space (a running VM needs a
    # memory-state file the size of its RAM plus a growing disk), not just D:.
    [string]$Path = $(
        $d = Get-PSDrive -PSProvider FileSystem |
             Where-Object { $_.Root -match '^[A-Za-z]:\\$' -and $_.Free -ge 40GB } |
             Sort-Object Free -Descending | Select-Object -First 1
        if ($d) { Join-Path $d.Root 'VMs' } else { "$env:SystemDrive\VMs" }
    ),
    [int]$MemoryGB = 4,
    [int]$CpuCount = 2,
    [int]$DiskGB = 64,
    [switch]$CheckpointOnly,
    [switch]$Force
)

$ErrorActionPreference = 'Stop'

function Assert-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    $p = [Security.Principal.WindowsPrincipal]::new($id)
    if (-not $p.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Run this script from an elevated (Administrator) PowerShell prompt.'
    }
}

function Assert-HyperV {
    $f = Get-WindowsOptionalFeature -Online -FeatureName Microsoft-Hyper-V-All -ErrorAction SilentlyContinue
    if (-not $f -or $f.State -ne 'Enabled') {
        Write-Warning 'Hyper-V is not enabled. Enable it (reboots the host) with:'
        Write-Host '    Enable-WindowsOptionalFeature -Online -FeatureName Microsoft-Hyper-V-All -All'
        throw 'Hyper-V not enabled.'
    }
}

Assert-Admin

if ($CheckpointOnly) {
    $snap = "clean-{0:yyyyMMdd-HHmm}" -f (Get-Date)
    Checkpoint-VM -Name $VMName -SnapshotName $snap
    Write-Host "[+] Snapshot '$snap' created for VM '$VMName'. Roll back with:"
    Write-Host "    Restore-VMSnapshot -VMName $VMName -Name '$snap' -Confirm:`$false"
    return
}

Assert-HyperV

if (-not $IsoPath) { throw 'Provide -IsoPath to a Windows 11 x64 ISO.' }
if (-not (Test-Path -LiteralPath $IsoPath)) { throw "ISO not found: $IsoPath" }

$null = New-Item -ItemType Directory -Force -Path $Path
$vhd = Join-Path $Path "$VMName.vhdx"

# Free-space preflight. A running VM needs a memory-state file the size of its
# RAM, and the install itself grows the (dynamic) VHDX. Require RAM + ~25 GB.
$driveRoot = [System.IO.Path]::GetPathRoot((Resolve-Path $Path).Path)
$freeGB = (Get-PSDrive -Name $driveRoot.TrimEnd(':\')).Free / 1GB
$needGB = $MemoryGB + 25
if ($freeGB -lt $needGB) {
    throw ("Not enough free space on {0}: {1:N1} GB free, need ~{2} GB (RAM + install headroom). `
Pick a bigger drive with -Path, e.g. -Path E:\VMs." -f $driveRoot, $freeGB, $needGB)
}

# Handle leftovers from a previous run. A failed New-VM can leave an orphan VHDX
# (New-VM refuses to overwrite it: 0x80070050 'The file exists'), and a VM may
# linger. -Force removes both; otherwise we stop with a clear message.
$existingVM = Get-VM -Name $VMName -ErrorAction SilentlyContinue
if ($existingVM -or (Test-Path -LiteralPath $vhd)) {
    if (-not $Force) {
        $what = @()
        if ($existingVM) { $what += "VM '$VMName'" }
        if (Test-Path -LiteralPath $vhd) { $what += "disk '$vhd'" }
        throw ("Already exists: {0}. Re-run with -Force to remove it, or use a different -VMName." -f ($what -join ' and '))
    }
    if ($existingVM) {
        if ($existingVM.State -ne 'Off') { Stop-VM -Name $VMName -TurnOff -Force }
        Remove-VM -Name $VMName -Force
        Write-Host "[*] Removed existing VM '$VMName'."
    }
    if (Test-Path -LiteralPath $vhd) {
        Remove-Item -LiteralPath $vhd -Force
        Write-Host "[*] Removed stale disk '$vhd'."
    }
}

Write-Host "[*] Creating Generation 2 VM '$VMName' in $Path ..."
New-VM -Name $VMName -Generation 2 -MemoryStartupBytes ($MemoryGB * 1GB) `
       -NewVHDPath $vhd -NewVHDSizeBytes ($DiskGB * 1GB) -Path $Path | Out-Null

Set-VM -Name $VMName -ProcessorCount $CpuCount `
       -DynamicMemory -MemoryMinimumBytes 2GB -MemoryMaximumBytes ($MemoryGB * 1GB) `
       -AutomaticCheckpointsEnabled $false -CheckpointType Standard

# Attach the install ISO and boot from it first.
Add-VMDvdDrive -VMName $VMName -Path $IsoPath
$dvd = Get-VMDvdDrive -VMName $VMName
Set-VMFirmware -VMName $VMName -FirstBootDevice $dvd

# Windows 11 requirements: Secure Boot (Microsoft template) + virtual TPM.
Set-VMFirmware -VMName $VMName -EnableSecureBoot On -SecureBootTemplate 'MicrosoftWindows'

# A vTPM needs a key protector. On a standalone host, create a local guardian
# that allows an untrusted root (fine for a disposable test VM).
$guardianName = 'RDPWrapTestGuardian'
$guardian = Get-HgsGuardian -Name $guardianName -ErrorAction SilentlyContinue
if (-not $guardian) {
    $guardian = New-HgsGuardian -Name $guardianName -GenerateCertificates
}
$kp = New-HgsKeyProtector -Owner $guardian -AllowUntrustedRoot
Set-VMKeyProtector -VMName $VMName -KeyProtector $kp.RawData
Enable-VMTPM -VMName $VMName

# Default Switch gives the guest NAT'd internet, which offsetgen needs to fetch
# termsrv's public symbols. (For LAN-only RDP tests you can add an Internal or
# Private switch instead/as well.)
$sw = Get-VMSwitch -Name 'Default Switch' -ErrorAction SilentlyContinue
if ($sw) {
    Connect-VMNetworkAdapter -VMName $VMName -SwitchName 'Default Switch'
} else {
    Write-Warning "No 'Default Switch' found; attach a switch manually (offsetgen needs internet for symbols)."
}

# Let the host copy files into the guest later (Copy-VMFile) once Windows is up.
Enable-VMIntegrationService -VMName $VMName -Name 'Guest Service Interface' -ErrorAction SilentlyContinue

Write-Host "[+] VM '$VMName' created. Next steps:"
Write-Host "    1. Start-VM -Name $VMName ; then: vmconnect.exe localhost $VMName"
Write-Host "       (press a key at 'Press any key to boot from CD or DVD...')"
Write-Host "    2. Install Windows 11, finish OOBE, then Windows Update."
Write-Host "    3. Snapshot the clean state:"
Write-Host "         .\new-test-vm.ps1 -VMName $VMName -CheckpointOnly"
Write-Host "    4. Copy the build artifacts into the guest, e.g.:"
Write-Host "         Copy-VMFile -Name $VMName -SourcePath .\target\release\rdpwrap.exe ``"
Write-Host "             -DestinationPath 'C:\RDPWrap\rdpwrap.exe' -FileSource Host -CreateFullPath"
Write-Host "       (also rdpwrap.dll, offsetgen.exe, and reference\ini\rdpwrap-win11-template.ini as rdpwrap.ini)"
Write-Host "    5. Inside the guest: add a Defender exclusion for the install dir, then run 'rdpwrap install'."
Write-Host "    After each test, roll back: Restore-VMSnapshot -VMName $VMName -Name <snapshot> -Confirm:`$false"
