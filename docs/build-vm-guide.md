# Kanso OS — VirtualBox Build & Test VM Guide

This guide covers provisioning the local Arch Linux **Build VM** (`kanso-build`) and **Test VM** (`kanso-test`) used during Stage 0–Stage 6 development.

> **Critical Rule — Never Build Inside a VirtualBox Shared Folder (`vboxsf`):**
> Windows-backed shared folders break Linux file permissions, symlinks, `fakeroot`, `makechrootpkg`, and `mkarchiso` mounts. Always keep your working clone on the VM's native Linux filesystem (e.g., `~/kanso-os`) and sync changes via **Git** (or `rsync` over SSH).

---

## 1. Pre-Provisioned VirtualBox VMs

Both VMs can be created (or verified idempotently) from Windows PowerShell via `scripts/host/setup-virtualbox-vms.ps1`:

| VM Name | Purpose | Specs | Firmware | Networking / SSH |
| :--- | :--- | :--- | :--- | :--- |
| **`kanso-build`** | Clean-chroot package builds (`[kanso-local]`) & `mkarchiso` ISO generation | 8 vCPUs, 16 GB RAM, 80 GB dynamic VDI | UEFI (`efi`) | NAT + SSH `127.0.0.1:2222 -> 22` |
| **`kanso-test`** | Stage 3+ clean UEFI ISO boot, Calamares offline install & `N-1 -> N` smoke tests | 4 vCPUs, 8 GB RAM, 40 GB dynamic VDI | UEFI (`efi`) | NAT + SSH `127.0.0.1:2223 -> 22` |

The Arch Linux installer ISO is stored outside the Git repo (and outside MEGA sync) under `C:\Users\<user>\VirtualBox VMs\_isos\`.

---

## 2. Installing Arch Base Inside `kanso-build`

1. Start **`kanso-build`** in VirtualBox (it boots from the attached Arch Linux ISO).
2. Run `archinstall` and select:
   * **Disk configuration:** Use a best-effort default partition layout (`ext4` or `btrfs`, no encryption needed for the build VM).
   * **Bootloader:** `systemd-boot`.
   * **Hostname:** `kanso-build`.
   * **User account:** Create a non-root user (e.g., `builder`) with **superuser (`sudo` / `wheel`)** enabled.
   * **Profile:** `Minimal`.
   * **Additional packages:** `openssh git vim nano`.
   * **Network configuration:** `Use NetworkManager` (or `Copy ISO network configuration to installation`).
3. Finish `archinstall`, choose **Yes** to chroot (or reboot first and log in at console), and make sure SSH is enabled:
   ```bash
   systemctl enable --now sshd
   ```
4. Power off the VM (`poweroff`), remove/eject the Arch ISO from `kanso-build`'s optical drive in VirtualBox (or let the hard disk boot first), and start `kanso-build` again.

---

## 3. Connecting from Windows Terminal over SSH

From Windows PowerShell / Windows Terminal:

```powershell
ssh -p 2222 builder@127.0.0.1
```

*(Tip: Add a `~/.ssh/config` host alias on Windows so you can simply run `ssh kanso-build`:)*

```sshconfig
Host kanso-build
    HostName 127.0.0.1
    Port 2222
    User builder
```

---

## 4. Cloning the Repo & Bootstrapping `kanso-build`

Inside `kanso-build` (on the native Linux filesystem, **not** `vboxsf`):

```bash
# Option A: Clone from GitHub once pushed
git clone https://github.com/kiberptah/kanso-os.git ~/kanso-os

# Option B: Sync directly from Windows over SSH before pushing to GitHub
# (Run from Windows PowerShell/Git Bash, or push to GitHub first)
```

Then run the idempotent Stage 0 bootstrap script once:

```bash
cd ~/kanso-os
bash scripts/bootstrap-build-vm.sh
```

What `bootstrap-build-vm.sh` installs and configures:
* Official packages: `archiso`, `devtools`, `base-devel`, `git`, `shellcheck`, `python`, `python-yaml`, `python-pytest`, `pacman-contrib`, `rsync`, `jq`, `curl`, `openssh`, `rustup`.
* Verifies you are **not** on a `vboxsf` mount.
* Configures `~/.config/pacman/makepkg.conf` with parallel `MAKEFLAGS="-j$(nproc)"` and fast zstd compression.
* Prepares the clean-chroot base directory (`/var/lib/kanso-chroot`).

---

## 5. Completing the Stage 0 Exit Gate

Once `bootstrap-build-vm.sh` finishes inside `kanso-build`, verify both Stage 0 exit-gate checks:

```bash
cd ~/kanso-os

# 1. Non-interactive strict Tier 1 lint & dependency-bleed guard
make lint-strict

# 2. Clean-chroot smoke build pinned to SNAPSHOT_DATE in snapshot.env
make test-chroot
```

When both commands exit `0`, **Stage 0 is complete** and the VM is ready for **Stage 1** (building patched `wayfire`, pinned upstream packages under `packages/`, and `[kanso-local]`).
