#!/usr/bin/env bash
set -euo pipefail

# Kanso OS — Stage & publish target-only [kanso] Pacman repository to GitHub Pages (gh-pages branch).
# Default mode is --dry-run (stages & validates build/gh-pages/ without pushing).
# Pass --push to commit and push the gh-pages branch to origin.

REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=../snapshot.env
source "${REPO_ROOT}/snapshot.env"

PUSH=0
while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run)
            PUSH=0
            shift
            ;;
        --push)
            PUSH=1
            shift
            ;;
        -h|--help)
            cat <<'EOF' >&2
Usage: publish-repo.sh [--dry-run | --push]
  --dry-run  Stage and validate build/gh-pages/repo/x86_64/ without pushing (default)
  --push     Commit staged repo to orphan/updated gh-pages branch and push to origin
EOF
            exit 0
            ;;
        *)
            echo "[FAIL] Unknown argument: $1" >&2
            exit 2
            ;;
    esac
done

PUBLIC_REPO_DIR="${REPO_ROOT}/build/repo-public/x86_64"
STAGE_ROOT="${REPO_ROOT}/build/gh-pages"
STAGE_REPO="${STAGE_ROOT}/repo/x86_64"
MAX_FILE_BYTES=$((95 * 1024 * 1024)) # Safe ceiling under GitHub's 100 MB limit

if [[ ! -f "${PUBLIC_REPO_DIR}/${KANSO_REPO_NAME}.db.tar.gz" ]]; then
    echo "[FAIL] Missing ${PUBLIC_REPO_DIR}/${KANSO_REPO_NAME}.db.tar.gz. Run 'make repo' first." >&2
    exit 1
fi

rm -rf "${STAGE_ROOT}"
mkdir -p "${STAGE_REPO}"

# Copy target-only packages and materialize real .db / .files copies (GitHub Pages does not serve Pacman symlinks reliably)
shopt -s nullglob
PKGS=("${PUBLIC_REPO_DIR}"/*.pkg.tar.*)
shopt -u nullglob

if [[ ${#PKGS[@]} -eq 0 ]]; then
    echo "[FAIL] No target packages found in ${PUBLIC_REPO_DIR}." >&2
    exit 1
fi

for pkg in "${PKGS[@]}"; do
    [[ "${pkg}" == *.sig ]] && continue
    size="$(stat -c%s "${pkg}")"
    if [[ "${size}" -gt "${MAX_FILE_BYTES}" ]]; then
        echo "[FAIL] Package $(basename "${pkg}") exceeds GitHub Pages safe file size limit (${size} bytes)." >&2
        exit 1
    fi
    cp -f "${pkg}" "${STAGE_REPO}/"
done

cp -L -f "${PUBLIC_REPO_DIR}/${KANSO_REPO_NAME}.db.tar.gz" "${STAGE_REPO}/${KANSO_REPO_NAME}.db.tar.gz"
cp -L -f "${PUBLIC_REPO_DIR}/${KANSO_REPO_NAME}.db.tar.gz" "${STAGE_REPO}/${KANSO_REPO_NAME}.db"
cp -L -f "${PUBLIC_REPO_DIR}/${KANSO_REPO_NAME}.files.tar.gz" "${STAGE_REPO}/${KANSO_REPO_NAME}.files.tar.gz"
cp -L -f "${PUBLIC_REPO_DIR}/${KANSO_REPO_NAME}.files.tar.gz" "${STAGE_REPO}/${KANSO_REPO_NAME}.files"

# Validate database integrity
bsdtar -tf "${STAGE_REPO}/${KANSO_REPO_NAME}.db" >/dev/null

# Prevent GitHub Jekyll from ignoring dotfiles / modifying static repo paths
touch "${STAGE_ROOT}/.nojekyll"

cat > "${STAGE_ROOT}/index.html" <<EOF
<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Kanso OS [${KANSO_REPO_NAME}] Pacman Repository</title></head>
<body>
  <h1>Kanso OS [${KANSO_REPO_NAME}] Repository (x86_64)</h1>
  <p>Version: ${KANSO_VERSION} | Snapshot Date: ${SNAPSHOT_DATE}</p>
  <p>Pacman URL: <code>${KANSO_REPO_URL}</code></p>
</body>
</html>
EOF

echo "[PASS] Staged [${KANSO_REPO_NAME}] GitHub Pages repo at ${STAGE_REPO} (${#PKGS[@]} package archive(s))."

if [[ "${PUSH}" -eq 0 ]]; then
    echo "[INFO] Dry-run complete. Re-run with '--push' to publish gh-pages to ${GITHUB_REPO_URL}."
    exit 0
fi

TMP_GIT="$(mktemp -d "${TMPDIR:-/tmp}/kanso-gh-pages.XXXXXX")"
cleanup() {
    rm -rf "${TMP_GIT}"
}
trap cleanup EXIT

cp -a "${STAGE_ROOT}/." "${TMP_GIT}/"
git -C "${TMP_GIT}" init -b gh-pages >/dev/null
git -C "${TMP_GIT}" add -A
git -C "${TMP_GIT}" commit -m "repo: publish [${KANSO_REPO_NAME}] for ${KANSO_VERSION} (ALA ${SNAPSHOT_DATE})" >/dev/null
git -C "${TMP_GIT}" remote add origin "$(git -C "${REPO_ROOT}" remote get-url origin)"
git -C "${TMP_GIT}" push --force origin gh-pages

echo "[PASS] Published [${KANSO_REPO_NAME}] to gh-pages (${KANSO_REPO_URL})."
