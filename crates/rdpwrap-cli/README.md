# rdpwrap-cli — installer / status tool (Windows 11, x64)

Phase 3. Builds `rdpwrap.exe`, a console tool that installs the Phase 2 wrapper
and configures TermService, or reports state. x64 only.

## Commands

```
rdpwrap status        # read-only: TermService host, ServiceDll, service state,
                      #            termsrv.dll version, whether the build is supported
rdpwrap diagnose      # read-only: edition, HVCI, Smart App Control, tamper protection
rdpwrap install       # admin: deploy wrapper + configure TermService + firewall
rdpwrap uninstall     # admin: restore stock ServiceDll, remove files, remove rules
rdpwrap update        # admin: after a Windows Update, add the INI section for the
                      #        new termsrv.dll build and restart TermService
```

`status` and `diagnose` need no elevation and change nothing. `install`,
`uninstall` and `update` require an elevated prompt and ask for confirmation (skip
with `--yes`). All three accept `--dry-run` to print exactly what they would do
and make no changes.

`update` backs up the deployed INI, runs `offsetgen --emit-ini` (beside the exe;
symbols cached in `symcache\` beside the exe), appends the section, and restarts
TermService. If the service doesn't stay running it restores the backup. See
[After a Windows Update](../../README.md#after-a-windows-update).

Install options: `--dll <path>` / `--ini <path>` (default: beside the exe),
`--no-firewall`. Uninstall options: `--keep-firewall`.

## What `install` does

1. Preflight: TermService must be svchost-hosted and its `ServiceDll` must be the
   stock termsrv.dll or an existing rdpwrap.dll (never overwrites a third-party one).
2. Reports the security environment (HVCI / Smart App Control / tamper protection)
   and whether the source INI has a section for this termsrv.dll build.
3. Creates `%ProgramFiles%\RDP Wrapper\`, grants LocalSystem (S-1-5-18) and the
   SERVICE group (S-1-5-6) full control, copies `rdpwrap.dll` + `rdpwrap.ini`.
4. Points `ServiceDll` (REG_EXPAND_SZ) at the wrapper.
5. Sets `fDenyTSConnections=0`, `EnableConcurrentSessions=1`,
   `AllowMultipleTSSessions=1`.
6. Adds firewall rules for 3389 TCP/UDP — **Private profile, local subnet only**
   (not all profiles).
7. Sets TermService to auto-start and restarts it (stopping/restarting active
   dependents). If a graceful restart fails it tells you to reboot; it never kills
   processes.

`uninstall` reverses 1–4 and 6, restarts the service, and removes the files. It
intentionally leaves RDP itself enabled (adjust Remote Desktop settings if you
want it off).

## Safety

- Needs elevation for changes; refuses otherwise.
- Never disables antivirus, HVCI, Smart App Control, or tamper protection — it
  detects and reports them.
- The main obstacle is **antivirus**: Defender flags `rdpwrap.dll` as RDPWrap by
  content, so add an exclusion for the install directory before installing. HVCI
  (Memory Integrity) is kernel-mode and does **not** block a user-mode service
  DLL — it is reported for awareness only. Smart App Control, if enforced, does
  block unsigned user-mode binaries (it was off on the reference machine).
- Fully reversible: `uninstall` restores `ServiceDll` to
  `%SystemRoot%\System32\termsrv.dll`.
- **Test only in a disposable Windows 11 VM with a snapshot first.** A wrong
  offset in the INI can crash TermService.

## Build

```powershell
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
cargo build --release -p rdpwrap-cli     # -> target\release\rdpwrap.exe
```

Deploy `rdpwrap.exe`, `rdpwrap.dll` (from `rdpwrap-dll`), and an `rdpwrap.ini`
(from `reference/ini/`) together in one folder, then run `rdpwrap install` from
an elevated prompt.
