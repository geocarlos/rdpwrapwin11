# RDP Wrapper for Windows 11: Implementation Plan

Source analysed: `stascorp/rdpwrap` @ `a5c64a4` (last INI update 2018-10-10).
Target: Windows 11 Pro, x64, 24H2-and-later (`termsrv.dll` 10.0.26100.x).
Reference machine: Windows 11 Pro 26H2, OS build 26300.9974, `termsrv.dll` 10.0.26100.9818.

> Scope: RDP Wrapper enables the Remote Desktop *host* role and concurrent
> sessions on desktop Windows editions for home / lab use. This plan is for the
> owner of the machine configuring their own PC. The installer makes an explicit,
> logged, fully reversible registry change under administrator control. It does
> not hide itself, disable security features, or touch any other system.

## 1. Summary

- The thing that enables multi-session is a small DLL (`rdpwrap.dll`, ~870 lines
  of C++). It registers as TermService's `ServiceDll`, loads the real
  `termsrv.dll`, adjusts a few policy values in memory at per-build offsets listed
  in an INI file, then forwards to the real service entry points. Everything else
  in the repo is tooling: installer, config GUI, loopback checker, offset tables.
- Why it fails on Windows 11: the mechanism still works; the data is stale. The
  offset table stops at Windows 10 1809 (`10.0.17763.1`). For an unrecognised
  build the DLL finds no INI section and changes nothing, leaving stock
  single-session behaviour. `termsrv.dll` also changes with most cumulative
  updates, so a static table ages out quickly.
- Recommended approach: rewrite in Rust, x64-only, in three parts — a wrapper
  DLL keeping the existing INI format, a CLI installer/uninstaller, and an
  offset finder that reads Microsoft's public symbols for the installed
  `termsrv.dll` and generates the INI section automatically. The finder is the
  piece the original never had, and the reason it needs constant hand-maintenance.
- On Windows 11 Pro the footprint is small: Pro is already a licensed RDP host,
  so the main thing most users need changed is the concurrent-connection limit.
  The SKU/licensing parts matter mainly for Home editions and can stay optional.

## 2. How RDP Wrapper works (the core)

### 2.1 Loading chain

```
SCM --start--> svchost.exe -k NetworkService -s TermService
     reads HKLM\...\Services\TermService\Parameters\ServiceDll
          |
          v
     rdpwrap.dll  (exports ServiceMain, SvchostPushServiceGlobals -- Export.def)
          |  first call to either export -> Hook()
          |    LoadLibrary("termsrv.dll")          <- original, untouched on disk
          |    read termsrv FILE version -> INI section "[maj.min.rel.build]"
          |    briefly suspend the other service threads
          |    apply the policy adjustments described by that INI section
          |    resume threads
          v
     forward to termsrv!SvchostPushServiceGlobals / termsrv!ServiceMain
```

Because `termsrv.dll` on disk is never modified, Windows Update does not break
the install itself; it can only make the INI section stale when it ships a new
`termsrv.dll`.

### 2.2 The four INI-driven interventions (reference/cpp-wrapper/RDPWrap.cpp L699-845)

| INI key | Target function in termsrv.dll | Effect | Needed on Win11 Pro? |
|---|---|---|---|
| `DefPolicyPatch` | `CDefPolicy::Query` | Lifts the default one-connection limit | Core |
| `SingleUserPatch` | `CSessionArbitrationHelper::IsSingleSessionPerUserEnabled` | Lets the same user hold more than one session | Optional |
| `LocalOnlyPatch` | `CEnforcementCore::GetInstanceOfTSLicense` | Skips the "local-only" licensing branch | Usually not on Pro -- verify in Phase 0 |
| `SLInitHook` | `CSLQuery::Initialize` | Rewrites licensing/SKU globals from the `[ver-SLInit]` section | Not for Pro; relevant for Home |

The remaining hooks (`SLGetWindowsInformationDWORD` in `slc.dll`, `New_Win8SL`,
`New_Win8SL_CP`) and the entire `[SLPolicy]` section apply only to NT 6.0 / 6.1 /
6.2 (Vista, 7, 8). They never execute on Windows 10 or 11.

### 2.3 What the installer does (reference/installer/RDPWInst.dpr)

1. Verifies TermService is svchost-hosted and `ServiceDll` is `termsrv.dll` or `rdpwrap.dll`.
2. Copies `rdpwrap.dll` + `rdpwrap.ini` to `%ProgramFiles%\RDP Wrapper\`, granting
   access to LocalSystem (`S-1-5-18`) and the SERVICE group (`S-1-5-6`).
3. Points `ServiceDll` (REG_EXPAND_SZ) at the wrapper.
4. Ensures `CertPropSvc` and `SessionEnv` are not disabled.
5. Restarts the TermService host process and any co-hosted services.
6. Sets registry: `fDenyTSConnections=0`, `Licensing Core\EnableConcurrentSessions=1`,
   `Winlogon\AllowMultipleTSSessions=1`, and the `AddIns` clipboard/DND keys.
7. Adds firewall rules for 3389 TCP/UDP.
8. `-w` downloads the INI from the upstream GitHub URL -- now stale (unchanged since 2018).

`RDPConf` (reference/rdpconfig/RDPConf.MainUnit.pas) is a registry front-end
(port, NLA via `SecurityLayer`/`UserAuthentication`, shadow mode,
`fSingleSessionPerUser`, `HonorLegacySettings`, hide-last-user) plus diagnostics
(wrapper installed? service state? is the `RDP-Tcp` listener up, via
`WinStationEnumerateW`?).

## 3. What's missing for Windows 11

### 3.1 No offsets for any Windows 11 build
Newest section is `[10.0.17763.1]` (Win10 1809). Windows 11 builds are
`10.0.22000+`, `22621/22631`, and `26100` (24H2/25H2/26H2). `Hook()` finds no
matching section and makes no change -- the "unsupported / single session" symptom.

### 3.2 The static table can't keep pace
`termsrv.dll` gets a new file version with most cumulative updates, and the file
version no longer tracks the OS build (reference machine: OS 26300.9974 but file
10.0.26100.9818). A hand-maintained GitHub table will always lag. This is an
architectural gap, not a one-time data refresh -- hence the offset finder in section 4.

### 3.3 The old per-build recipes don't match the current binary
A byte scan of the reference `termsrv.dll` (10.0.26100.9818) did not find the
field layout the Windows 10 `CDefPolicy::Query` recipe assumes -- the function is
compiled differently now. So new offsets must be derived per build. Conclusion:
Windows 11 needs its own per-build data, produced by tooling, not copied from the
Win10 table. The extracted Win10-1809 section is kept in `reference/ini/` as a
format example only.

### 3.4 Platform realities on current Windows 11
- x64 only. There is no 32-bit Windows 11; drop all `.x86` code paths, WOW64
  redirection handling, and x86 binaries.
- `rfxvmt.dll` missing on some editions caused "listener not working"
  historically -- keep the check.
- Smart App Control (when enforced) can block an unsigned user-mode service DLL;
  tamper protection guards Defender's own settings. Memory integrity / HVCI is
  *kernel-mode* code integrity and does NOT gate a user-mode DLL like
  `rdpwrap.dll`, so it is reported for awareness but is not an obstacle here. The
  installer must detect and clearly report all of these rather than fail
  opaquely, and must not try to turn them off.
- Antivirus is the real obstacle: Defender flags `rdpwrap.dll` as RDPWrap by
  content (signing does not change that). Document an exclusion step the user
  performs themselves; never work around detection silently.

## 4. Proposed architecture (Rust, x64)

Three crates in a workspace. Rust gives a modern toolchain, memory safety for the
parsing/installer logic, good PE/PDB crates, and no runtime dependency (unlike the
Delphi tools, which need the RAD Studio toolchain).

### 4.1 rdpwrap-dll -- the wrapper (cdylib)
- Exports `ServiceMain` and `SvchostPushServiceGlobals` (keep a `.def`).
- On first call: load `termsrv.dll`, read its file version, look up the INI
  section, apply the policy adjustments it describes, forward to the real exports.
- Keep the existing INI schema so community INIs and the finder's output are
  interchangeable. Parse with `rust-ini` or `configparser`.
- x64 only. Keep opt-in logging via `[Main] LogFile`.
- Crates: `windows` (official bindings), `rust-ini`.
- This is the sensitive component and the smallest. Ship it signed if possible;
  document the HVCI/AV implications honestly.

### 4.2 rdpwrap-cli -- installer / uninstaller / updater
- Port the RDPWInst.dpr flow (2.3) to Rust: service config, file deployment,
  registry, firewall, service restart, and a clean, fully reversible uninstall.
- Replace the stale hard-coded GitHub update URL with a configurable source, and
  integrate the offset finder so a fresh install self-generates its INI section
  when the build is unknown.
- Crates: `windows` (SCM/registry/service APIs) or `windows-service`.
- Honest diagnostics: HVCI on? tamper protection on? AV present? Pro vs Home?
  Report, don't bypass.

### 4.3 rdpwrap-offsetgen -- the offset finder (the new piece)
Removes the manual-maintenance bottleneck.
1. Read the installed `termsrv.dll`: file version + PE debug directory -> PDB
   name + GUID/age.
2. Fetch the matching PDB from Microsoft's public symbol server
   (`msdl.microsoft.com/download/symbols`), or use a local symbol path.
3. Resolve the target functions by name from the symbols (the four in 2.2) and
   compute their RVAs.
4. Locate the relevant instruction within each function, determine the minimal
   in-memory value adjustment, and emit a valid `[version]` + `[version-SLInit]`
   INI section in the existing format.
5. For `CSLQuery::Initialize`, resolve the global-variable RVAs for the
   `-SLInit` block.

- Crates: `pdb`, `object`/`goblin` (PE), `symsrv`/`reqwest` (symbol download),
  optionally `iced-x86` to analyse function instructions precisely instead of
  relying on brittle byte signatures.
- Running against public Microsoft symbols makes this robust to monthly
  `termsrv.dll` changes -- regenerate instead of waiting for a hand-patched table.
- Fallback: if symbols are unavailable, fall back to a signature scan (like the
  original) and report lower confidence. Never write an unverified section
  automatically -- a wrong offset will crash TermService.

### 4.4 rdpwrap-conf -- optional GUI
- Low priority. A `--status` subcommand on the CLI covers most needs (service
  state, listener via `WTSEnumerateSessions`, wrapper installed, build supported?).
- If a GUI is wanted later: `egui`/`tauri`; or keep the Delphi `RDPConf` as-is
  since it only touches documented registry values. Not on the critical path.

## 5. What to keep, adapt, or discard

### Keep (as reference, already copied into reference/)
- `RDPWrap.cpp` -- the canonical description of the four interventions and the load/hook flow.
- `RDPWInst.dpr` -- the install/uninstall sequence to port.
- `RDPConf.MainUnit.pas` -- the registry values and diagnostics to reproduce.
- `IniFile.cpp/.h`, `Export.def` -- INI schema and required DLL exports.
- Extracted Win10-1809 INI section + generic HOW-TO notes -- format example for the finder's output.

### Discard for the Win11 build
- All NT 6.x support: `SLGetWindowsInformationDWORD`/`slc.dll` hooks,
  `New_Win8SL`, `New_Win8SL_CP`, `[SLPolicy]`, `SLPolicyHookNT60/61`.
- All x86 / WOW64 code paths and 32-bit binaries.
- Vista/7 `rdpclip` embedding and the Vista x64 `reg.exe` ServiceDll workaround.
- Delphi `src-x86-binarymaster` (Pascal wrapper, superseded by the C++ one).
- `rdpwrap-arm-kb.ini` (ARM / Windows RT), the WiX MSI (`res/*.wxs`), legacy
  batch files, and committed build artifacts (`*.res`, `*.suo`, `*.dproj`,
  VS2013 `.sln/.vcxproj`). Not copied.
- `RDPCheck` -- `mstsc /v:127.0.0.2` does the same loopback test.
- The stale embedded/online INI table -- replaced by the finder.

### Too old to apply to a Windows 11 Pro machine
- Everything keyed to Windows XP / Server 2003 / Vista / 7 / 8 / 8.1 and the
  Win10 preview builds.
- The assumption that file version tracks OS build (3.2).
- The 2018 GitHub INI update endpoint.

### Defects in the C++ reference to fix during the port
- `RDPWrap.cpp` L305/L350: logs uninitialised `dw` instead of `*pdwValue`.
- L780-799 / L824-839: `strcmp` result used inverted (harmless today, wrong logic).
- L165: `OpenThread` failure returns NULL, not `INVALID_HANDLE_VALUE`.
- L524-530: `new` never returns NULL, so a missing/broken INI is not detected.
- L713-758: offsets are only checked against the lower bound of the image --
  add an upper-bound check against the `.text` section and verify the expected
  original bytes before writing anything.
- L60 and the INI default `LogFile=\rdpwrap.txt` write to the root of the system
  drive -- default to the install folder instead.
- `New_CSLQuery_Initialize` replaces the original function entirely, so any
  fields newer builds initialise there are skipped. Prefer calling the original
  first, then overriding values.

## 6. Phased plan

- Phase 0 -- Validate on the target (no code). On this machine, confirm which
  behaviours actually need changing on Pro: is lifting the connection limit
  enough for the goal (concurrent sessions for different users, or same-user
  multi-session)? Does the licensing/local-only branch matter at all? Record
  HVCI / tamper-protection / AV state. Output: the minimal set of adjustments.
  Quick win: rebuild the existing C++ DLL for x64 with a current MSVC and a
  hand-verified INI section to prove the patch set before porting.
- Phase 1 -- Offset finder (`rdpwrap-offsetgen`). Build this first; it de-risks
  everything. Target `10.0.26100.9818`, verify resolved RVAs against the binary,
  emit an INI section. Done when a generated section can be audited against the symbols.
- Phase 2 -- Wrapper DLL (`rdpwrap-dll`). Minimal, x64, INI-driven, forwarding
  exports. Validate with the Phase 1 INI in a VM with snapshots first.
- Phase 3 -- Installer CLI (`rdpwrap-cli`). Port the install/uninstall
  sequence; wire in the finder; add environment diagnostics and a clean rollback.
- Phase 4 -- Status/update and optional GUI. `--status`, configurable INI
  source, optional config front-end.
- Optional later: ARM64 Windows 11 support (same design, separate offsets).

### Testing
- Disposable Windows 11 Pro VM (Hyper-V) with a snapshot before each install.
- Checks: two RDP sessions with different users at once; `qwinsta` lists both;
  loopback via `mstsc /v:127.0.0.2`; wrapper log shows the applied section.
- Negative path: an unknown build must leave TermService running in stock
  single-session mode, never crash it.
- Uninstall restores `ServiceDll` to `%SystemRoot%\System32\termsrv.dll`; keep
  that manual recovery command in the README.

### Risks
- A wrong offset crashes the Terminal Services host. Always test in a VM.
- Security features may interfere: antivirus can quarantine the service DLL and
  enforced Smart App Control can block it; HVCI is kernel-mode and does not gate
  a user-mode DLL (reported for awareness). Detect and report all; do not disable
  them.
- Enabling concurrent RDP sessions on a client edition may conflict with the
  Windows licence terms; upstream says there is no definitive answer. That is the
  user's call, and the README should say so.

## 7. Repository layout (this folder)

```
rdpwrapwin11/
├── IMPLEMENTATION_PLAN.md          <- this document
├── LICENSE                         <- Apache-2.0 (from upstream)
└── reference/                      <- upstream sources relevant to Win11, for porting
    ├── cpp-wrapper/                <- RDPWrap.cpp, IniFile.*, Export.def, dllmain/stdafx/targetver
    ├── installer/                  <- RDPWInst.dpr (install/uninstall logic to port)
    ├── rdpconfig/                  <- RDPConf.MainUnit.pas (registry values + diagnostics)
    └── ini/
        ├── rdpwrap-kb-extract.txt       <- generic HOW-TO + annotated Win10-1809 section
        └── rdpwrap-win11-template.ini   <- cleaned x64-only INI skeleton for Win11
```
