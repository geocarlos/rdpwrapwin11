# rdpwrap-dll — RDP Wrapper service DLL (Windows 11, x64)

Phase 2 of the project (see `../../IMPLEMENTATION_PLAN.md`). Builds `rdpwrap.dll`,
which is registered as TermService's `ServiceDll`. svchost calls the exported
`ServiceMain` / `SvchostPushServiceGlobals`; on the first call the DLL:

1. reads `rdpwrap.ini` from its own directory,
2. loads the real `C:\Windows\System32\termsrv.dll` (never modified on disk),
3. reads its file version and looks up the matching `[maj.min.rel.build]` section,
4. freezes the other service threads,
5. applies the INI-driven patches, then
6. forwards to the real `termsrv.dll` export.

Only the x64 Windows 10/11 interventions are implemented: `DefPolicyPatch`,
`SingleUserPatch`, `LocalOnlyPatch` (byte patches) and `SLInitHook` (a function
hook). The dead Vista/7/8 `slc.dll` SL-policy hooks from the original C++ are not
ported.

## Safety properties

- **Original-byte verification.** Each byte patch and the SLInit hook check the
  bytes currently at the offset against an optional `*Orig.x64` value in the INI
  and *refuse* to write on mismatch — so a Windows Update that ships a new
  `termsrv.dll` makes the patch a no-op instead of a crash.
- **Bounds-checked offsets.** A code patch must lie wholly inside the module's
  code section (the original only checked `offset > base`).
- **Call-original-then-override.** The `CSLQuery::Initialize` hook un-hooks,
  calls the genuine initializer, re-hooks, then overrides the licensing globals,
  rather than replacing the function wholesale.
- **No unwinding across FFI.** The release profile aborts on panic.
- `termsrv.dll` on disk is never modified; only the in-memory image is patched.

## Build

```powershell
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
cargo build --release -p rdpwrap-dll     # -> target\release\rdpwrap.dll
cargo test  --release -p rdpwrap-dll     # INI parser tests
```

The export table is pinned to `ServiceMain` + `SvchostPushServiceGlobals` via
`rdpwrap.def` (`build.rs` passes it to the MSVC linker).

## Not yet done

Installation (registering the ServiceDll, deploying `rdpwrap.ini`, firewall,
registry, service restart) is Phase 3 (`rdpwrap-cli`). **Do not** load this DLL
into a live TermService except in a disposable Windows 11 VM with a snapshot.
