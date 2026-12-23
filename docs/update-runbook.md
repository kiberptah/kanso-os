# Reviewing and shipping a staged update

## Check every 2–4 weeks and on urgent advisories

Run `python3 scripts/review-snapshot.py YYYY/MM/DD` as a normal user on the
installed Kanso system. Run once for the date in [snapshot.env](../snapshot.env)
and again for a completed Arch Linux Archive day. Save both outputs with the
source commit and installed package inventory. The tool fetches fresh repository
metadata into a temporary directory and asks Pacman to print a full upgrade.
It models the standard repository order with the published Kanso binaries.
It excludes local overrides and does not verify package payloads or signatures.
Recheck against rebuilt candidate binaries in the VM.

Review [Arch News](https://archlinux.org/news/), [Arch advisories](https://security.archlinux.org/)
and upstream advisories for exposed software, especially browsers. Record fixed
versions, manual interventions, new dependencies, packages outside the repos
and locally newer builds. Escalate manual interventions affecting user data.
Expedite the batch for security fixes. Avoid installing individual rolling
packages on the frozen system.

## Prepare and verify before publishing

1. Stage the pin and matching mirrorlist package in a candidate checkout.
   Rebuild Wayfire, pixdecor and affected consumers in a clean chroot against
   that date. Include local Kanso builds missing from the published repository.
   Check package dependencies and stage the complete repository privately.
2. Build the ISO and verify fresh installs and upgrades from the previous
   release on disposable UEFI VMs. Test Btrfs with and without LUKS2, both
   kernels, Wayfire login and blur, failed units, broken libraries and recovery
   of both root and the separate ESP. Check driver builds on applicable hardware.
   Record exact package versions, logs and results. Hold promotion if evidence
   is missing. The planned automated audit and VM harness remain unfinished.
3. Publish verified packages before exposing their repository database.
   Include release notes, the pin and the verification report. Require human
   approval for public promotion. Verify the hosted files from a clean client.

## Apply on the installed system

Check free space on root and the ESP, Snapper, and `kanso-doctor --json`.
Use Settings → System Updates or a full `sudo pacman -Syu`. If the transaction
changes the mirrorlist, verify the effective URLs with `pacman-conf -r core`
and repeat the full upgrade against the new pin. Resolve any mirrorlist
.pacnew before proceeding. Never refresh the live databases separately.
Check Snapper's pre/post pair, `pacman -Dk`, pending updates, failed services
and desktop health. Schedule a user-controlled reboot for kernel or driver
changes and verify the running kernel, graphics and desktop afterward.
