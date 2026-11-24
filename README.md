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
matches, at which point the wrapper safely applies nothing (and the installer can
regenerate a section; see below).

The only change strictly needed on Pro is lifting the default connection limit
in `CDefPolicy::Query`; the licensing/SKU parts matter mainly for Home editions
and ship disabled.

## Components (Rust workspace)

| Crate | Output | Purpose |
|-------|--------|---------|
| [`offsetgen`](crates/offsetgen/) | `offsetgen.exe` | Reads termsrv.dll, fetches its public PDB, resolves the policy functions by name, disassembles them, and **emits a verified INI section** (`--emit-ini`). Read-only. |
| [`rdpwrap-dll`](crates/rdpwrap-dll/) | `rdpwrap.dll` | The service DLL registered as TermService's `ServiceDll`. Applies the INI-driven patches in memory, with original-byte verification. |
| [`rdpwrap-cli`](crates/rdpwrap-cli/) | `rdpwrap.exe` | `install` / `uninstall` / `status` / `diagnose`. Configures the service, registry, and firewall; self-generates a section via `offsetgen` when a build is unknown. |

Each crate has its own README with details.

## Build

```powershell
# Rust (MSVC toolchain) required; cargo on PATH:
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
cargo build --release
# Artifacts in target\release\: offsetgen.exe, rdpwrap.dll, rdpwrap.exe
```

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
3. Add a Microsoft Defender exclusion for `%ProgramFiles%\RDP Wrapper\` (see below).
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
  `HackTool:Win32/RDPWrap` by content — signing does not change that. Add an
  exclusion for the install directory yourself before installing.
- **HVCI (Memory Integrity) does *not* block this.** HVCI enforces *kernel-mode*
  code integrity; `rdpwrap.dll` is a user-mode service DLL, so HVCI being on is
  irrelevant to whether it loads. `diagnose` reports it only for awareness.
- **Smart App Control**, if *enforced*, does block unsigned user-mode binaries —
  then you would need to sign the DLL or turn SAC off. It was off on the
  reference machine.
- Firewall rules open 3389 on the **Private profile, local subnet only** — never
  all profiles. Keep NLA on and give each remote user their own password-
  protected account in the Remote Desktop Users group.

## Non-goals / notes

- x64 only. There is no 32-bit Windows 11; all `.x86` paths are dropped.
- The TermService `termsrv.dll` *file version* (e.g. `10.0.26100.9818`) does not
  track the OS build (e.g. `26300.x`) — the INI section name is the **file**
  version.
- This is for authorized use on your own machines. It relies on Microsoft's
  public symbols and ordinary documented Win32 APIs.

See [`IMPLEMENTATION_PLAN.md`](IMPLEMENTATION_PLAN.md) for the full design and
[`CHECKPOINT.md`](CHECKPOINT.md) for current state and the derived offsets.
