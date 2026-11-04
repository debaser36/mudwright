---
id: ADR-0032
title: Write minidumps from a crash helper built on Embark's crash-handling crates
status: accepted
summary: The crash helper is the game executable started in a helper mode, built on crash-handler, minidumper, and minidump-writer, with dump_syms and minidump-stackwalk for symbols and reading dumps; no Crashpad, Breakpad, or own handler.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ENG-PLAT, ADR-0001]
---

# ADR-0032: Write minidumps from a crash helper built on Embark's crash-handling crates

## Context

ENG-DIAG decides that crashes that are not Rust panics, and hangs, are handled by a crash helper: a separate process that writes a minidump and a text report while the crashed process does almost nothing. This ADR chooses what the helper and the handler inside the game are built on. The constraints:

- Linux and Windows on x86-64 (ENG-GOAL), with the Windows build produced as ENG-PLAT defines.
- `panic = "abort"` in every runnable build (ENG-ARCH, Error handling and panics).
- No networking of any kind (ENG-GOAL, Non-goals); reports stay on the player's machine.
- Native code is wrapped once (ENG-ARCH-012), and simplicity ranks first (ENG-GOAL, Quality attributes).

Research as of 2026-11-04:

| Candidate | Status | Coverage | Build | Helper and network |
| --- | --- | --- | --- | --- |
| crash-handler, minidumper, minidump-writer (Embark, rust-minidump) | crash-handler 0.8.1 (2026-09); minidumper 0.11.0, minidump-writer 0.13.0 (2026-07); minidump-stackwalk 0.27.0 (2026-08); dump_syms 2.3.9 (2026-08) | Linux: SIGABRT, SIGBUS, SIGFPE, SIGILL, SIGSEGV, SIGTRAP, with an alternate signal stack per thread, which covers stack overflow. Windows: unhandled-exception filter, heap corruption, SIGABRT, pure-call and invalid-parameter handlers. minidump-writer calls its Windows support usable with care in production. | Pure Rust, no native build. | The helper can be the same executable, started with an argument. Local socket only: AF_UNIX on Linux and on Windows. |
| Crashpad, through sentry-native with uploads off | Crashpad untagged, active; sentry-native 0.17.5 (2026-10); the only Rust wrapper last released in 2021 | Similar exception set; no explicit stack-overflow handling on Windows. | CMake, C++17, zlib, libcurl on Linux; cross-building to MSVC from Linux is undocumented. | A separate `crashpad_handler` executable that must ship. Uploads off unless configured. |
| Breakpad | Active, autotools | Linux, Windows | No maintained Rust binding | In-process by default. |
| Own handler on OS APIs | — | As written | Linux needs an own minidump writer | Fully controlled |

Two platform facts hold for every option. On Windows, Rust's `abort()` uses fast-fail, which ends the process without running any in-process exception handler, so a panic or an allocation failure that aborts reaches no handler; the panic hook itself still runs. On Linux with Yama's `ptrace_scope` set to 1, the helper may read the game's memory only after the game names it with `PR_SET_PTRACER`. Sources are listed under References.

## Options

### Embark's crash-handling crates

- Pros: all Rust, so no new native build and no Windows cross-build problem. Released throughout 2026. The helper is the game executable in a helper mode, so nothing extra ships. Symbols come from dump_syms, which reads both DWARF and PDB, and dumps are read with minidump-stackwalk, all from one project.
- Cons: the Windows writer is less proven in production than Crashpad. Stack overflow on Windows relies on the exception reaching the top-level filter, which must be shown by test.

### Crashpad through sentry-native

- Pros: the most proven crash handler in production.
- Cons: a C++ build with CMake and libcurl, an undocumented Windows cross-build, a second executable to ship, and an own FFI wrapper to write and maintain. The same Windows fast-fail gap.

### Breakpad

- Pros: mature, widely used.
- Cons: no maintained Rust binding, autotools, and an in-process design by default.

### Own handler on OS APIs

- Pros: full control.
- Cons: on Linux it means writing the minidump format, which minidump-writer already does; on Windows, the same calls minidumper already makes.

## Decision

Embark's crash-handling crates. They are the only option that is pure Rust, released throughout 2026, and able to run the helper as the same executable, which keeps the build and the shipped files unchanged. Their weak spot, Windows maturity, is one Crashpad shares in part (fast-fail, stack overflow), and ENG-DIAG's crash tests cover it on both platforms.

## Consequences

- Required: the game starts itself in a helper mode early in Boot, as ENG-ARCH already does for cook mode, and connects to it over a local socket. The helper mode does nothing else.
- Required: the panic hook asks the helper for a minidump before the process aborts, on both platforms, so panics get a minidump too and the Windows fast-fail gap doesn't apply to them.
- Required: allocation failures go through the same request before aborting. Assumption: the engine's global allocator wraps the system allocator and requests the dump when an allocation fails, because the standard library's allocation-error hook is unstable.
- Required: on Linux, the game names the helper with `PR_SET_PTRACER` after starting it.
- Required: no other crate installs signal handlers or exception filters. Tracy's crash handler, for one, is disabled (ADR-0033).
- Release builds keep their debug symbols outside the shipped files. Assumption: the build turns each release's debug information into Breakpad symbol files with dump_syms and keeps them per build version; reading a player's minidump needs the files of that version.
- The pure-Rust crates build no native code, so ENG-ARCH-012 is unaffected. Their local sockets are inter-process, not network connections (ENG-DIAG-006).
- If the Windows writer proves unreliable, Crashpad can replace the helper behind the same core API, at the cost of a C++ build.

## References

- [crash-handling repository](https://github.com/EmbarkStudios/crash-handling): [same-executable helper example](https://github.com/EmbarkStudios/crash-handling/blob/main/minidumper/examples/diskwrite.rs), [Linux handler](https://raw.githubusercontent.com/EmbarkStudios/crash-handling/main/crash-handler/src/linux/state.rs), [Windows handler](https://raw.githubusercontent.com/EmbarkStudios/crash-handling/main/crash-handler/src/windows/state.rs), [IPC transports](https://raw.githubusercontent.com/EmbarkStudios/crash-handling/main/minidumper/src/ipc.rs).
- [minidump-stackwalk README](https://docs.rs/crate/minidump-stackwalk/latest/source/README.md), [dump_syms](https://github.com/mozilla/dump_syms).
- [std::process::abort](https://doc.rust-lang.org/std/process/fn.abort.html) and [Windows abort_internal](https://raw.githubusercontent.com/rust-lang/rust/master/library/std/src/sys/pal/windows/mod.rs): fast-fail on Windows; [Windows stack overflow handling in std](https://raw.githubusercontent.com/rust-lang/rust/master/library/std/src/sys/pal/windows/stack_overflow.rs).
- [MiniDumpWriteDump](https://learn.microsoft.com/en-us/windows/win32/api/minidumpapiset/nf-minidumpapiset-minidumpwritedump): call it from a separate process.
- [sentry-native backends](https://docs.sentry.io/platforms/native/configuration/backends/), [Crashpad Windows client](https://chromium.googlesource.com/crashpad/crashpad/+/HEAD/client/crashpad_client_win.cc), [crashpad_handler](https://chromium.googlesource.com/crashpad/crashpad/+/HEAD/handler/crashpad_handler.md).
