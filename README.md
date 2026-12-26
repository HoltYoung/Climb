# Climb

**Find CPU settings that work better on your Linux computer.** Climb measures the same tasks with and without a change, confirms promising results on different tasks, and restores the original settings when you pause.

[Download the Fedora 45 test build](https://github.com/HoltYoung/Climb/releases/tag/v0.1.0) · [Report a problem](https://github.com/HoltYoung/Climb/issues)

Climb runs locally. No account, model subscription, network connection or telemetry is required for experiments. This first release is an **experimental preview** for Fedora Workstation on x86-64. It can make temporary, system-wide CPU changes. Save your work before testing.

The separate [Climb Research ARM64 pilot](research/README.md) builds and tests a virtual Linux kernel and UEFI firmware on Fedora Asahi. The downloadable 0.1.0 RPM does not include it.

## First night

1. Download the RPM and `SHA256SUMS` from the same release. In the download directory, run:

   ```sh
   sha256sum -c SHA256SUMS
   sudo dnf install ./climb-linux-0.1.0-2.fc45.x86_64.rpm
   ```

   The preview RPM is unsigned. The checksum checks file integrity; it cannot authenticate the publisher. Review the source and build locally if you prefer. Fedora can invalidate pending offline updates when installing packages. Finish pending updates first.
2. Open **Climb** in the app launcher. Check **Device**, choose **Balanced**, click **Start Optimizing**, and authenticate. Installing the package alone starts no experiments.
3. Leave the computer plugged in, awake and signed in. You can close the window and lock the screen. Automatic suspend stops progress until the computer wakes. Climb leaves your sleep preferences alone.
4. Check **Results** later. Returning to the keyboard interrupts trials. A confirmed winner can stay active during ordinary use on AC while the service runs. No winner is a valid result.
5. **Pause & Restore** stops the service and releases its changes. Start again to resume. **Restore & Start Fresh** also retires the current study so the next session starts from scratch. Both preserve local history.

The service does **not** start at boot. After a restart, open Climb to start a new session. A matching study resumes; changing the goal, kernel, CPU controls or certain power settings selects a separate study. Every seven days of wall time, the next running session requires fresh measurements, starting with the previous best plan if one exists.

## Compatibility

The initial target is Fedora 45 Workstation, GNOME, systemd/logind, Polkit and a Linux CPU frequency driver exposing energy-performance preferences (EPP). Discovery and session controls have been tested on a ThinkPad P16v Gen 2 with an Intel Core Ultra 7 155H. **No speedup or battery-life gain has been established for this release.**

- The worker tests one or two CPU policy groups per plan. Groups are based on reported frequencies and starting values, not assumptions about core types. A `schedutil` rate-limit fallback is experimental.
- CPU package energy comes from the first detected `intel-rapl` package 0. Without it, Balanced uses timing alone; Efficiency and Quiet require the meter. Quiet estimates package power. Climb does not measure fan noise or whole-system battery life.
- A supported CPU temperature sensor and an active local desktop session are required. GNOME uses Mutter input idle time; other desktops need logind idle reporting. Climb checks for AC or an identified stationary chassis without a system battery.
- Drivers can reject writes or override preferences. Unsupported systems may only show hardware information. Other distributions, AMD, ARM, multiple sockets and simultaneous desktop users have not been validated.
- No changes to GPU controls, swap, disks, kernel images, bootloader, firmware or persistent power profiles are included. The separate research lab's virtual-machine experiments and AI integrations are outside this release.

## What counts as an improvement?

After five minutes of reported inactivity and a settling period, Climb checks for low CPU activity. It starts trials below 78 °C and interrupts at a sampled 90 °C. The guard monitors AC power, temperature, settings and input during trials. Samples from an interrupted block are discarded. The app does not override the hardware's thermal protection.

Climb records six starting samples. Each plan then gets eight four-run blocks alternating `ABBA` and `BAAB`, where A is the original configuration and B is the proposed change. This gives every candidate fresh control measurements. The screen uses compression and parallel hashing. A successful screen must pass a second eight blocks using in-memory SQL aggregation and parallel sorting.

The score uses log ratios. Positive percentages mean lower task cost. The default goal weights time 60% and package energy 40%; Performance weights time alone. Efficiency weights energy 80% and time 20%. Quiet weights estimated package power 80% and time 20%.

Each stage requires at least a 2% estimated gain and a positive lower bound on a nominal 95% Student interval over eight blocks. Per-task lower bounds must rule out slowdowns greater than 4% (8% for Efficiency or Quiet). When measured, energy must rule out a regression above 10%. The best confirmation lower bound wins. Intervals describe individual trials; repeated selection, correlated noise and workload differences limit generalization. Results are benchmark estimates, not promises about your apps.

Two bounded Rust ranking programs choose which plans to try next, using past measurements, novelty, goal alignment, coverage and cost. Every 12 paired decisions the engine evaluates a challenger and proposes another limited edit. Matching choices count as ties. The ranking programs cannot change the tests or the acceptance criteria. The benefit of adaptive ranking itself is unproven.

## Terminal and recovery

```sh
climb inspect              # read-only hardware and controls
climb benchmark            # one short untuned workload
climb simulate             # synthetic strategy replay, no tuning
climb start balanced       # also: performance, efficiency, quiet
climb status --json
climb history              # recent decisions across studies
climb pause
climb restore
```

The unprivileged GTK client calls a fixed Polkit helper. The Rust service runs the measurement and search worker under a dedicated `climb-lab` account. The privileged guard independently discovers eligible paths and values, writes a recovery journal before applying a plan and verifies each write. It trusts the worker to evaluate evidence. The guard handles a missing worker heartbeat, and systemd monitors the guard and runs recovery on service exit. Recovery skips values changed by another power manager. Reboot resets runtime sysfs settings.

If recovery is pending, run `climb restore` and inspect `journalctl -u climb-lab.service -b`. If the desktop is unavailable, an administrator can run `sudo /usr/libexec/climb-control restore`. If recovery still fails, save work and reboot before retrying. Do not delete the recovery journal.

To uninstall, pause first, then run `sudo dnf remove climb-linux`. Package removal stops the service. Local experiment history remains in `/var/lib/climb-lab/results.sqlite`, readable by local users. It includes settings, timings, energy samples and timestamps. The root-only mode and recovery state live in `/var/lib/climb-guard`. Check logs and hardware details before posting an issue.

## Build from source

Use a recent stable Rust toolchain (tested with 1.100), Python 3, SQLite development headers and Fedora packaging tools:

```sh
sudo dnf install cargo rust gcc sqlite-devel pkgconf-pkg-config rpm-build \
    systemd-rpm-macros desktop-file-utils python3-gobject gtk4 libadwaita
cargo test --locked
cargo run --release --locked -- inspect
./packaging/build-rpm
```

The RPM and checksums appear under `dist/`. The build script runs tests and collects Rust dependency license texts. Launch `python3 tests/desktop.py` in an active graphical session with the RPM installed and Climb closed to smoke-test the UI without starting a trial.

For contributions, include a read-only detection case, failure handling and a rollback test for each new control. Keep platform-specific settings out of the ranking engine. Share reproducible observations and include negative results.

## License

Climb is free software under [GPL-3.0-or-later](LICENSE). The RPM includes third-party dependency notices in `/usr/share/licenses/climb-linux/THIRD-PARTY.txt`.
