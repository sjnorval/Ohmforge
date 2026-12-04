#!/usr/bin/env bash
# Build the esp-hal I2C firmware (24LC02B EEPROM, BME280) and its flash
# images.
#
# Needs: Rust 1.95.0 with the riscv32imc-unknown-none-elf target (rustup
# installs both from rust-toolchain.toml) and espflash 4.7.0 (`cargo install
# espflash@4.7.0 --locked`, or a release binary; set ESPFLASH to its path).
#
# Outputs (committed, mode 644):
#   partitions.bin    espflash's default partition table, flash 0x8000
#   i2c_eeprom.bin    the EEPROM app (ESP-IDF app image), flash 0x10000
#   i2c_bme280.bin    the BME280 app, flash 0x10000
# They are cut from `espflash save-image --merge` for a 4 MB flash; the ELF
# stays in target/. The merged image also starts with espflash's ESP-IDF
# second-stage bootloader, which is Espressif's (Apache-2.0) and is not
# committed (see ../esp32c3-esp-hal-adc-pwm/build.sh for the check against
# the fetched bootloader).
set -euo pipefail
cd "$(dirname "$0")"
ESPFLASH="${ESPFLASH:-espflash}"
want="espflash 4.7.0"
have="$("$ESPFLASH" --version)"
[ "$have" = "$want" ] || { echo "error: need $want, found $have" >&2; exit 1; }

# The ESP-IDF app descriptor records a build date and time: pin them
# (2026-01-01 00:00:00 UTC) so rebuilds are byte-identical.
export SOURCE_DATE_EPOCH=1767225600
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
# Arrays from --config are added to .cargo/config.toml's rustflags.
remap="target.riscv32imc-unknown-none-elf.rustflags=[\"--remap-path-prefix=$cargo_home=/cargo\", \"--remap-path-prefix=$PWD=/fw\"]"
cargo build --release --locked --config "$remap"

tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
for app in i2c-eeprom i2c-bme280; do
  elf=target/riscv32imc-unknown-none-elf/release/$app
  "$ESPFLASH" save-image --chip esp32c3 --merge --flash-size 4mb --skip-padding "$elf" "$tmp/$app.bin" >/dev/null
  # Partition table: one 3 KiB sector at 0x8000 (the same for both apps).
  # App: everything from 0x10000.
  dd if="$tmp/$app.bin" of=partitions.bin bs=1024 skip=32 count=3 status=none
  dd if="$tmp/$app.bin" of="${app//-/_}.bin" bs=1024 skip=64 status=none
done
chmod 644 partitions.bin i2c_eeprom.bin i2c_bme280.bin
