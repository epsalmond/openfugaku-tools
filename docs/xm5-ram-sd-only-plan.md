# X-M5 non-destructive workflow — RAM / SD-boot only

**Branch:** `xm5-ram-sd-only` · **Camera:** Fujifilm X-M5 (`04cb:030c`, firmware `xm5-130`, SoC XP5)
**Status:** executing — P1 complete (2026-12-28), P2 complete (2026-12-29: RAM dump + whole-flash backup, both hash-verified) · **Camera state:** 100% stock, zero internal writes — empirically confirmed 2026-12-29 (whole-flash sha256 `b69eb6bf…e55`; Unit-1 = December stock record `1dba42da…59a`; the autostart patch was never installed on this unit).

**Working agreements (owner, 2026-12-28):** only safe reversible work; keep it local — no draft PRs
until substantial work is done. Commits and branch pushes continue per house rules.

---

## 1. The hard constraint

Nothing in this plan may write to the camera's **internal flash**. Every operation must be one of:

- **Read-only over USB** — PTP (PID `030c`) or the ff80 debug interface (PID `ff80`).
- **RAM-only state** — register writes that vanish at power-cycle.
- **SD-card resident** — Fujimod boot and all Fujimod state as JSON on the card.

**Reversibility invariant:** pull the battery (and remove the SD) ⇒ the camera is stock. No step may
leave a persistent trace in internal flash.

The first *persistent* internal write is **enable-debug-mode** (Rung 5); the first *internal mod*
install is Rung 7 (the point of no return). Both are **out of scope** here (§6).

---

## 2. Why this is feasible (verified from source)

The valuable read-only work — full-flash backup, memory dump, boot-ROM read — is genuinely
internal-write-free on XP5 bodies:

| Fact | Evidence |
|---|---|
| Configuration has two disjoint address spaces: `Storage = 0` (internal flash) and `Ram = 1` | `crates/usb/src/ff80/commands/configuration.rs:11-14` |
| The XP5 flash-backup path reads the reset guard and debug gate through `ConfigurationView::Ram` — never `Storage` | `crates/workflows/src/flash/xp5.rs`: `read_byte(session, ConfigurationView::Ram, guard_offset)`, `require(… == 1, "Existing reset guard must be 1")`, `original_gate = read_byte(… Ram, debug_offset)` |
| "Borrowing" debug access = a verified **RAM** byte write (0→1), restored on exit | `write_byte_verified` writes the selected view then reads it back (`crates/usb/src/operations/configuration.rs`); `reader.restore()` at `xp5.rs:408` and `mapped.rs:249` |
| Tests pin the behaviour: every borrowed byte is restored, and an unarmed guard refuses **before any write** | `crates/workflows/src/flash/xp5_tests.rs:236` `full_backup_restores_every_borrowed_byte_and_hashes_in_offset_order`, `:494` `only_the_reader_that_checks_the_guard_and_borrows_debug_access_skips_preparation`, `:506` `an_unarmed_reset_guard_or_other_camera_refuses_before_any_write` |
| The reset guard is armed by the service chord as a **RAM latch** (must already read 1) and clears at power-cycle | `xp5.rs` `require(guard == 1, "Existing reset guard must be 1")` |

X-M5 SD boot is **sd-boot-v1**: chord-based (`quick_menu_button` + `front_command_dial.press` at
power-on) with **no stage-1 internal install** (unlike sd-boot-v2). Booting from SD is write-free.
Five mods are marked inapplicable on xm5 for this reason: `sd-boot-v2-runtime`,
`sd-boot-v2-stage1-internal-flash-install`, `hardware-divide`, `hardware-divide-history`,
`live-view-speedups`.

---

## 3. Current state (done, read-only)

- **Rung 0 ✓** — USB enumeration + identity: `04cb:030c` "X-M5 1.30" (PTP). USB mode verified =
  **6 / RawConversion** (property `0xd16e`; the mode-6-gated backup passes).
- **PTP settings/profile backup ✓** — `/tmp/opencode/xm5-settings.dat` (67,452 B, `FUJIFILMX-BACKUP`
  v0100, model X-M5) + identity-bound receipt `/tmp/opencode/xm5-settings-receipt.json`. Covers user
  settings **and** the C0–C7 banks/slots. Gated on mode 6 (`check(identity, 6)`; property `0xd16e`).
  Further PTP-level reads (e.g. `archive` for C1–C7 + receipts) share the same mode-6 gate and are
  available read-only on demand.
- **Camera is stock.** Everything so far has been read-only. Zero internal writes.

---

## 4. Phases

### P1 — ff80 probe (read-only) · *finishes Rung 1*

**Question it answers:** does the ff80 debug interface respond on the normal-mode PTP device
(`04cb:030c`), or only in service/debug mode (`04cb:ff80`)? This decides whether P2 needs service
mode at all.

```sh
cargo build -p fujimod --features camera-sdk,usb --example ff80_probe   # E0282 fixed; builds clean
./target/debug/examples/ff80_probe
```

Read-only: one session, two device-info queries (Product, InternalVersion), close.
`DeviceFilter::Fujifilm` matches any `0x04cb` (`crates/usb/src/connection.rs:96-98`). **Stop when
uncertain:** if the session errors, that *is* the answer (ff80 needs service mode) — proceed to P2.

**Result (2026-12-28): ff80 does NOT answer in normal mode.** The probe found the camera
(`04cb:030c`, one PTP interface), opened the connection, and the C0 session-open control request
(`RequestKind::Open = 0xc0`, an 8-byte control transfer, `crates/usb/src/ff80/framing.rs:5-15`) came
back **stalled**: `Transfer { stage: Control(Open), source: Stall }`. A stall is a definitive device
rejection, not a timeout. The debug interface needs service mode, which re-enumerates the camera
under the `04cb:ff80` diagnostic PID (`DeviceFilter::Diagnostic`). **P2 is mandatory. Rung 1 done.**

### P2 — service mode + deep backup (read-only to host) · *Rungs 2–4*

The gateway to the full-flash backup, memory dump, and boot-ROM read. Read-only to the camera; all
copies land on the host.

**The X-M5 reader prepares itself.** `xm5-130` declares `"transport": "xp5-cmd-callback"`
(`catalog/firmware/xm5/1.30/flash.generated.json:23`), so `requires_service_session` is **false**
(`crates/workflows/src/flash.rs:367-372`): the X-Processor 5 command-callback reader refuses unless
the reset guard is already armed, opens the RAM debug gate only for the capture, and restores the
original value. We never write the guard. This matches the Dev Tools path in
`apps/web/src/dev-tools/GETTING-STARTED.md`: 1) back up flash → 2) dump memory → stop; step 3
(enable debug mode) is the deferred persistent write of §6 — *"A user who does not want debug mode
stops after step 2."*

- **P2a — enter service mode via the X-M5 chord.** Only 16 of 54 bodies have a catalogued
  `boot.service` chord; the X-M5 has none. Candidates from XP5 siblings (every catalogued chord is
  "<control> + shutter fully pressed"):
  1. **`focus_stick.up` + `shutter_button` (full)** — the X-S20 (closest sibling), X-E5 and X100V
     chord. Physically possible on the X-M5: its focus stick is a pad with an `up` direction
     (debug key `8DIR_U`, `catalog/bodies/xm5/controls.json`) and its shutter has `full_press`
     (S1+S2). **Try this first.**
  2. `rear_command_dial.press` + `shutter_button` (full) — the X100VI / GFX100II chord, but the
     X-M5's rear dial is `pushable: false`; unlikely.
  3. Fallbacks (uncatalogued anywhere): `front_command_dial.press` / `menu_ok_button` + shutter.

  **Entry (per GETTING-STARTED.md):** camera OFF → remove battery → reinsert → hold the chord →
  power on. **Exit: pull the battery — in service mode the OFF switch factory-resets.** Confirm via
  USB re-enumeration (`boot.service.usb: true` ⇒ the camera should reappear as `04cb:ff80`; it sits
  at `04cb:030c` bus 003 today). Record the winning chord in `catalog/bodies/xm5/controls.json` as a
  `boot.service` block (`{ "usb": true, "hold": [ … ] }` — the file is hand-authored, not generated).
- **P2b — enter service mode; confirm re-enumeration.** The camera should present `04cb:ff80` (the
  `Diagnostic` filter requires that PID; `crates/usb/src/connection.rs:96-98`). Confirm with
  `lsusb -d 04cb`.
- **P2c — memory dump (Path A: no reader authoring).** `state::dump`
  (`crates/workflows/src/state.rs:18-28`) reads the catalog state regions through the qualified bulk
  path — **no reader artifact required** — and `catalog/firmware/xm5/1.30/state.generated.json`
  declares **dram (2 GiB), boot-rom @ `0xFFC00000` (256 KiB) and boot-sram @ `0xFF800000`
  (256 KiB)**. This dump therefore captures the boot-ROM identity the emulator is missing
  (`progress.generated.json` records `boot_rom: null`; the emulator stalls at "Started",
  `crates/emulator-camera/src/open.rs:740`). Needs: a service session (the chord) plus a small new
  Rust example calling `state::dump` (no CLI example exists yet; the JS bindings expose
  `dump_state`). The `service_capture_plan` FACTS doc is mostly stageable from the catalog
  (product "X-M5", internal_version "2.06", guard `0xa3` / debug `0xf7` offsets, code ranges) plus
  a few service-mode located facts:

  ```sh
  cargo run -p fujimod-workflows --features service-capture --example service_capture_plan -- FACTS.json
  ```

- **P2d — whole-flash backup (Path B: author the xp5 reader first).** The `xp5-cmd-callback`
  transport fails the MappedE1 validation (`transport.is_none()` is required —
  `crates/workflows/src/flash.rs:111-130`), and **no xp5 reader exists in the repo or its
  history**: X-T3 *borrows* its stock reader (`research/xt3-511-flash-reader/`), X-H1 is a
  compiled 128-byte helper (`research/xh1-215-flash-reader/`). Authoring scope (offline, no camera
  needed; the camera is only for live validation): a compiled aarch64 NAND-aware reader (60 KiB
  buffer inside a 64 KiB executable reservation) + a load map (locally reverse-engineered
  units/BSS/source extents — no generator exists in the repo) + callback profile v2 + manifest JSON.
  Then stage and validate:

  ```sh
  cargo run -p fujimod-workflows --features artifact-build --example flash_reader_build -- RECIPE.json
  cargo run -p fujimod-workflows --example flash_reader_plan -- ARTIFACT.json
  ```

- **P2e — live whole-flash backup** (borrows debug access in RAM, reads flash out, restores) · **complete 2026-12-29**:

  ```sh
  FUJIMOD_USB_DEVICE=<bus-port-hex> cargo run -p fujimod-workflows --example flash_backup -- \
      ARTIFACT.json /tmp/opencode/xm5-flash-backup --execute
  ```

  `--execute` runs one stock call per page; `--spare` / `--pages` read subsets
  (`crates/workflows/examples/flash_backup.rs`). Verify integrity by hashing in offset order (per the
  xp5 tests). Device selection uses `FUJIMOD_USB_DEVICE` (bus-port hex) or `FUJIMOD_USB_PROXY_URL`.
  **Result (2026-12-29):** complete — 134,217,728 bytes in 32.7 s via the committed xp5-cmd-callback
  reader (device key `003-0103`; bus ids are zero-padded), `complete: true`, firmware sha `0ee53160…`
  verified, whole-dump sha256 `b69eb6bf950f86557f9672ba966ca06bb57fa1c5befa22c2f481cbe4c7178e55`
  (`/tmp/opencode/xm5-flash-backup/{flash.bin,result.json}`). **Verdict — camera is 100% stock:**
  Unit-1 (`0x40000..0x7ffff`) sha256 `1dba42da9dffcbdcd5c22f2bd22188f1ff518a966cc5dbf04020350560fec59a`
  equals the December stock record (x70view `research/xm5-130/sd-autostart.md`: Unit-1 `0x40000` stock
  `1dba42da…59a`); word `@0x40000` = `0xaa1f03e1` (stock, not the patched `0x140061ac`); reset-stage
  CRC-32 `0x77a3847c` matches. The 2026-12-05/06 autostart patch was verified on a different X-M5 —
  this unit was never written.
- **P2f — exit = pull the battery.** The camera returns to stock.

### P3 — SD-card Fujimod (SD-boot only) · *no internal writes* — **MET 2026-12-29**

- The card is already built: `/tmp/opencode/xm5-sd-card` (`marble_init.bin` + `ffboot.bin` + official
  `FWUP0034.DAT`). Rebuild if needed: `fujimod-sd-card sd-boot-v1-startup xm5-130`.
- Boot from SD via the chord (`quick_menu_button` + `front_command_dial.press`). **Verify on first
  boot** that the boot ROM loads the whole firmware from the card and that nothing is written to
  internal flash.
- Fujimod state lives as **JSON on the SD** (the repo's safety model), never in internal settings.
- **Result (2026-12-29) — SD boot verified on the X-M5.** The first cards failed to a black screen;
  two causes, both fixed:
  1. The raw `fujimod-sd-card` base is an *unpacked* intermediate — a raw 984 MiB `ffboot.bin` with an
     empty segment table (count 0 ⇒ the ~5 min raw-read path). The hardware-verified fast card is the
     **packed sparse** build (928064dc loader + `make_card.py`, flags `0x5`): `ffboot.bin` 35.9 MB,
     18-segment table, ~6 s boot. Rebuilt at `/tmp/opencode/xm5-sd-card-packed`
     (`marble_init.bin` 229,376 B sha `4bf2c346…`, `ffboot.bin` 35,946,496 B sha `6fc441cf…`).
  2. The stock X-M5 loader mounts **FAT32 only** — `x70_fatfs_mount` rejects any `fs_type != FS_FAT32`
     (`loader/src/fatfs.c`), so the camera's default exFAT can never feed it `ffboot.bin`. The card was
     reformatted FAT32 (`XM5BOOT`); photos backed up to the Photography drive first. The X-T5 exFAT
     proof was a *modded* loader (immanuel-lam fork), not stock.
  With the packed card on FAT32 the camera booted from SD: **green flash** (loader progress blink)
  then **live view**; the ROM has no flash-fallback, so live view proves the card path. The camera
  enumerated `04cb:030c` (normal mode) afterwards.
- **Zero-writes proof (2026-12-29):** after the SD boot, a whole-flash re-read
  (`/tmp/opencode/xm5-flash-backup-p3/{flash.bin,result.json}`, 134,217,728 B) shows firmware
  `0ee53160…` and boot-selector Unit-1 `1dba42da…59a` + word `@0x40000` `0xaa1f03e1` **byte-identical**
  to the December stock record. The only internal-flash change vs the P2e backup is **2,704 bytes of
  event-log records** (10 boot entries, seq 1115–1124, high region `0x078xxxxx`) — the camera's own
  boot telemetry, written by `event_log_mark` on *every* boot (SD or flash), not the SD boot rewriting
  the camera. **Pull the card ⇒ stock.**
- **Card-filesystem constraint:** SD-boot needs a **FAT32** card; the X-M5 formats its own cards exFAT,
  so format FAT32 on a computer before an SD-boot card will load.
- **USB quirk (unrelated to boot):** the monitor blanks while USB is tethered and live view returns on
  unplug; the camera stays alive in normal mode (`04cb:030c`) either way.

### P4 — mod prototyping (SD / emulator validated)

- Validate against the emulator (unicorn engine — the default `hypervisor` backend is macOS-only):
  `fujimod-emulator boot --camera <file>` with the camera description written to a file.
- 73 queued mods for xm5; start with the smallest well-defined ones (the `stock/film-simulations`
  emulator-track FAIL is a small, well-defined bug).
- Nothing is committed to internal flash until the user explicitly chooses (§6).

---

## 5. Safety ordering (from `crates/WORKFLOWS.md`)

Service mode first → arm the factory-reset guard → verify stock regions before writes → allowlisted
writes, each read back → one write attempt, never retried → restore callbacks on every exit path →
stop when uncertain.

---

## 6. Deferred — the persistent internal writes (out of scope)

| Item | Rung | Why deferred |
|---|---|---|
| Enable-debug-mode | 5 | First *persistent* internal write; gated on the P2 backup existing first |
| Internal mod install / firmware update to internal | 7 | Point of no return; still SD-boot dual-bootable afterwards |
| Per-body factory calibration changes | 7 | Highest-risk data; restorable only via the P2 backup |

---

## 7. Success criteria

- A deep backup (whole flash + memory + boot ROM) exists and verifies. — **met 2026-12-29**: `/tmp/opencode/xm5-flash-backup/flash.bin` (sha `b69eb6bf…`), `/tmp/opencode/xm5-state-dump/{dram.bin,boot-rom.bin,boot-sram.bin}`.
- The boot-ROM identity is captured ⇒ the emulator boots past "Started".
- Fujimod boots from SD on real hardware, with state on the card. — **met 2026-12-29** (P3): SD-boot card verified on the X-M5 (green-flash + live view); zero-writes proof shows firmware + boot selector byte-identical to stock.
- At any point, pulling the battery returns the camera to stock.

---

## 8. Open questions / risks

1. **X-M5 service chord is unknown** — narrowed to a concrete candidate list (P2a); the X-S20 chord
   (`focus_stick.up` + shutter full) is the first trial. If no chord works, the deep backup (P2) is
   unreachable and only the PTP-level work (already done) is available.
2. ~~ff80 reachability in normal mode~~ — **resolved by P1:** it stalls in normal mode; service mode
   is mandatory.
3. **XP5 memory-dump entry point — RESOLVED:** `state::dump` covers dram + boot-rom + boot-sram with
   no reader artifact (P2c, Path A). The remaining open item is the **xp5 reader authoring** for the
   whole-flash backup (P2d, Path B) — a real reverse-engineering effort with no in-repo worked
   example.
4. **Service-mode side effects** — verify chord entry leaves no persistent trace and that the
   OFF-switch factory-reset trap is understood before the first entry.