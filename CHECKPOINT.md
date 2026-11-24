# Checkpoint — RDP Wrapper for Windows 11

Last updated: 2026-11-24 (Phases 1–4 complete; VALIDATED in a VM). Read this first to resume work.

## ✅ End-to-end validation (2026-11-24)

Tested in a disposable Hyper-V Win11 Pro VM (built via `scripts/`). The VM's
termsrv was **10.0.26100.9444** — a DIFFERENT build from the dev machine's
26100.9818 — so the bundled INI had no section and `rdpwrap install` **auto-ran
offsetgen**, which downloaded this build's symbols and generated a section live.
The install applied without crashing TermService, and **two concurrent sessions
worked**: `quser` showed `tester` (console) and `tester2` (rdp-tcp#1) both Active
at once. Wrapper log confirmed, with no REFUSED (orig-byte guards passed):

- `Patch CDefPolicy::Query: wrote EB at 0xA3527`
- `SLInit: hooked CSLQuery::Initialize at 0xBA448` (hook fired, globals written)

These offsets differ from the dev build's (0xA9787 / 0xC0798), proving offsetgen
derives build-specific offsets. The self-healing Phase-4 pipeline works on a
build we never developed against — the central design goal.

Build note: binaries must be built with the **static CRT** (`.cargo/config.toml`)
or they fail on a clean Windows with 0xC0000135 (missing vcruntime140.dll).
Confirmed: a fresh Win11 VM lacked the VC++ runtime.

## Goal

Enable concurrent Remote Desktop sessions on **Windows 11 Pro x64** for a
household on a private LAN (owner uses the PC locally while 1–2 others connect
remotely at the same time). Port of `stascorp/rdpwrap`, which stops at Windows 10
1809 and no longer works on Win11. Design: Rust, x64-only. See
`IMPLEMENTATION_PLAN.md` for the full analysis and rationale.

## Reference machine

- Windows 11 Pro 26H2, OS build 26300.9974.
- `C:\Windows\System32\termsrv.dll` = **10.0.26100.9818** (x64).
- PDB: `termsrv.pdb`, signature `7768F6CC2D688C3A1381D512BCF278301`.
- Note: termsrv file version (26100.x) does NOT track the OS build (26300.x).

## Repo state

- `rdpwrapwin11` is its OWN git repo (branch `main`). The upstream `rdpwrap`
  repo at `C:\Users\geocarlos\workspace\rdpwrap` must NOT be modified.
- Last commit: `85ba0f9` "Initial commit: Win11 RDP Wrapper plan, reference
  sources, offset finder". Working tree clean.
- A commit hook (`block-coauthor.js`) rejects Claude attribution trailers — do
  not add `Co-Authored-By: Claude` / "Generated with Claude Code" to commits.
- `.gitignore` excludes `target/`, `symcache/`, `Cargo.lock`.

## Toolchain (installed)

- Rust via winget (`Rustlang.Rustup`). rustc/cargo 1.100.0,
  `stable-x86_64-pc-windows-msvc`. MSVC linker present (builds link fine).
- `cargo` is at `%USERPROFILE%\.cargo\bin`. In a fresh PowerShell it may not be
  on PATH yet — prepend it:
  `$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"`

## What works today

`crates/offsetgen` — a **read-only** tool. Reads termsrv.dll, fetches its public
PDB from Microsoft's symbol server, resolves target functions + globals by name,
prints RVAs. Changes nothing on the system.

Build / run:
```powershell
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
cd C:\Users\geocarlos\workspace\rdpwrapwin11
cargo build --release
cargo run --release                 # inspect C:\Windows\System32\termsrv.dll
cargo run --release -- --offline    # use cached PDB, no download
cargo run --release -- --grep DefPolicy   # dump matching symbols (debug)
```

Source map:
- `src/pe.rs` — PE file version + CodeView/PDB reference.
- `src/symsrv.rs` — PDB download/cache (msdl symbol server; generic UA, no PII).
- `src/symbols.rs` — resolve targets from the PDB (matches MSVC-mangled names).
- `src/main.rs` — CLI + report.

## Resolved offsets (termsrv.dll 10.0.26100.9818) — RVAs

Functions:
| Purpose    | Function                                                  | RVA     |
|------------|-----------------------------------------------------------|---------|
| DefPolicy  | CDefPolicy::Query                                         | 0xA9730 |
| SingleUser | CSessionArbitrationHelper::IsSingleSessionPerUserEnabled  | 0xCD890 |
| LocalOnly  | CEnforcementCore::GetInstanceOfTSLicense                  | 0x9F9D0 |
| SLInit     | CSLQuery::Initialize                                      | 0xC0798 |

Licensing globals (for the `[ver-SLInit]` INI block):
| Global             | RVA      |
|--------------------|----------|
| bInitialized       | 0x135350 |
| bServerSku         | 0x135354 |
| lMaxUserSessions   | 0x135358 |
| bAppServerAllowed  | 0x135360 |
| bRemoteConnAllowed | 0x13536C |
| bMultimonAllowed   | 0x135370 |
| ulMaxDebugSessions | 0x135378 |
| bFUSEnabled        | 0x13537C |

## Phase 1 step 4 — DONE

`offsetgen` gained a read-only `--disasm <purpose|0xRVA>` mode (uses `.pdata`
RUNTIME_FUNCTION bounds + `iced-x86`, annotates branch/RIP targets from the PDB;
`crates/offsetgen/src/disasm.rs`). All four functions disassembled; the INI
section `[10.0.26100.9818]` + `[10.0.26100.9818-SLInit]` is now written (no
longer commented out) in `reference/ini/rdpwrap-win11-template.ini`.

Derived patch sites (image-base RVAs):
| Patch      | Offset  | Original bytes | Edit        | Enabled | Notes                         |
|------------|---------|----------------|-------------|---------|-------------------------------|
| DefPolicy  | 0xA9787 | 75 14          | 75->EB (jmp)| yes     | jne->jmp, limit gate always passes |
| SingleUser | 0xCD890 | 48 89 5C 24 08…| Zero        | no      | default already 0 on Pro; optional |
| LocalOnly  | 0x9FA61 | 74 44          | 74->EB (jmp)| no      | Home-only; bypass IsLicenseTypeLocalOnly |
| SLInit     | 0xC0798 | (whole-func)   | hook        | yes     | writes -SLInit globals        |

CDefPolicy::Query: at func+0x54 `cmp r8d,r9d` (r8d=[rcx+63Ch]=InUse,
r9d=[rcx+638h]=MaxAllowed, confirmed by the "InUse=%d, MaxAllowed=%d" string);
func+0x57 `jne` → success. Original only fails when InUse==MaxAllowed, so a
1-byte opcode flip (jne→jmp) at 0xA9787 removes the limit. Only DefPolicy +
SLInit are enabled; on Pro that is sufficient.

## Phase 2 — DONE

`crates/rdpwrap-dll` (cdylib → `target/release/rdpwrap.dll`). Registered as
TermService's ServiceDll; on first `ServiceMain`/`SvchostPushServiceGlobals`
call it loads the real termsrv.dll, reads its file version, looks up the INI
section, freezes threads, applies patches, forwards. Exports pinned to exactly
`ServiceMain` + `SvchostPushServiceGlobals` via `rdpwrap.def` + `build.rs`.
Builds clean; clippy clean; INI parser unit-tested (`cargo test -p rdpwrap-dll`).

Modules: `ini.rs` (dependency-free INI reader), `log.rs` (opt-in, OFF unless
`[Main] LogFile` set — no more drive-root default), `sys.rs` (version/path,
guarded VirtualProtect writes, thread freeze with correct NULL check on
OpenThread), `patch.rs` (byte patches + SLInit hook), `lib.rs` (exports + Hook,
thread-safe `std::sync::Once` guard).

Bug fixes from the plan applied: original-byte verification + upper-bound check
before any write (refuse on mismatch); OpenThread NULL vs INVALID_HANDLE_VALUE;
SLInit hook call-original-then-override (un-hook/call/re-hook, not wholesale);
safe log default; panic=abort so no unwinding across the svchost FFI boundary.
INI now carries `*Orig.x64` guards (`DefPolicyOrig=7514`, `LocalOnlyOrig=7444`,
`SLInitOrig=40574881ECA0050000488B05`).

## Phase 3 — DONE

`crates/rdpwrap-cli` (bin → `target/release/rdpwrap.exe`). Subcommands:
`status` and `diagnose` (read-only, no admin); `install` and `uninstall`
(elevated, confirm unless `--yes`, `--dry-run` supported). Builds clean; clippy
clean. Verified the read-only paths on this machine: `status` reports
svchost-hosted / not-installed / running / termsrv 10.0.26100.9818; `diagnose`
reports Windows 11 Pro, HVCI on (kernel-mode — does NOT gate a user-mode service
DLL; reported for awareness only), SAC off. The real runtime obstacle is
antivirus (Defender flags rdpwrap.dll as RDPWrap by content) — add an exclusion
for the install dir before installing. `install --dry-run` confirms the source
INI has the `[10.0.26100.9818]` section.

Modules: `admin.rs` (token elevation), `registry.rs` (ServiceDll get/set via
winreg, REG_EXPAND_SZ; fDenyTSConnections/EnableConcurrentSessions/
AllowMultipleTSSessions), `service.rs` (SCM: state, auto-start, graceful restart
stopping+restarting active dependents — never kills processes), `deploy.rs`
(create dir + icacls grant S-1-5-18/S-1-5-6, copy/remove files), `firewall.rs`
(netsh, 3389 TCP/UDP, **Private profile + localsubnet only**), `diag.rs`
(read-only HVCI/SAC/tamper/edition; edition corrected to Win11 via build>=22000
since ProductName still says "Windows 10"), `termsrv.rs` (version + INI-section
check), `main.rs`.

Deps: clap, winreg 0.52, windows-sys 0.59 (Services/Security/Threading/
LibraryLoader).

## REMAINING WORK / where to resume

1. **Runtime validation (critical, not yet done).** Install has NEVER been run.
   Test ONLY in a disposable Win11 VM with a snapshot: deploy `rdpwrap.exe` +
   `rdpwrap.dll` + an `rdpwrap.ini` (from `reference/ini/`) in one folder, run
   `rdpwrap install` elevated, then validate concurrent sessions via
   `mstsc /v:127.0.0.2`. Set `[Main] LogFile` to see the applied section. Add a
   Defender exclusion for the install dir first (it flags rdpwrap.dll as RDPWrap).
   HVCI being on does NOT block this user-mode DLL; only SAC (off here) or AV do.
2. **Ship a real `rdpwrap.ini`.** Today the per-build section lives in
   `reference/ini/rdpwrap-win11-template.ini`. Decide whether the installer ships
   that file or generates it (see 3).
3. **Optional:** code-sign the DLL — helps only with SAC / SmartScreen and AV
   friction (NOT HVCI, which is kernel-mode); `--update` for a configurable INI
   source (replace the dead 2018 GitHub URL); richer listener check
   (WinStationEnumerate) in `status`.

## Phase 4 — DONE

offsetgen gained `--emit-ini [--out PATH]` (`crates/offsetgen/src/emit.rs`): it
**derives** the DefPolicy patch site from disassembly — the InUse/MaxAllowed
`cmp r32,r32` whose operands both trace to memory loads, immediately followed by
a 2-byte conditional branch — and flips that branch (jmpshort). It writes the
section with `*Orig.x64` byte guards, the SLInit hook + prologue guard, and the
globals block; DefPolicy+SLInit enabled, SingleUser/LocalOnly disabled (not
auto-enabled). An ambiguous/absent site is an error, never a guess. Verified:
the auto-generated section byte-for-byte matches the hand-derived Phase-1 values
(DefPolicyOffset=A9787, Orig=7514, SLInitOrig=40574881ECA0050000488B05, all
global RVAs). With `--out`, only the clean section goes to the file.

`rdpwrap install` now self-generates: if the deployed rdpwrap.ini lacks a
section for the running termsrv build, it runs `offsetgen.exe` (if present
beside `rdpwrap.exe`) with `--emit-ini --out <tmp>` and appends the result
(`generate_section_into` in `crates/rdpwrap-cli/src/main.rs`). Ship offsetgen.exe
alongside rdpwrap.exe to enable this; the wrapper's orig-byte guards keep a wrong
section from ever being applied. offsetgen needs the public PDB (network unless
cached in `symcache/`).

Note: a benign build warning — rdpwrap.dll and rdpwrap.exe both derive
`rdpwrap.pdb` (output filename collision on the .pdb only; the real artifacts are
distinct). Cosmetic; resolve later by renaming a target's pdb if it ever hard-errors.

CertPropSvc/SessionEnv "not disabled" check from RDPWInst.dpr was NOT ported
(they are not disabled by default on Win11); add if a target machine has them off.

## Hard rules / cautions

- A wrong offset crashes the TermService host. Test ONLY in a disposable Win11
  VM with a snapshot before touching the real service.
- Firewall: open 3389 on the Private profile / local subnet only — never all
  profiles (the old installer did `profile=any`).
- Keep NLA on; give each remote user their own password-protected account in the
  Remote Desktop Users group.
- Do not disable/bypass AV, HVCI, Smart App Control, or tamper protection —
  detect and report them instead. Expect AV to flag the wrapper DLL; the user
  adds an exclusion themselves.
- On Pro, only the DefPolicy (connection-limit) change is strictly needed;
  SingleUser is optional; LocalOnly/SLInit are mainly for Home editions.
- Nothing is committed with Claude attribution (see hook above).

## Bugs to fix when porting the C++ reference (from the plan)

Uninitialized `dw` logged; inverted `strcmp` logic; `OpenThread` NULL vs
INVALID_HANDLE_VALUE; `new` never NULL (INI load not checked); offsets only
lower-bound-checked (add upper-bound + verify original bytes); default
`LogFile=\rdpwrap.txt` writes to drive root; `New_CSLQuery_Initialize` replaces
the original wholesale (prefer call-original-then-override).
