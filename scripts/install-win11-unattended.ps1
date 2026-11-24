<#
.SYNOPSIS
    Install Windows 11 into an existing Hyper-V VM with NO interactive keypress.

.DESCRIPTION
    Works around dead VMConnect keyboard/mouse input during setup by applying the
    Windows image straight to the VM's VHDX (DISM), making it UEFI-bootable, and
    dropping in an unattend.xml that automates OOBE. The VM then boots directly to
    the desktop — no DVD, no "Press any key", no setup clicks. After it's up, use
    Enhanced Session (Connect, then the enhanced-session toolbar button) for a
    working keyboard/mouse over RDP.

    Run from an ELEVATED PowerShell prompt on the Hyper-V host. The target VM is
    stopped and its disk is ERASED and reprovisioned.

.PARAMETER VMName
    The existing VM to provision. Default: RDPWrap-Test.

.PARAMETER IsoPath
    Windows 11 x64 ISO (the same one you downloaded).

.PARAMETER Edition
    Image name to apply. Default: 'Windows 11 Pro'.

.PARAMETER AdminUser / AdminPassword
    Local administrator created by the unattended OOBE. Defaults are for a
    DISPOSABLE TEST VM only — change them if you care.

.EXAMPLE
    .\install-win11-unattended.ps1 -IsoPath C:\Users\geocarlos\Downloads\Windows11_Client_x64_en-us_26300_9457.iso
#>

[CmdletBinding()]
param(
    [string]$VMName = 'RDPWrap-Test',
    [Parameter(Mandatory)][string]$IsoPath,
    [string]$Edition = 'Windows 11 Pro',
    [string]$AdminUser = 'tester',
    [string]$AdminPassword = 'Rdpwrap!2026'
)

$ErrorActionPreference = 'Stop'

function Assert-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    if (-not ([Security.Principal.WindowsPrincipal]::new($id)).IsInRole(
            [Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Run this from an elevated (Administrator) PowerShell prompt.'
    }
}

function Get-AssignedLetter {
    # Return a drive letter for a partition, assigning one if the FAT32/ESP
    # partition came up without a letter (a common cause of bcdboot failures).
    param([int]$DiskNumber, [int]$PartitionNumber)
    for ($i = 0; $i -lt 12; $i++) {
        $p = Get-Partition -DiskNumber $DiskNumber -PartitionNumber $PartitionNumber
        if ("$($p.DriveLetter)" -match '^[A-Za-z]$') { return [string]$p.DriveLetter }
        try { $p | Add-PartitionAccessPath -AssignDriveLetter -ErrorAction Stop } catch {}
        Start-Sleep -Milliseconds 500
    }
    throw "Could not assign a drive letter to disk $DiskNumber partition $PartitionNumber."
}

Assert-Admin
if (-not (Test-Path -LiteralPath $IsoPath)) { throw "ISO not found: $IsoPath" }

$vm = Get-VM -Name $VMName -ErrorAction Stop
if ($vm.State -ne 'Off') { Stop-VM -Name $VMName -TurnOff -Force }

# Remove checkpoints so the active disk is the base .vhdx, not a differencing
# .avhdx (Get-VMHardDiskDrive returns the .avhdx while a checkpoint exists).
Set-VM -Name $VMName -AutomaticCheckpointsEnabled $false -ErrorAction SilentlyContinue
$snaps = Get-VMSnapshot -VMName $VMName -ErrorAction SilentlyContinue
if ($snaps) {
    Write-Host "[*] Removing $($snaps.Count) checkpoint(s) and merging disks..."
    $snaps | Remove-VMSnapshot
}
# Wait for the merge to finish (the path drops back to .vhdx).
$deadline = (Get-Date).AddMinutes(10)
do {
    Start-Sleep -Seconds 2
    $vhd = (Get-VMHardDiskDrive -VMName $VMName | Select-Object -First 1).Path
} while ($vhd -like '*.avhdx' -and (Get-Date) -lt $deadline)

if (-not $vhd) { throw "VM '$VMName' has no hard disk attached." }
if ($vhd -like '*.avhdx') { throw "Checkpoints did not merge in time; disk is still $vhd" }
if (-not (Test-Path -LiteralPath $vhd)) { throw "VHDX not found: $vhd" }

Write-Host "[*] Target VM '$VMName', disk '$vhd'."
Write-Warning "This ERASES '$vhd' and installs Windows unattended."

$mountedIso = $false
$mountedVhd = $false
try {
    # --- Locate the install image inside the ISO ---
    $img = Mount-DiskImage -ImagePath $IsoPath -PassThru
    $mountedIso = $true
    Start-Sleep -Seconds 2
    $isoLetter = ($img | Get-Volume).DriveLetter
    $wim = Get-ChildItem "$isoLetter`:\sources" -Filter 'install.*' |
           Where-Object { $_.Name -in 'install.wim', 'install.esd' } | Select-Object -First 1
    if (-not $wim) { throw "No sources\install.wim or install.esd on the ISO." }

    $editions = Get-WindowsImage -ImagePath $wim.FullName
    $chosen = $editions | Where-Object { $_.ImageName -eq $Edition } | Select-Object -First 1
    if (-not $chosen) { $chosen = $editions | Where-Object { $_.ImageName -like '*Pro*' } | Select-Object -First 1 }
    if (-not $chosen) { $chosen = $editions | Select-Object -First 1 }
    Write-Host "[+] Applying image: $($chosen.ImageName) (index $($chosen.ImageIndex)) from $($wim.Name)"

    # --- Partition the VHDX (GPT: EFI + MSR + Windows) ---
    $disk = Mount-VHD -Path $vhd -Passthru | Get-Disk
    $mountedVhd = $true
    if ($disk.PartitionStyle -ne 'RAW') {
        Clear-Disk -Number $disk.Number -RemoveData -RemoveOEM -Confirm:$false
    }
    Initialize-Disk -Number $disk.Number -PartitionStyle GPT

    $dn = $disk.Number
    $efi = New-Partition -DiskNumber $dn -Size 300MB `
        -GptType '{c12a7328-f81f-11d2-ba4b-00a0c93ec93b}'
    New-Partition -DiskNumber $dn -Size 16MB `
        -GptType '{e3c9e316-0b5c-4db8-817d-f92df00215ae}' | Out-Null   # MSR
    $winp = New-Partition -DiskNumber $dn -UseMaximumSize `
        -GptType '{ebd0a0a2-b9e5-4433-87c0-68b6b72699c7}'

    $efiLetter = Get-AssignedLetter -DiskNumber $dn -PartitionNumber $efi.PartitionNumber
    $winLetter = Get-AssignedLetter -DiskNumber $dn -PartitionNumber $winp.PartitionNumber
    Format-Volume -DriveLetter $efiLetter -FileSystem FAT32 -NewFileSystemLabel 'System'  -Confirm:$false | Out-Null
    Format-Volume -DriveLetter $winLetter -FileSystem NTFS  -NewFileSystemLabel 'Windows' -Confirm:$false | Out-Null
    Write-Host "[+] Partitions: ESP=$efiLetter  Windows=$winLetter"

    # --- Apply the image and make it bootable ---
    Write-Host "[*] Applying Windows (several minutes)..."
    Expand-WindowsImage -ImagePath $wim.FullName -Index $chosen.ImageIndex -ApplyPath "$winLetter`:\" | Out-Null
    # Use the host's bcdboot; boot files are taken from the applied image.
    & "$env:SystemRoot\System32\bcdboot.exe" "$winLetter`:\Windows" /s "$efiLetter`:" /f UEFI
    if ($LASTEXITCODE -ne 0) { throw "bcdboot failed ($LASTEXITCODE)." }

    # --- Unattended OOBE: local admin, auto-logon once, skip all prompts ---
    $panther = "$winLetter`:\Windows\Panther"
    New-Item -ItemType Directory -Force -Path $panther | Out-Null
    $unattend = @"
<?xml version="1.0" encoding="utf-8"?>
<unattend xmlns="urn:schemas-microsoft-com:unattend">
  <settings pass="oobeSystem">
    <component name="Microsoft-Windows-International-Core" processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State">
      <InputLocale>en-US</InputLocale>
      <SystemLocale>en-US</SystemLocale>
      <UILanguage>en-US</UILanguage>
      <UserLocale>en-US</UserLocale>
    </component>
    <component name="Microsoft-Windows-Shell-Setup" processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State">
      <OOBE>
        <HideEULAPage>true</HideEULAPage>
        <HideOEMRegistrationScreen>true</HideOEMRegistrationScreen>
        <HideOnlineAccountScreens>true</HideOnlineAccountScreens>
        <HideLocalAccountScreen>true</HideLocalAccountScreen>
        <HideWirelessSetupInOOBE>true</HideWirelessSetupInOOBE>
        <ProtectYourPC>3</ProtectYourPC>
      </OOBE>
      <UserAccounts>
        <LocalAccounts>
          <LocalAccount wcm:action="add">
            <Name>$AdminUser</Name>
            <DisplayName>$AdminUser</DisplayName>
            <Group>Administrators</Group>
            <Password>
              <Value>$AdminPassword</Value>
              <PlainText>true</PlainText>
            </Password>
          </LocalAccount>
        </LocalAccounts>
      </UserAccounts>
      <AutoLogon>
        <Enabled>true</Enabled>
        <Username>$AdminUser</Username>
        <LogonCount>1</LogonCount>
        <Password>
          <Value>$AdminPassword</Value>
          <PlainText>true</PlainText>
        </Password>
      </AutoLogon>
      <TimeZone>UTC</TimeZone>
    </component>
  </settings>
</unattend>
"@
    Set-Content -LiteralPath (Join-Path $panther 'unattend.xml') -Value $unattend -Encoding UTF8
    Write-Host "[+] Unattended OOBE written (user '$AdminUser')."
}
finally {
    if ($mountedVhd) { Dismount-VHD -Path $vhd -ErrorAction SilentlyContinue | Out-Null }
    if ($mountedIso) { Dismount-DiskImage -ImagePath $IsoPath -ErrorAction SilentlyContinue | Out-Null }
}

# Boot order: hard disk first now that it's bootable.
try {
    $disk2 = Get-VMHardDiskDrive -VMName $VMName | Select-Object -First 1
    Set-VMFirmware -VMName $VMName -FirstBootDevice $disk2
} catch { Write-Warning "Could not set boot order: $($_.Exception.Message)" }

# Let Enhanced Session work after install (host-level toggle).
try { Set-VMHost -EnableEnhancedSessionMode $true } catch {}

Start-VM -Name $VMName
Write-Host ""
Write-Host "[+] VM '$VMName' is booting Windows unattended. Give it a few minutes."
Write-Host "    Connect:  vmconnect.exe localhost $VMName"
Write-Host "    Sign in:  $AdminUser / $AdminPassword  (auto-logon the first time)"
Write-Host "    For working keyboard/mouse, click the Enhanced Session button in the"
Write-Host "    VMConnect toolbar once the desktop is up."
