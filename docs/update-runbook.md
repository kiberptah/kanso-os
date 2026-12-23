# Staged updates on a personal Kanso builder

## Set up a machine

Clone the monorepo with its tags on a native Linux filesystem. On a current
x86-64 Arch or Kanso system with sudo, a user systemd manager and access to
/dev/kvm, run `make release-setup` as your regular user. The setup installs
missing build tools from synchronized repositories, checks that QEMU can open
KVM and OVMF, then enables the user timer. Run setup again after moving the
checkout. Use Git identity and push credentials configured outside this tree.

Only the builder runs the timer. Once daily while logged in, with catch-up
after login, it downloads metadata, compares installed packages and writes
[notes](../build/release-review/notes.md) and a local JSON inventory. It never
starts a build, boots a guest, installs packages or publishes. Check it with
`systemctl --user status kanso-release-check.timer` and
`journalctl --user -u kanso-release-check.service`. A failed check leaves
the last report in place. Check its date and commit before using it.
Disable with `systemctl --user disable --now kanso-release-check.timer`.

## Review the candidate

Run `make release-check` for three calendar days ago or specify a completed
archive day with `DATE=YYYY/MM/DD`. Compare with the pin in
[snapshot.env](../snapshot.env). The simulation uses temporary Pacman databases,
the published Kanso repository and the builder's installed inventory. A dedicated
builder will have different packages from a desktop. The VM tests use the actual
candidate desktop and repository.

Review [Arch News](https://archlinux.org/news/), [Arch advisories](https://security.archlinux.org/),
upstream security bulletins and the generated package list. The RSS window is
limited. Matching advisories without a fixed version are leads for investigation.
Inspect manually required changes, local packages, kernel/driver compatibility,
and browser fixes. Stop for interventions affecting user data or disk layout.
Aim for a batch every two to four weeks and expedite urgent security releases.

## Manually build and test

Use a clean main checkout. Keep the same date throughout. For example,

```sh
make release-plan DATE=2026/12/21
make release DATE=2026/12/21
```

The plan lints a temporary snapshot bump. The second command runs
`release-build` followed by `release-test`. It requires at least 50 GiB free at
build preflight. Allow additional space for two clean builds on the first run.
It uses a separate clone in `build/releases/YYYY-MM-DD/source`, advances the
mirrorlist and release versions, increments all rebuilt package releases,
aggregates fragments and builds the complete repositories and one candidate ISO.
The main checkout and running system keep their current pin.

The first run reconstructs a baseline from the current code at the old pin.
That approximates an older installation. Subsequent runs reuse a previous ISO
after checking its recorded hash, or rebuild from the release tag. Rebuilt
artifacts can differ byte for byte. Keep original ISOs separately when exact
replay matters. Preserve release directories for evidence. A new build moves
a prior attempt aside. `make release-clean` clears only daily review output.

The VM harness runs four sequential cases with disposable 48 GiB sparse disks,
6 GiB RAM, UEFI and a read-only test payload. Fresh installs and previous-pin
upgrades each run on Btrfs and LUKS2+Btrfs. The fixture installs the ISO root
and executes Calamares backend jobs directly. It substitutes a test greeter for
passworded PAM login. Test-only unattended LUKS keys live inside the disposable
guest. It checks both kernels, desktop integration, suspend, libraries, package
policy and file recovery from Snapper and an ESP backup. It checks the loaded
blur plugin and shader diagnostics. Interactive installer pages, actual greeter
UI, physical GPU drivers and full disk recovery still need separate testing.
Serial logs survive failures. A rerun invalidates the previous pass.

## Publish explicitly

Inspect the candidate audit, notes, VM logs and checksums. After resolving all
interventions and reviewing the evidence, run `make release-publish DATE=YYYY/MM/DD`.
Publication checks source and artifact hashes and all guest results. It pushes
main, the release tag and the Pages package repository in one atomic Git push.
The release manifest and aggregated notes remain in Git. The ISO stays local.
Check the hosted repository after Pages deployment before updating clients.
A dry run of repository staging alone cannot authorize publication.

## Install on a client

Check free space on root and the ESP, Snapper, and `kanso-doctor --json`.
Use Settings → System Updates or a full `sudo pacman -Syu`. If the transaction
changes the mirrorlist, verify the effective URLs with `pacman-conf -r core`
and repeat the full upgrade against the new pin. Resolve any mirrorlist
.pacnew before proceeding. Never refresh the live databases separately.
Check Snapper's pre/post pair, `pacman -Dk`, pending updates, failed services
and desktop health. Schedule a user-controlled reboot for kernel or driver
changes and verify the running kernel, graphics and desktop afterward.

Stage 6 remains in validation until the full VM matrix and a Settings upgrade
on real hardware pass. The builder timer never performs that upgrade.
