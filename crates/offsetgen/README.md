# offsetgen

Phase 1 of the RDP Wrapper for Windows 11 project. A **read-only** tool: it
inspects `termsrv.dll` and its public Microsoft symbols and prints where the
Terminal Services policy functions and licensing globals live. It changes no
file, service, or process.

## What it does

1. Reads the target `termsrv.dll`:
   - the four-part file version (used as the INI section name), and
   - the CodeView record (PDB name + GUID/age) from the debug directory.
2. Fetches `termsrv.pdb` from Microsoft's public symbol server (or a local
   cache) using the standard symsrv URL layout.
3. Resolves these functions by name and prints their RVAs:
   - `CDefPolicy::Query`                                   (connection limit)
   - `CSessionArbitrationHelper::IsSingleSessionPerUserEnabled` (same-user sessions)
   - `CEnforcementCore::GetInstanceOfTSLicense`            (local-only branch)
   - `CSLQuery::Initialize`                                (licensing state)
   - plus the licensing globals for the `-SLInit` INI block.

It stops there. Turning each resolved function into the exact in-memory edit the
wrapper applies is the next step, done per build and reviewed by a human before
any INI is written or anything is installed.

## Prerequisites

Rust is not yet installed on the dev machine. Install the toolchain first:

- Download `rustup` from <https://rustup.rs> and run it (installs `cargo`/`rustc`),
  or `winget install Rustlang.Rustup`.
- Restart the shell so `cargo` is on `PATH`.

## Build & run

```powershell
cargo build --release

# inspect the system termsrv.dll (default path), download symbols as needed
cargo run --release

# or point at a specific copy / an offline cache
cargo run --release -- --dll C:\path\to\termsrv.dll
cargo run --release -- --offline --symcache .\symcache

# read-only analysis helpers (print and exit):
cargo run --release -- --grep DefPolicy        # dump matching PDB symbols
cargo run --release -- --disasm DefPolicy       # disassemble a target function
cargo run --release -- --disasm 0xA9730         #   ...by purpose name or hex RVA

# emit a ready-to-use INI section for the running build (Phase 4):
cargo run --release -- --emit-ini               # section to stdout
cargo run --release -- --emit-ini --out sec.ini # clean section to a file
```

`--emit-ini` derives the `DefPolicy` patch site from disassembly (the InUse vs
MaxAllowed compare + the short conditional branch that guards the failure path)
and writes it with an `*Orig.x64` guard of the exact original bytes, plus the
`SLInit` hook + licensing-globals block. `DefPolicy` and `SLInit` are enabled;
`SingleUser` / `LocalOnly` are emitted disabled (not auto-enabled without the
same confidence). With `--out`, only the section is written to the file (the
inspection header stays on stdout), so `rdpwrap install` can append it directly.
A site that cannot be derived unambiguously is an error, never a guess.

`--disasm` bounds the function with its `.pdata` RUNTIME_FUNCTION entry and
annotates branch / RIP-relative targets with PDB names. It is how the per-build
INI patch offsets were derived (see `../../CHECKPOINT.md`).

Expected first-run output on the reference machine: file version
`10.0.26100.9818`, pdb `termsrv.pdb`, signature `7768F6CC2D688C3A1381D512BCF278301`,
then the resolved RVAs.

## Notes

- Dependency versions in `Cargo.toml` are starting points; the first `cargo
  build` may pick newer compatible patch releases.
- No user-identifying data is sent to the symbol server (generic client name,
  no email/username/machine details).
