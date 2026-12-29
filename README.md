# Ion

**A portable GPU monitor and curve editor for Windows x64.** Keep an eye on clocks and temperatures, then open Tuning when you want to work on a curve.

[Download Ion.exe](https://github.com/oshoubber/Ion/releases/latest/download/Ion.exe) · [Releases](https://github.com/oshoubber/Ion/releases) · [How updates work](docs/updates.md)

![Ion’s overview showing live GPU clock history and seven selectable readings](docs/overview.png)

## Get started

Save **Ion.exe** in a writable folder and run it. Ion checks the installed NVIDIA driver for each control. **System → Copy GPU support** copies the model, driver and detected capabilities without the device ID or saved profiles.

**NVIDIA compatibility is experimental.** Monitoring uses available sensors. The curve editor recognizes compatible Pascal, Turing, Ampere, Ada and Blackwell voltage tables. Maxwell can use driver-reported global clock offsets. Power and fan controls are checked separately. A supported generation does not guarantee that a particular card or driver permits writes. If Ion cannot verify the curve, it leaves that control unavailable. Multiple NVIDIA adapters are monitoring-only on GPU 0.

- **Overview** keeps one graph in focus. **Monitor** shows ten histories together, including power, fan RPM and VRAM. Detach and pin the compact monitor over other windows.
- **Tuning** lets you drag handles, type exact values, double-click to add a point and press Delete to remove one. Choose 1 or 15 MHz steps. Neighboring points move with you to keep the curve from dipping. Undo with **Ctrl+Z** and redo with **Ctrl+Shift+Z**.
- **Stock** overlays the driver’s base curve when Ion can verify it. **Reset** can reload the selected saved profile, restore the opening settings, or reset only the voltage/frequency curve and core offset. It leaves your memory offset intact.
- **Fan control** offers firmware auto, fixed speed and a temperature curve. Save up to five profiles and lock them against overwrites.

![Comparing the draft at 895 mV with the dotted green stock curve](docs/editor.png)

**System tray.** Enable **Start in system tray** to launch with just the rocket icon, including at Windows sign-in. X and Alt+F4 hide Ion while monitoring and applied settings stay active. Click the rocket in the Windows notification area or launch Ion again to restore the window. To quit and revert your changes, right-click the rocket and choose **Exit Ion**, or use **Settings → Exit Ion**. The minimize button keeps Ion on the taskbar.

## Why it works this way

Ion opens in monitoring mode. Curve edits stay in a draft, preserving the driver’s detailed steps between handles. Choose **Apply**. Ion checks the current settings and asks for review if refreshing the curve would increase a positive offset or you requested a voltage boost. Only the tuning guard requests administrator access. If Windows asks for permission, approve the change to continue.

Choose **Keep** within 15 seconds. **Applied** means the settings stay active while Ion runs. Ion checks the clocks you changed through confirmation. After that it monitors the programmed settings and cooling, allowing reported MHz to vary. To undo applied changes, choose **Reset → Revert to previous settings**. Ion also attempts to revert on timeout, exit, changed controls, lost sensor data or a temperature cutoff. Sign-in tuning is off by default. It never prompts and can fail if the driver requires administrator access.

**Curve tools** includes **Smooth between**. Select a node, choose the tool and click another node, or simply Shift-click the second node. Ion smooths the draft between the two fixed endpoints at the current zoom. Ctrl+Z undoes the edit. **Move plateau** previews a new starting voltage for the flat section at the same frequency. **Flatten right** holds the selected frequency at higher voltages. Applying to the GPU remains separate.

Core and memory offsets step by 5 MHz. Fixed fan speed steps by 5 percentage points. Click a default label or double-click a track to reset a draft value. **Auto** returns control to the card. Measured speed can take several seconds to reach the requested target.

The native Rust and GPUI interface samples sensors once a second, animates between readings and pauses main-window drawing when minimized. The pinned monitor uses a normal Windows window. Settings and profiles live in `%LOCALAPPDATA%\Ion`. Daily update checks are optional and installation requires your click.

<details>
<summary>See all ten monitoring graphs</summary>

![Ion monitoring clocks, voltage, temperature, usage, power, fan speed and memory](docs/monitor.png)

</details>

## Moving a curve from another tuner

1. Open Ion with the tune active. In **Tuning**, unlock profiles, select an empty slot and choose **Capture**. Keep your original profile as a backup. Ion saves the detected driver points and their exact offsets alongside the handles. Older profiles containing only handles need a fresh capture for exact replay.
2. When ready for a live trial, disable the other tuner’s automatic profile, return to stock, close the tuner and reopen Ion. Select the captured slot and review **Apply**. Use **Keep** only if the system is behaving normally. Check stability under your own workloads before relying on the tune.
3. Choose **Reset → Revert to previous settings**. After Ion verifies the restore, **Settings → Start with Windows** and **Sign-in tuning → Enable** let you approve that exact saved profile. Approval is optional. Sign-in tuning skips the Keep prompt and waits ten seconds before applying. A different GPU, driver, plan, competing tuner or interrupted restore blocks automatic application. Turn off sign-in tuning to edit the approved slot.

Captures use Windows data protection and require the same Windows account, GPU and driver. **Voltage boost** is a separate driver percentage. It does not set a fixed voltage. The curve controls frequency targets at each voltage step.

## Disclaimer

**Use at your own risk.** One elevated RTX 5090 trial on driver 621.47 verified a temporary return to stock and automatic restoration of the original curve and memory offsets. A separate 40% fan trial verified that both fans returned to automatic control. Other settings, sign-in tuning and stability under load remain unverified. Tuning can cause instability, data loss or hardware damage. A driver crash or system freeze can prevent recovery. Save your work and close other tuners before starting a trial. Run `Ion.exe --rehearse` to try the controls with real readings and simulated writes. Screenshot values are examples from one card. Ion is independent of NVIDIA and MSI.

## Build

Use stable Rust for Windows x64 MSVC, Visual Studio C++ Build Tools and a Windows SDK with FXC and RC. Run `cargo test --release --locked` and `cargo build --release --locked`. The executable is in `target\release`. Add `--features rehearsal` to compile out hardware setters.

Built with [GPUI](https://github.com/zed-industries/zed), [IBM Plex Sans](assets/ibm-plex-sans-LICENSE.txt), [Lucide icons](assets/icons/LICENSE) and a shader adapted from [React Bits Lightfall](React-Bits-LICENSE.txt). The Windows platform and renderer patches are included under [platform](platform) and [renderer](renderer).
