# Archiso Profile — UEFI-Only x86_64 (Stage 3)

Derived from Arch's official `releng` profile:

* **UEFI-only (`x86_64`):** No legacy BIOS boot modes; Secure Boot out of scope for v1.
* **Boot Entries:**
  1. **Default:** Official `nvidia-open-dkms` + `nvidia-utils` alongside `mesa` / `vulkan-radeon` / `vulkan-intel`.
  2. **Fallback / Legacy NVIDIA:** Kernel cmdline appends `module_blacklist=nvidia,nvidia_modeset,nvidia_uvm,nvidia_drm`.
* **Live Overlay (`airootfs/`):** Live-session-only `greetd` autologin (`kanso` user) directly into Wayfire, Calamares polkit launcher, and embedded offline repo at `/opt/kanso-local`.
