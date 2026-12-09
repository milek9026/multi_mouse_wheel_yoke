# Multi Mouse Controller (multi_mouse_wheel_yoke)

Drive a virtual **Xbox 360 controller** on Windows with **several mice at once**.

![Rust](https://img.shields.io/badge/Rust-2021-orange?logo=rust)
![.NET](https://img.shields.io/badge/.NET-10-512BD4?logo=dotnet)
![Platform](https://img.shields.io/badge/platform-Windows-0078D6?logo=windows)
![HIDMaestro](https://img.shields.io/badge/virtual%20pad-HIDMaestro-lightgrey)
![License](https://img.shields.io/github/license/milek9026/multi_mouse_wheel_yoke)
![Release](https://img.shields.io/github/v/release/milek9026/multi_mouse_wheel_yoke?include_prereleases)

Multi Mouse Controller reads every connected mouse separately through the Windows Raw Input API, maps each mouse's X/Y movement to controller axes, and forwards the combined state to a virtual Xbox 360 pad created by [HIDMaestro](https://github.com/hifihedgehog/HIDMaestro).

## Architecture

```
mice ──Raw Input──► Rust app (main.rs) ──stdin "lx,ly,rx,ry,lt,rt"──► HidBridge.exe (C#) ──► HIDMaestro ──► virtual Xbox 360 pad
```

- **Rust app** – captures per-device mouse deltas, applies sensitivity/spring/reset, runs the interactive console.
- **HidBridge** – small .NET 10 process that owns the HIDMaestro controller. Rust sends it one line per update with six comma-separated floats in the range `0.0–1.0` plus a seventh integer: a bitmask of pressed pad buttons (bit 0 = A, 1 = B, 2 = X, 3 = Y, 4 = LB, 5 = RB, 6 = Back, 7 = Start, 8 = LS, 9 = RS, 10 = Guide, bits 16–19 = D-pad up/down/left/right); sending `quit` makes it exit.

## Features

Implemented in the code:

- Per-mouse input via Windows Raw Input (each physical mouse is a separate device, identified by order of first movement).
- Binding each mouse's X and Y movement to any of `LX LY RX RY LT RT` (or `NONE`).
- Multiple mice can feed the same axis; their contributions are summed and clamped.
- Per-mouse sensitivity for X and Y.
- **Spring**: when set above 0, the mouse's axis deflection decays towards neutral on a ~16 ms timer.
- **Reset button**: a mouse button (`LEFT`, `RIGHT`, `MIDDLE`, `X1`, `X2`) that zeroes that mouse's axes when pressed (`btn`).
- **Button mapping**: map a mouse button to a pad button (`A B X Y LB RB BACK START LS RS GUIDE UP DOWN LEFT RIGHT`) with `bindbtn`; presses and releases follow the mouse button, buttons from several mice are combined. The reset button takes precedence over a mapping on the same mouse button.
- **Mouse identification**: `identify <id>` assigns the mouse you move next to that ID; `devices` and `monitor` show what is detected.
- `--dry-run` flag: runs without the HIDMaestro bridge and prints the controller states, so input handling can be tried without administrator rights.
- Neutral state: sticks centered (`0.5`), triggers at `0.0`.
- `test` command that presses A and moves the left stick so browsers detect the pad.
- Presets and a JSON config file.
- Clean shutdown on `quit`, Ctrl+C, or end of stdin: config is saved and the bridge is asked to exit (killed after 3 s if it does not).
- Bridge auto-discovery in `HidBridge\bin\Release\net10.0` (see below).
- Console language: **English (default)** and Polish. Switch at runtime with `lang en` / `lang pl`; the choice is stored in `config.json`.
- The command list (`help`) is printed automatically at startup.

## Download (prebuilt)

1. Download `multi_mouse_controller-v<version>-win-x64.zip` from [Releases](https://github.com/milek9026/multi_mouse_wheel_yoke/releases).
2. Install the [.NET 10 Runtime](https://dotnet.microsoft.com/download/dotnet/10.0) (`Microsoft.NETCore.App`, x64) if you do not have it.
3. Extract the ZIP anywhere and keep its folder structure (`HidBridge\bin\Release\net10.0` must stay next to the EXE).
4. Run `multi_mouse_controller.exe` from a terminal started **as Administrator**.

The ZIP contains `HIDMaestro.Core.dll` (MIT) together with its license and third-party notices. The Rust EXE is linked with a static C runtime, so the Visual C++ Redistributable is not required.

## Requirements

- Windows 10/11, x64.
- **Administrator rights** – HIDMaestro needs an elevated token to create the controller and install its driver. Without it, `HidBridge.exe` exits with an `UnauthorizedAccessException` and the app stops.
- [.NET 10 Runtime](https://dotnet.microsoft.com/download/dotnet/10.0) to run the bridge.

To build from source you also need:

- [Rust](https://rustup.rs/) (stable, edition 2021) with the MSVC toolchain.
- [.NET 10 SDK](https://dotnet.microsoft.com/download) to build the bridge.
- `HIDMaestro.Core.dll` (tested layout: v2.4.2) from the [HIDMaestro releases](https://github.com/hifihedgehog/HIDMaestro). It is **not** included in the source repository (it is included in release ZIPs).

## Build

### Automatic (recommended)

Place `HIDMaestro.Core.dll` in the project root (next to `Cargo.toml`), then run:

```powershell
.\build.bat
```

The script builds the C# bridge, builds the Rust app in Release mode, and **copies `multi_mouse_controller.exe` to the project root**. It stops with an error if a step fails or if the DLL is missing.

### Manual compilation

1. Install the prerequisites listed above (Rust with MSVC toolchain, .NET 10 SDK).
2. Put `HIDMaestro.Core.dll` in the project root.
3. Build the bridge:
   ```powershell
   cd HidBridge
   dotnet build -c Release
   cd ..
   ```
   Output: `HidBridge\bin\Release\net10.0\HidBridge.exe`.
4. Build the Rust app:
   ```powershell
   cargo build --release
   ```
   Output: `target\release\multi_mouse_controller.exe`.
5. (Optional) Copy the EXE to the project root:
   ```powershell
   copy target\release\multi_mouse_controller.exe .
   ```

Either EXE location works, because the bridge is searched relative to the EXE's folder and its parent folders. `config.json` is created next to whichever EXE you run.

## Run

Start from an **elevated** terminal:

```powershell
.\multi_mouse_controller.exe
```

(or `.	arget
elease\multi_mouse_controller.exe` if you did not copy it). The command list is shown automatically on startup.

The app looks for `HidBridge.exe` in this order and uses the first match:

1. The path in the `MMC_BRIDGE_PATH` environment variable.
2. `HidBridge\bin\Release\net10.0\HidBridge.exe` relative to the EXE's folder and up to four parent folders (so `target\release\...` finds the project root), then relative to the current directory.
3. `HidBridge.exe` next to the main EXE.

The bridge is started with its own folder as working directory.

## Commands

| Command | Description |
|---|---|
| `list` | Show configured mice and their settings |
| `add <id>` / `remove <id>` | Add or remove a mouse configuration |
| `bind <id> <axisX> <axisY>` | Bind movement to `LX LY RX RY LT RT` or `NONE` |
| `sens <id> <x> <y>` | Sensitivity (0–20). `1.0` = 40 stick units per mouse count (about 800 counts for full deflection) |
| `spring <id> <0.0–0.95>` | Fraction of deflection removed every ~16 ms; `0` disables |
| `btn <id> <button>` | Reset button: `LEFT RIGHT MIDDLE X1 X2 NONE` |
| `bindbtn <id> <mouseBtn> <padBtn>` | Map a mouse button (`LEFT RIGHT MIDDLE X1 X2`) to a pad button (`A B X Y LB RB BACK START LS RS GUIDE UP DOWN LEFT RIGHT`), or `NONE` to unmap |
| `identify <id>` | Then move or click the mouse that should become `<id>` |
| `devices` | Show detected mouse devices and the IDs they got |
| `monitor` | Toggle a live log of mouse events (debug) |
| `test` | Press **A** and sweep the left stick for ~3 s. Use it to make a browser gamepad tester detect the pad |
| `reset` (or `0`) | Zero all axes |
| `save` | Write `config.json` |
| `preset save <name>` / `preset load <name>` | Store / restore all mouse settings |
| `lang <en\|pl>` | Switch console language |
| `help` | Command list (also shown at startup) |
| `quit` (or `exit`) | Save and exit |

Example:

```text
multi-mouse> bind 1 LX LY
multi-mouse> bind 2 RX RY
multi-mouse> sens 2 0.5 0.5
multi-mouse> spring 1 0.1
multi-mouse> btn 1 middle
multi-mouse> bindbtn 1 left a
multi-mouse> bindbtn 1 right rb
multi-mouse> preset save two-sticks
multi-mouse> save
```

Mouse IDs are assigned in the order mice first produce input after start (1, 2, …). IDs 1 and 2 are pre-configured by default (`LX/LY` and `RX/RY`). **Settings only apply to the ID of the mouse that really produces the input**, and one physical mouse can show up as several devices, so check which ID a mouse got: watch the `Detected mouse <id>` message, run `devices` or `monitor`, or force an assignment with `identify <id>` and then move the mouse you want.

## Configuration

`config.json` is stored next to the EXE and created on `save`/`quit`. If it is invalid, defaults are used and a warning is printed.

```json
{
  "language": "en",
  "active_mice": {
    "1": { "axis_x": "LX", "axis_y": "LY", "sens_x": 1.0, "sens_y": 1.0, "spring": 0.0, "reset_btn": "NONE", "buttons": { "LEFT": "A" } }
  },
  "presets": {}
}
```

Axis values are accumulated mouse deltas multiplied by sensitivity and a fixed scale of 40, in the range ±32768 (sticks) or 0–255 (triggers), converted to `0.0–1.0` for the bridge. Mouse movement bound to `LY`/`RY` is sign-inverted before sending; the resulting stick direction in a game has not been verified.

## Project layout

```
multi_mouse_controller/
├── LICENSE
├── Cargo.toml
├── .cargo/config.toml       # static CRT linking for MSVC
├── build.bat                # builds bridge + app, copies EXE to root
├── main.rs                  # Rust app
├── HidBridge/
│   ├── HidBridge.csproj
│   └── Program.cs           # HIDMaestro bridge
├── multi_mouse_controller.exe  # created by build.bat, not in git
├── HIDMaestro.Core.dll      # not in git – download separately
├── third_party/HIDMaestro/  # HIDMaestro LICENSE and third-party notices
└── .gitignore
```

## Troubleshooting

| Problem | Fix |
|---|---|
| `HidBridge.exe not found` | Run `dotnet build -c Release` in `HidBridge`, or set `MMC_BRIDGE_PATH`. The error lists every path checked. |
| `UnauthorizedAccessException ... Run the program elevated` | Start the terminal as Administrator. |
| Bridge build fails on `HIDMaestro.Core.dll` | Put the DLL in the project root (the `.csproj` references `../HIDMaestro.Core.dll`). |
| `HidBridge exited before READY` | Read the bridge error printed above it (driver install, permissions, missing runtime). |
| Website (gamepad tester) shows no controller | Browsers list a pad only after its first button press or axis movement. Open the tester page, run `test` in the app (as Administrator), or press a button / move a mouse bound to an axis. Also check `joy.cpl`: an `Xbox 360 Controller for Windows` must be listed. |
| `btn` / `bindbtn` / `bind` seem to do nothing | You are probably configuring a different mouse ID than the mouse you use. Run `devices` or `monitor`, or `identify <id>` and move your mouse. |
| Sticks barely move | Raise sensitivity, e.g. `sens 1 3 3` |
| Pad does not respond in a game | Verify bindings with `list`; check the controller in Windows `joy.cpl`. |

## Known limitations

- **Not verified end-to-end.** The Rust app and bridge build, and the app finds and launches the bridge (also from an extracted release ZIP). Actual controller output with real mice has **not** been tested in an elevated session during development of this revision. Reset-by-button, button mapping and `identify` are covered by unit tests (`cargo test --release`) and were exercised with injected mouse input in `--dry-run` mode only; they have not been confirmed on a real controller yet. Releases are marked as pre-release until that is confirmed.
- Mouse buttons also act in Windows as usual (a click still clicks); the wheel is not mapped.
- Button and D-pad output reaches HIDMaestro, but how a game or tester reads the D-pad (hat) has not been verified.
- Raw Input cannot distinguish a laptop touchpad from a mouse reliably; absolute-position devices (e.g. remote desktop, touch) are ignored.
- Mouse IDs depend on movement order and can change between runs.
- Axes accumulate; without `spring` they stay deflected until `reset` or the reset button.
- Only English and Polish are available for console messages.
- Only the `xbox-360-wired` profile is used.

## License

This project's code is released under the [MIT License](LICENSE). HIDMaestro is also MIT-licensed and carries its own third-party notices (including usbip-win2); its license and notices are kept in `third_party/HIDMaestro/`. Keep them if you redistribute HIDMaestro.

## Contributors

- [@milek9026](https://github.com/milek9026) – project author
- Claude (Anthropic AI assistant) – code, debugging and documentation support (see [AI Disclosure](#ai-disclosure))

## Credits / Acknowledgements

- [HIDMaestro](https://github.com/hifihedgehog/HIDMaestro) by its contributors – virtual controller SDK and driver.
- [`windows`](https://crates.io/crates/windows) crate by Microsoft, [`serde`](https://serde.rs/) and `serde_json`.

## AI Disclosure

Approximately 90% of the development process was AI-assisted. AI tools were used to support code generation, debugging, implementation planning, and documentation. The project was reviewed and developed through human direction and testing. This percentage is an estimate, not a measurement.
