#!/bin/sh
# Builds the scanner images that Solder carries, with PlatformIO's compilers.
# Needs one earlier build for each chip, which downloads them.
set -eu
cd "$(dirname "$0")"
packages="${PLATFORMIO_CORE_DIR:-$HOME/.platformio}/packages"
# A test compares this with the sources, so that no image is out of date.
source=$(cat bus.h scanner.cpp | cksum | cut -d' ' -f1)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# chip, compiler, its flags, where the code goes, where the data goes: memory
# that the chip's start-up program does not use itself.
image() {
  chip=$1 compiler=$2 flags=$3 code=$4 data=$5
  sdk="$packages/framework-arduinoespressif32-$chip-libs"
  cat >"$work/$chip.ld" <<EOF
ENTRY(start)
SECTIONS {
  .text $code : { *(.literal .literal.* .text .text.*) . = ALIGN(4); }
  .data $data : { *(.rodata .rodata.* .srodata .srodata.* .data .data.* .sdata .sdata.*)
                  *(.bss .bss.* .sbss .sbss.* COMMON) . = ALIGN(4); LONG(0) }
  /DISCARD/ : { *(.comment .eh_frame .eh_frame.* .xt.* .xtensa.info .riscv.attributes) }
}
EOF
  # shellcheck disable=SC2086
  "$packages/$compiler" $flags -std=gnu++17 -Os -Wall -Wextra -ffreestanding -fno-exceptions -fno-rtti \
    -fno-threadsafe-statics -fno-jump-tables "-DSOURCE=\"$source\"" \
    -I"$sdk/qio_qspi/include" -I"$sdk/include/soc/$chip/include" -I"$sdk/include/soc/$chip/register" \
    -I"$sdk/include/soc/include" -I"$sdk/include/esp_common/include" \
    scanner.cpp -o "$work/$chip.elf" -nostdlib -static -Wl,--no-relax "-T$work/$chip.ld" \
    "-T$sdk/ld/$chip.rom.ld" -lgcc
  "$packages/tool-esptool/esptool" --chip "$chip" elf2image --dont-append-digest -o "$chip.bin" "$work/$chip.elf"
}

image esp32 toolchain-xtensa-esp-elf/bin/xtensa-esp32-elf-g++ -mlongcalls 0x40090000 0x3FFB0000
image esp32s3 toolchain-xtensa-esp-elf/bin/xtensa-esp32s3-elf-g++ -mlongcalls 0x40378000 0x3FCB0000
image esp32c3 toolchain-riscv32-esp/bin/riscv32-esp-elf-g++ "-march=rv32imc_zicsr_zifencei -mabi=ilp32" 0x40380000 0x3FCA0000
