# Finger sensor firmware (ESP32 + MAX30102)

Reference heart rate for the camera. The plan, the line format and the reasons are in
[`../docs/ESP32-PLAN.md`](../docs/ESP32-PLAN.md). Not yet run on hardware.

Wiring assumed: SDA on GPIO21, SCL on GPIO22, sensor address 0x57. The board is plugged into the
kiosk PC, so flashing goes through it: see "Flash and read workflow" in the plan.

## Toolchain (Windows, current user)

- rustup toolchain `esp`: the Xtensa Rust from the `esp-rs/rust-build` release (with its
  `rust-src`), unpacked to `%USERPROFILE%\.rustup\toolchains\esp`.
- Linker: `xtensa-esp-elf` GCC from the `espressif/crosstool-NG` release, unpacked to
  `toolchains\esp\xtensa-esp-elf`.
- `espflash` for flashing: `cargo binstall espflash`.

`espup` is not used: on Windows it writes `PATH` and `LIBCLANG_PATH` into the user's registry.

## Commands

```powershell
.\build.ps1                                   # release build, from any folder
cargo test --manifest-path esp32\Cargo.toml --lib   # host tests, from the repository root
```

Run the tests from outside this folder, so that `.cargo\config.toml` and
`rust-toolchain.toml` (the chip settings) do not apply.

Flashing writes to the board, so it is a manual step (the plan has the commands for the kiosk).
