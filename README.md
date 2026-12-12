# RDP Wrapper for Windows 11

Enable **concurrent Remote Desktop sessions** on Windows 11 Pro x64 — so the
owner can use the PC locally while one or two others connect over RDP at the same
time, on a private home LAN.

This is a ground-up Rust re-implementation of the idea behind
[`stascorp/rdpwrap`](https://github.com/stascorp/rdpwrap), which stopped at
Windows 10 1809 and no longer works on Windows 11. It does **not** modify
`termsrv.dll` on disk; it wraps the service and adjusts a few policy checks in
memory at load time, driven by a per-build INI section.

> **Status: validated in a VM.** All four components build, and the full flow was
> verified in a disposable Hyper-V Windows 11 Pro VM (build 10.0.26100.9444):
> `install` auto-generated the offsets with `offsetgen`, applied the patch without
> crashing TermService, and two concurrent RDP sessions ran at once. A wrong
> offset still crashes the Terminal Services host — **only run this in a disposable
> Windows 11 VM with a snapshot** until you've verified your build. See
> [Safety](#safety). Build with the static CRT (`.cargo/config.toml`, included) or
> the binaries need the VC++ redistributable on a clean Windows.

## How it works

```
svchost (TermService) --ServiceDll--> rdpwrap.dll
    on first call: load the real termsrv.dll, read its file version,
    find the [maj.min.rel.build] INI section, verify the original bytes,
    apply the patches in memory, then forward to the real service.
```

`termsrv.dll` on disk is never touched, so Windows Update can't break the install
itself — at worst it ships a new `termsrv.dll` and the old INI section no longer
matches, at which point the wrapper safely applies nothing and `rdpwrap update`
generates a section for the new build (see
[After a Windows Update](#after-a-windows-update)).

The only change strictly needed on Pro is lifting the default connection limit
in `CDefPolicy::Query`; the licensing/SKU parts matter mainly for Home editions
and ship disabled.

## Components (Rust workspace)

| Crate | Output | Purpose |
|-------|--------|---------|
| [`offsetgen`](crates/offsetgen/) | `offsetgen.exe` | Reads termsrv.dll, fetches its public PDB, resolves the policy functions by name, disassembles them, and **emits a verified INI section** (`--emit-ini`). Read-only. |
| [`rdpwrap-dll`](crates/rdpwrap-dll/) | `rdpwrap.dll` | The service DLL registered as TermService's `ServiceDll`. Applies the INI-driven patches in memory, with original-byte verification. |
| [`rdpwrap-cli`](crates/rdpwrap-cli/) | `rdpwrap.exe` | `install` / `uninstall` / `update` / `status` / `diagnose`. Configures the service, registry, and firewall; self-generates a section via `offsetgen` when a build is unknown. |

Each crate has its own README with details.

## Build

```powershell
# Rust (MSVC toolchain) required; cargo on PATH:
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
cargo build --release
# Artifacts in target\release\: offsetgen.exe, rdpwrap.dll, rdpwrap.exe
```

### Releases

Pushing a version tag builds the binaries on GitHub Actions and creates a
**draft** release:

```powershell
git tag v0.1.0        # must match `version` in Cargo.toml
git push origin v0.1.0
```

The zip contains the three binaries, `rdpwrap.ini` (copied from
[`reference/ini/rdpwrap-win11-template.ini`](reference/ini/)), README, LICENSE,
and `SHA256SUMS.txt`. Check the draft, then publish it on GitHub. A tag with a
hyphen (`v0.2.0-rc1`) is marked as a pre-release.

## Use (in a test VM)

Helper scripts in [`scripts/`](scripts/) provision a disposable Hyper-V Win11 VM:
`new-test-vm.ps1` (create VM + snapshot) and `install-win11-unattended.ps1`
(apply Windows with no interactive keypress, for when VMConnect input misbehaves).

1. Put `rdpwrap.exe`, `rdpwrap.dll`, `offsetgen.exe`, and an `rdpwrap.ini`
   (from [`reference/ini/`](reference/ini/)) together in one folder.
2. Inspect first — these need no admin and change nothing:
   ```
   rdpwrap status
   rdpwrap diagnose
   rdpwrap install --dry-run
   ```
3. Add Microsoft Defender exclusions (see [Antivirus](#antivirus)).
4. From an elevated prompt:
   ```
   rdpwrap install        # confirm, or --yes to skip the prompt
   ```
   If the running `termsrv.dll` build has no INI section, `install` runs
   `offsetgen` to generate one (needs internet for the public symbols, unless a
   PDB is already cached in `symcache\`).
5. Validate concurrent sessions, e.g. `mstsc /v:127.0.0.2`. Set `[Main] LogFile`
   in the INI to see which section was applied.
6. Reverse everything with `rdpwrap uninstall`.

## After a Windows Update

**Symptom:** a second user trying to connect gets *"The number of connections to
this computer is limited and all connections are in use right now"*, even
though concurrent sessions worked before.

**Cause:** a cumulative or security update replaced `termsrv.dll` with a new
build. The INI has no section for that build, so the wrapper patches nothing and
Windows goes back to its one-session limit. `rdpwrap status` shows
`Build supported : NO`, and the log (`[Main] LogFile`) shows
`No INI section [10.0.x.y] for this build; no patch applied`.

**Fix:** one command, from an elevated prompt, in the folder that holds
`rdpwrap.exe` and `offsetgen.exe`:

```powershell
rdpwrap update          # confirm, or --yes to skip the prompt; --dry-run to preview
```

`update`:

1. Checks that the wrapper is installed and reads the running `termsrv.dll`
   version. If the INI already has a section for it, it stops; there's nothing to do.
2. Backs up `%ProgramFiles%\RDP Wrapper\rdpwrap.ini` to `rdpwrap.ini.bak`.
3. Runs `offsetgen --emit-ini` against the new `termsrv.dll`. It downloads the
   public PDB, which needs internet, into `symcache\` beside the exe. Then it
   appends the generated `[10.0.x.y]` and `[10.0.x.y-SLInit]` sections.
4. Restarts TermService. **Active remote sessions are disconnected**; the
   local console session is not.
5. Waits a few seconds to confirm TermService is still running. If it isn't, it
   restores the backup INI and restarts again, which leaves you on single-session RDP
   rather than broken RDP.

The original-byte guards still apply: if the new build changed the code around
a patch site, the wrapper refuses to patch rather than crashing.

## Safety

- **Test only in a disposable Windows 11 VM with a snapshot.** A wrong offset
  crashes TermService. The wrapper verifies the exact original bytes at each
  patch site (`*Orig.x64` guards) and refuses to patch on mismatch, but treat
  that as a backstop, not a licence to run it on a machine you care about.
- **Fully reversible.** `uninstall` restores `ServiceDll` to
  `%SystemRoot%\System32\termsrv.dll`.
- **Security features are detected and reported, never disabled.** The tool does
  not touch antivirus, HVCI, Smart App Control, or tamper protection.
- **The real obstacle is antivirus.** Microsoft Defender flags `rdpwrap.dll` as
  `HackTool:Win32/RDPWrap` by content — signing does not change that. See
  [Antivirus](#antivirus).
- **HVCI (Memory Integrity) does *not* block this.** HVCI enforces *kernel-mode*
  code integrity; `rdpwrap.dll` is a user-mode service DLL, so HVCI being on is
  irrelevant to whether it loads. `diagnose` reports it only for awareness.
- **Smart App Control**, if *enforced*, does block unsigned user-mode binaries —
  then you would need to sign the DLL or turn SAC off. It was off on the
  reference machine.
- Firewall rules open 3389 on the **Private profile, local subnet only** — never
  all profiles. Keep NLA on and give each remote user their own password-
  protected account in the Remote Desktop Users group.

## Antivirus

Antivirus products detect RDP wrappers by what they do, not by who signed them.
Microsoft Defender reports `rdpwrap.dll` as **`HackTool:Win32/RDPWrap`**. A
"HackTool" label means the file can be misused; it does not mean malware was
found. This tool does not turn off or change any antivirus setting. Adding the
exclusion is up to you.

### Microsoft Defender

Run these from an elevated PowerShell **before** you download or unpack a
release, and before `rdpwrap install`:

```powershell
# Where you unpack the release zip (pick any folder):
Add-MpPreference -ExclusionPath "C:\Tools\rdpwrap"
# Where `rdpwrap install` copies rdpwrap.dll; TermService loads it from here:
Add-MpPreference -ExclusionPath "$env:ProgramFiles\RDP Wrapper"
```

Excluding only the install folder isn't always enough:

- **The download and unpack step gets scanned too.** If the zip or the files
  you unpack sit outside an excluded folder (for example in `Downloads`),
  Defender can quarantine `rdpwrap.dll` before `install` ever runs. Save the
  zip straight into the excluded folder, or restore the file from
  *Windows Security → Virus & threat protection → Protection history*.
- **Add the exclusion first.** If Defender has already quarantined the DLL,
  adding the exclusion afterwards won't bring the file back. Restore it, or
  copy it again.
- **Managed PCs can ignore local exclusions.** If Defender is managed by an
  organization (Intune or Group Policy), your local exclusions may be ignored
  or not allowed.
- **Unsigned files are blocked by SmartScreen.** Downloaded `.exe` files can
  show "Windows protected your PC". Run `Unblock-File` on the unpacked files,
  or choose *More info → Run anyway*.

When you uninstall, remove the exclusions:

```powershell
Remove-MpPreference -ExclusionPath "$env:ProgramFiles\RDP Wrapper", "C:\Tools\rdpwrap"
```

### Other antivirus products

Most other vendors detect it the same way, under names like `RiskWare`, `PUA`,
or `HackTool`. Look up how to add a folder or file exclusion in your product's
documentation and apply it to the same two folders. This project does not
maintain instructions for other vendors.

### Verifying a download

Each release includes a `.sha256` file for the zip and a `SHA256SUMS.txt` file
inside it. GitHub Actions builds both from the tagged source
([`.github/workflows/release.yml`](.github/workflows/release.yml)):

```powershell
Get-FileHash .\rdpwrap-win11-v0.1.0-x64.zip -Algorithm SHA256
```

If you don't want to trust prebuilt binaries, build from source (see
[Build](#build)). Your own build is detected the same way.

## Non-goals / notes

- x64 only. There is no 32-bit Windows 11; all `.x86` paths are dropped.
- The TermService `termsrv.dll` *file version* (e.g. `10.0.26100.9818`) does not
  track the OS build (e.g. `26300.x`) — the INI section name is the **file**
  version.
- This is for authorized use on your own machines. It relies on Microsoft's
  public symbols and ordinary documented Win32 APIs.

## Origin, scope, and how it was built

### Derived from RDP Wrapper Library

This project is derived from **[stascorp/rdpwrap](https://github.com/stascorp/rdpwrap)**
(the "RDP Wrapper Library" by Stas'M Corp.), which pioneered the approach of
wrapping TermService's `ServiceDll` to lift the concurrent-session limit without
patching `termsrv.dll` on disk. That project is licensed under Apache-2.0; this
one keeps the same license (see [`LICENSE`](LICENSE)) and the same INI schema, so
community INIs and this project's generated sections stay interchangeable. The
original C++/Delphi sources are kept under [`reference/`](reference/) as the
specification we worked from.

### Why this is not a fork

A GitHub fork would imply carrying the upstream codebase forward. It doesn't,
and wouldn't make sense to:

- It is a **ground-up rewrite in Rust**, sharing none of the original Pascal/C++
  source — only the idea, the INI format, and the Win32 mechanics.
- The architecture is different. The central problem that killed the original on
  modern Windows — a hand-maintained table of per-build offsets that always lags
  behind monthly `termsrv.dll` updates — is solved here by **deriving offsets
  from Microsoft's public symbols** (`offsetgen`) and having the installer
  **self-generate** a build's INI section when it's unknown. The upstream has no
  equivalent.
- It drops a large part of the original: all x86 code paths, WOW64 handling, and
  the Windows Vista/7/8 `slc.dll` SL-policy hooks — none of which apply to
  Windows 11.
- It adds safety the original lacked: original-byte verification and bounds
  checks before any patch, a call-original-then-override licensing hook, and a
  fully reversible installer.

So it is a clean re-implementation *informed by* and *compatible with* the
original, not a continuation of its code.

### Windows 11 only, x64 only

This was written for and tested on **Windows 11 Pro x64**. There is no 32-bit
Windows 11, and the legacy-OS code from the original is intentionally gone. It
has no design accommodation for Windows 10 or earlier; use the original project
for those.

### Built with Claude Code

Development relied heavily on **[Claude Code](https://claude.com/claude-code)**
(Anthropic's agentic coding tool) — from reverse-engineering `termsrv.dll` and
deriving the patch offsets, through implementing all four Rust crates, to
scripting and running the Hyper-V VM that validated the end-to-end install. The
work was done interactively with a human in the loop reviewing and directing
each step.

---

See [`IMPLEMENTATION_PLAN.md`](IMPLEMENTATION_PLAN.md) for the full design and
[`CHECKPOINT.md`](CHECKPOINT.md) for current state and the derived offsets.
