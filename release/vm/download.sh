#!/usr/bin/env bash
set -euo pipefail
# A minimal, local Flatpak runtime avoids pulling a third-party application.
dir=$(mktemp -d "$HOME/probe.XXXXXXXX")
cd "$dir"
mkdir -p runtime/{usr/bin,files,export}
printf '[Runtime]\nname=org.kanso.Probe\n' >runtime/metadata
gcc -static -x c -o runtime/usr/bin/probe - <<'C'
#include <unistd.h>
int main(int argc, char **argv) {
    return argc != 2 || access(argv[1], R_OK);
}
C
flatpak build-export --runtime repo runtime stable
flatpak remote-add --user --no-gpg-verify probe "file://$dir/repo"
flatpak install --user --noninteractive probe org.kanso.Probe
flatpak run --filesystem=xdg-download:ro --command=probe org.kanso.Probe "$1"
