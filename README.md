# Ion

**A portable GPU monitor and curve editor for Windows x64.** Keep an eye on clocks and temperatures, then open Tuning when you want to work on a curve.

[Download Ion.exe](https://github.com/oshoubber/Ion/releases/latest/download/Ion.exe) · [Releases](https://github.com/oshoubber/Ion/releases) · [How updates work](docs/updates.md)

![Ion’s overview showing live GPU clock history and seven selectable readings](docs/overview.png)

## Get started

Save **Ion.exe** in a writable folder and run it. Ion reads NVIDIA telemetry through the installed driver. Sensor availability varies. Hardware tuning is experimental and restricted to a recognized RTX 5090 driver layout.

- **Overview** keeps one graph in focus. **Monitor** shows ten histories together, including power, fan RPM and VRAM. Detach and pin the compact monitor over other windows.
- **Tuning** lets you drag handles, type exact values, double-click to add a point and press Delete to remove one. Choose 1 or 15 MHz steps. Neighboring points move with you to keep the curve from dipping. Undo with **Ctrl+Z** and redo with **Ctrl+Shift+Z**.
- **Stock** overlays the driver’s base curve when Ion can verify it. **Reset** can reload the selected saved profile, restore the opening settings, or reset only the voltage/frequency curve and core offset. It leaves your memory offset intact.
- **Fan control** offers firmware auto, fixed speed and a temperature curve. Save up to five profiles and lock them against overwrites.

![Comparing the draft at 895 mV with the dotted green stock curve](docs/editor.png)

## Why it works this way

Ion opens in monitoring mode. Curve edits stay in a draft so you can compare settings before touching hardware. The editor keeps the driver’s detailed steps between sparse handles. A separate guard checks the proposed changes and starts a 15-second confirmation window. It attempts to restore the opening state on timeout, exit, lost sensor data or a temperature cutoff. Ion never applies a profile at sign-in.

The native Rust and GPUI interface samples sensors once a second, animates between readings and pauses main-window drawing when minimized. The pinned monitor uses a normal Windows window. Settings and profiles live in `%LOCALAPPDATA%\Ion`. Daily update checks are optional and installation requires your click.

<details>
<summary>See all ten monitoring graphs</summary>

![Ion monitoring clocks, voltage, temperature, usage, power, fan speed and memory](docs/monitor.png)

</details>

## Disclaimer

**Use at your own risk.** Live writes and recovery have not been validated on hardware. Tuning can cause instability, data loss or hardware damage. A driver crash or system freeze can prevent recovery. Save your work and close other tuners before starting a trial. Run `Ion.exe --rehearse` to try the controls with real readings and simulated writes. Screenshot values are examples from one card. Ion is independent of NVIDIA and MSI.

## Build

Use stable Rust for Windows x64 MSVC, Visual Studio C++ Build Tools and a Windows SDK with FXC and RC. Run `cargo test --release --locked` and `cargo build --release --locked`. The executable is in `target\release`. Add `--features rehearsal` to compile out hardware setters.

Built with [GPUI](https://github.com/zed-industries/zed), [IBM Plex Sans](assets/ibm-plex-sans-LICENSE.txt), [Lucide icons](assets/icons/LICENSE) and a shader adapted from [React Bits Lightfall](React-Bits-LICENSE.txt). The Windows platform and renderer patches are included under [platform](platform) and [renderer](renderer).
