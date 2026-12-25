# Building version 0.10.0

The applications are in [Source/Rust](../Source/Rust/). Use Windows x64, PowerShell 7, Node.js 24, Rust and Visual Studio C++ build tools. Run `./Build-Release.ps1` from Source/Rust to build the interfaces, executables and installers and run tests.

To package the complete ZIPs and installers, pass `-RuntimeRoot` pointing to compatible runtime files and `-OutputDirectory`. Building GPU bridges and redistributing third-party components requires suitable SDKs and their licenses. See [third-party notices](../Source/Rust/THIRD-PARTY.md).
