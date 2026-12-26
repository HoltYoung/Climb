# Climb Research • ARM64 pilot

This is an opt-in, single-user laboratory for a MacBook Air M2 running Fedora Asahi with 16 KiB pages, two four-core CPU policies, GNOME and KVM. The runner operates on a fixed set of locally built guest images. It has no host tuning, boot installation, firmware programming, model provider or network client commands. It does not replace an existing physical benchmark service.

## Operate an installed lab

Open **Climb Research** or use these commands as the desktop user:

```sh
climb-research inspect
climb-research status
climb-research audit
climb-research pause
climb-research resume
```

`status` replays the committed guest evidence. `audit` also checks the current runner, host kernel release, guest artifacts and QEMU executable against the recorded series. A pause interrupts guest work; resume permits the next scheduled window. It does not start a scheduler. The template accepts two jobs:

```sh
systemctl --user start climb-research@verify.service
systemctl --user start climb-research@cycle.service
```

Both require an idle GNOME session (five minutes), AC power, adequate free memory, readable battery and regulator temperatures within limits, and an exclusive lock shared with all other benchmark workers. The Apple SMC power reading is a system snapshot. The monitored temperatures are for the battery and charge regulator, and provide no CPU temperature guarantee.

The service runs one vCPU and a 256 MiB guest with no guest network, shared filesystem or device passthrough. The user unit sets a 768 MiB memory limit, denies swap, restricts writes to research state and private temporary files, and kills the entire service group on timeout. It exposes the session bus for the idle check. Use only trusted builds. A user service and QEMU cannot safely contain arbitrary hostile code.

## Evidence and limits

1. Verification boots EDK II ArmVirtQemu under TCG three times, using two read-only FAT images. Both UEFI applications reach the same entry point and check the system table. The middle application emits a control marker that must fail normal evaluation. This exercises virtual UEFI, independently of the Linux direct boots. It provides no evidence about Apple boot firmware.
2. Eight diskless KVM boots verify the custom Linux kernel: a filtered-out KUnit suite, a deliberately failed userspace test, and each of three algorithms on CPUs 0 and 4. The runner requires the expected KTAP and TAP plans, test IDs, page size, layout count, timings and power-off. The userspace tests use the upstream kselftest reporting API; this is a small custom suite.
3. A cycle compares two designs over eight boots, covering both CPU groups and two input seeds per design. The three targets are detecting zero pages, detecting repeated words, and comparing two pages. Each design checks a matching page and all 2,048 single-word mismatch positions. Each layout has eight alternating ABBA/BAAB timing blocks. A block contains four measurements of 512 calls. The reference is local scalar C or kernel `memcmp`, depending on the target.
4. `worst_match_bp` is the lowest median reduction in matching scan time across four boots, in basis points (100 bp = 1%). `worst_mismatch_bp` is the least favorable median across mismatch layouts and boots. Review requires at least seven matching block wins per boot, at least 5% matching reduction, and no tested mismatch median more than 2% slower. These are screening heuristics. Results can vary across runs. Neither timing nor review proves a physical performance or energy gain.
5. The shared Rust policy compares search strategies after every 12 pairs. It explores 64 precompiled shapes per target, including AArch64 integer instructions, grouping, direction, end probes and split accumulators. It stops at 96 pairs. This finite search cannot generate arbitrary patches or automatically install a winning design.

The database at `~/.local/state/climb-research/research.sqlite` stores hash-linked batches with serial output, inputs, runner hash, arguments and context. Each batch commits atomically. A hard interruption leaves `pending` and requires verification. For a failed unit, inspect `journalctl --user -u climb-research@cycle.service` before re-verifying. The hashes catch accidental changes. They cannot authenticate a local administrator or prevent deletion. Archive the database, manifests and old runner before starting with different inputs. No results enter the physical tuning database.

## Native developer build

Use a clean dedicated workspace on the ARM64 target. Dependencies include GCC, GNU make, binutils, flex, bison, bc, OpenSSL and ELF development headers, glibc-static, cpio, libuuid-devel, nasm, acpica-tools, mtools, dosfstools, Python 3, Rust, SQLite development headers, `qemu-system-aarch64`, systemd and GTK 4/Libadwaita with PyGObject. Fetching dependencies and sources is a separate setup step. The actual experiments run offline.

From the repository root:

```bash
set -e
work=$HOME/.cache/climb-build
mkdir -p "$work"
curl -fL https://cdn.kernel.org/pub/linux/kernel/v7.x/linux-7.2.12.tar.xz -o "$work/linux-7.2.12.tar.xz"
git clone --depth 1 --branch edk2-stable202611 https://github.com/tianocore/edk2.git "$work/edk2"
test "$(git -C "$work/edk2" rev-parse HEAD)" = 556dcfb466e9f05affeaff881d738807f8156d3c
git -C "$work/edk2" submodule update --init --depth 1
make -C "$work/edk2/BaseTools" -j2
research/kernel/build
research/kernel/initrd
research/firmware/build
cargo test --locked
cargo build --release --locked --bin climb-research
```

The kernel script checks the upstream archive SHA-256 and adds a built-in KUnit source file to the dedicated extracted tree. The firmware build creates its own DSC and probe in the EDK II tree. Rebuild from fresh trees if their contents have changed. The Linux guest sources are GPL-2.0-only; the UEFI application is BSD-2-Clause-Patent. The Rust runner remains GPL-3.0-or-later. Guest binaries are built locally and excluded from the desktop RPM.

For a fresh user installation:

```bash
root=$HOME/.local/share/climb-research
units=$HOME/.config/systemd/user
mkdir -p "$root/inputs" "$HOME/.local/state/climb-research" "$units" "$HOME/.local/bin"
install -m444 "$work"/{Image,guest.config,good.cpio,bad.cpio,QEMU_EFI.fd,probe.fat,control.fat} "$root/inputs/"
(cd "$root/inputs" && sha256sum Image guest.config good.cpio bad.cpio QEMU_EFI.fd probe.fat control.fat /usr/bin/qemu-system-aarch64 > ../SHA256SUMS)
install -m755 target/release/climb-research research/climb-research-desktop "$HOME/.local/bin/"
install -Dm644 packaging/io.github.HoltYoung.Climb.svg "$HOME/.local/share/icons/hicolor/scalable/apps/io.github.HoltYoung.Climb.Research.svg"
install -Dm644 research/io.github.HoltYoung.Climb.Research.desktop "$HOME/.local/share/applications/io.github.HoltYoung.Climb.Research.desktop"
install -m644 research/climb-research@.service "$units/"
```

Set up a local drop-in at `~/.config/systemd/user/climb-research@.service.d/peer.conf`. Supply the actual existing lock used by the physical benchmark service, plus its recovery journal path. The example paths are illustrative. **Do not substitute a separate lock when another worker uses the machine.** Ensure the journal path is visible inside the unit.

```ini
[Service]
Environment=CLIMB_PEER_LOCK=%h/benchmark/lock
BindReadOnlyPaths=%h/benchmark/lock
Environment=CLIMB_PEER_JOURNAL=/run/benchmark/journal
```

Run `systemctl --user daemon-reload` and verify before a cycle. The user unit has no automatic startup. An external scheduler may request one cycle per eligible window and signal cancellation via `~/.local/state/climb-research/cancel`. Keep machine-specific scheduling and credentials outside the public repository.
