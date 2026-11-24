# Checkpoint — RDP Wrapper for Windows 11

Last updated: 2026-11-24 (Phase 1 complete). Read this first to resume work.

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

## NEXT STEP (where to resume)

Phase 2 — `rdpwrap-dll` wrapper, then Phase 3 — `rdpwrap-cli` installer:
1. Installer MUST read the documented original bytes at each offset and refuse
   to write on mismatch (upper+lower bound checked). Original bytes above.
2. Reproduce install/registry/firewall steps from
   `reference/installer/RDPWInst.dpr` (firewall: 3389 Private profile / local
   subnet only; keep NLA).
3. Port the C++ wrapper (`reference/cpp-wrapper/`) fixing the bugs listed below;
   SLInit hook should call-original-then-override, not replace wholesale.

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
