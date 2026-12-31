#!/usr/bin/env bash
set -euo pipefail

# Idempotent zero-experience build, deploy, package, diagnostics, and uninstall script for SLAP v3.4 on Debian/Ubuntu.
VERSION="3.4.2"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

if [[ "${EUID:-$(id -u)}" -eq 0 ]]; then
    INSTALL_BIN="/usr/local/bin/slap"
    SHARE_DIR="/usr/local/share"
    SYSTEMD_USER_DIR="/etc/systemd/user"
else
    INSTALL_BIN="$HOME/.local/bin/slap"
    SHARE_DIR="$HOME/.local/share"
    SYSTEMD_USER_DIR="$HOME/.config/systemd/user"
fi

APPS_DIR="$SHARE_DIR/applications"
ICON_DIR="$SHARE_DIR/icons/hicolor/256x256/apps"
OBS_SCENES_DIR="$HOME/.config/obs-studio/basic/scenes"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/slap"

ACTION="menu"
WITH_OBS=0
ENABLE_SERVICE=0
PURGE_DATA=0
NO_SHORTCUTS=0

for arg in "$@"; do
    case "$arg" in
        menu|build|deploy|install|update|package|status|doctor|uninstall)
            ACTION="$arg"
            ;;
        --with-obs)
            WITH_OBS=1
            ;;
        --service)
            ENABLE_SERVICE=1
            ;;
        --purge-data)
            PURGE_DATA=1
            ;;
        --no-shortcuts)
            NO_SHORTCUTS=1
            ;;
        -h|--help)
            cat <<'EOF'
SLAP v3.4 Debian / Ubuntu Management Script

Usage:
  ./slap-manage.sh [ACTION] [FLAGS]

Actions:
  menu       Interactive menu (default)
  install    Zero-experience build/install from source or tarball
  deploy     Alias for install
  build      Install build deps + Rust if missing, run cargo test + build --release
  update     git pull + build + install
  package    Build release binary, .tar.gz, .deb package, and SHA256SUMS-linux.txt into dist/
  doctor     Check OS, Rust, installed binary, systemd unit, dialout group, OBS, DB, serial ports
  status     Alias for doctor
  uninstall  Remove binary, desktop launchers, icons, and systemd unit (keeps DB unless --purge-data)

Flags:
  --with-obs      Install obs-studio via apt if missing
  --service       Enable and start systemd user service (slap.service)
  --purge-data    Delete ~/.local/share/slap database and logos during uninstall
  --no-shortcuts  Skip writing .desktop application launchers and icon
EOF
            exit 0
            ;;
        *)
            echo "Unknown argument: $arg (try --help)" >&2
            exit 1
            ;;
    esac
done

run_priv() {
    if [[ "${EUID:-$(id -u)}" -eq 0 ]]; then
        "$@"
    elif command -v sudo >/dev/null 2>&1; then
        sudo "$@"
    else
        echo "Root privileges or sudo required to run: $*" >&2
        return 1
    fi
}

refresh_cargo_path() {
    if [[ -f "$HOME/.cargo/env" ]]; then
        # shellcheck disable=SC1091
        source "$HOME/.cargo/env"
    fi
    if [[ -d "$HOME/.cargo/bin" && ":$PATH:" != *":$HOME/.cargo/bin:"* ]]; then
        export PATH="$HOME/.cargo/bin:$PATH"
    fi
    if [[ -d "$HOME/.local/bin" && ":$PATH:" != *":$HOME/.local/bin:"* ]]; then
        export PATH="$HOME/.local/bin:$PATH"
    fi
}

ensure_local_bin_in_shell_rc() {
    [[ "${EUID:-$(id -u)}" -eq 0 ]] && return 0
    local line='export PATH="$HOME/.local/bin:$PATH"'
    for rc in "$HOME/.bashrc" "$HOME/.profile"; do
        touch "$rc"
        if ! grep -Fq '.local/bin' "$rc"; then
            printf '\n# Added by SLAP installer\n%s\n' "$line" >> "$rc"
        fi
    done
}

ensure_debian_deps() {
    local missing=()
    command -v gcc >/dev/null 2>&1 || missing+=(build-essential)
    command -v pkg-config >/dev/null 2>&1 || missing+=(pkg-config)
    command -v curl >/dev/null 2>&1 || missing+=(curl)
    command -v dpkg-deb >/dev/null 2>&1 || missing+=(dpkg)
    if ! command -v pkg-config >/dev/null 2>&1 || ! pkg-config --exists libudev >/dev/null 2>&1; then
        missing+=(libudev-dev)
    fi
    if [[ "${#missing[@]}" -gt 0 ]]; then
        if command -v apt-get >/dev/null 2>&1; then
            echo "Installing missing Debian build packages: ${missing[*]}..."
            run_priv apt-get update -qq
            run_priv DEBIAN_FRONTEND=noninteractive apt-get install -y "${missing[@]}"
        else
            echo "Missing build prerequisites (${missing[*]}) and apt-get not found." >&2
            exit 1
        fi
    fi
}

ensure_toolchain() {
    refresh_cargo_path
    if command -v cargo >/dev/null 2>&1; then
        return 0
    fi
    ensure_debian_deps
    echo "Rust toolchain not found. Installing rustup cleanly..."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile default
    refresh_cargo_path
    if ! command -v cargo >/dev/null 2>&1; then
        echo "Failed to install Rust toolchain. Visit https://rustup.rs and retry." >&2
        exit 1
    fi
    echo "Rust ready: $(rustc --version)"
}

ensure_dialout_group() {
    [[ "${EUID:-$(id -u)}" -eq 0 ]] && return 0
    local u="${USER:-$(id -un)}"
    if id -nG "$u" | grep -qw "dialout"; then
        return 0
    fi
    if getent group dialout >/dev/null 2>&1 && command -v sudo >/dev/null 2>&1; then
        echo "Adding $u to 'dialout' group for /dev/ttyUSB* RS-232 serial access..."
        if sudo -n usermod -aG dialout "$u" 2>/dev/null || sudo usermod -aG dialout "$u"; then
            echo "Added $u to dialout (log out and back in if a newly plugged USB serial adapter gets Permission denied)."
        else
            echo "Note: could not add $u to dialout automatically; run: sudo usermod -aG dialout $u"
        fi
    fi
}

ensure_obs_studio() {
    if command -v obs >/dev/null 2>&1; then
        echo "OBS Studio already installed: $(command -v obs)"
        return 0
    fi
    if command -v apt-get >/dev/null 2>&1; then
        echo "Installing obs-studio via apt-get..."
        run_priv apt-get update -qq
        run_priv DEBIAN_FRONTEND=noninteractive apt-get install -y obs-studio
    else
        echo "apt-get not available; install OBS Studio manually." >&2
    fi
}

stop_running_slap() {
    if command -v systemctl >/dev/null 2>&1 && systemctl --user is-active --quiet slap.service 2>/dev/null; then
        echo "Stopping systemd user service slap.service..."
        systemctl --user stop slap.service || true
    fi
    if pgrep -x slap >/dev/null 2>&1; then
        echo "Stopping running slap process(es)..."
        pkill -TERM -x slap || true
        sleep 1
        pkill -KILL -x slap >/dev/null 2>&1 || true
    fi
}

invoke_build() {
    cd "$ROOT_DIR"
    ensure_debian_deps
    ensure_toolchain
    echo "Running cargo test..."
    cargo test
    echo "Building optimized release binary..."
    cargo build --release
    echo "Built: $ROOT_DIR/target/release/slap"
}

find_icon_source() {
    for candidate in \
        "$ROOT_DIR/web/img/favicon.png" \
        "$ROOT_DIR/web/img/SLAP_tray.png"; do
        if [[ -f "$candidate" ]]; then
            echo "$candidate"
            return 0
        fi
    done
    return 1
}

invoke_deploy() {
    cd "$ROOT_DIR"
    local src_bin=""
    local target_bin="$ROOT_DIR/target/release/slap"
    local arch
    arch="$(dpkg --print-architecture 2>/dev/null || uname -m)"

    if [[ -f "$ROOT_DIR/Cargo.toml" ]]; then
        local needs_build=0
        if [[ ! -f "$target_bin" ]]; then
            needs_build=1
        elif find "$ROOT_DIR/src" "$ROOT_DIR/web" "$ROOT_DIR/config" -type f -newer "$target_bin" 2>/dev/null | grep -q .; then
            needs_build=1
        fi
        if [[ "$needs_build" -eq 1 ]]; then
            ensure_debian_deps
            ensure_toolchain
            echo "Building release binary from source..."
            cargo build --release
        fi
        src_bin="$target_bin"
    elif [[ -f "$ROOT_DIR/slap" ]]; then
        src_bin="$ROOT_DIR/slap"
    elif [[ -f "$ROOT_DIR/slap-linux-$arch" ]]; then
        src_bin="$ROOT_DIR/slap-linux-$arch"
    else
        echo "Neither Cargo.toml nor a prebuilt slap binary was found in $ROOT_DIR." >&2
        exit 1
    fi

    stop_running_slap
    mkdir -p "$(dirname "$INSTALL_BIN")"
    install -m 0755 "$src_bin" "$INSTALL_BIN"
    ensure_local_bin_in_shell_rc

    local scene_src=""
    for c in "$ROOT_DIR/config/SLAP_OBS_SceneCollection.json" "$ROOT_DIR/SLAP_OBS_SceneCollection.json"; do
        if [[ -f "$c" ]]; then
            scene_src="$c"
            break
        fi
    done
    if [[ -n "$scene_src" ]]; then
        mkdir -p "$OBS_SCENES_DIR"
        cp -f "$scene_src" "$OBS_SCENES_DIR/SLAP_Broadcast.json"
        echo "Installed OBS Scene Collection: $OBS_SCENES_DIR/SLAP_Broadcast.json"
    fi

    if [[ "$NO_SHORTCUTS" -eq 0 ]]; then
        mkdir -p "$APPS_DIR" "$ICON_DIR"
        local icon_src=""
        if icon_src="$(find_icon_source)"; then
            cp -f "$icon_src" "$ICON_DIR/slap.png"
        fi
        cat > "$APPS_DIR/slap.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=SLAP Scoreboard
Comment=Scoreboard Live Automation Platform for Fair-Play MP-70
Exec=$INSTALL_BIN --no-caspar --open
Icon=slap
Terminal=false
Categories=AudioVideo;Video;Sports;
StartupNotify=false
EOF
        cat > "$APPS_DIR/slap-simulator.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=SLAP Built-in Simulator
Comment=Launch SLAP in Built-in MP-70 Hockey Simulator Mode
Exec=$INSTALL_BIN --no-caspar --simulate --open
Icon=slap
Terminal=false
Categories=AudioVideo;Video;Sports;
StartupNotify=false
EOF
        if command -v update-desktop-database >/dev/null 2>&1; then
            update-desktop-database "$APPS_DIR" >/dev/null 2>&1 || true
        fi
        echo "Desktop launchers updated in $APPS_DIR"
    fi

    mkdir -p "$SYSTEMD_USER_DIR"
    cat > "$SYSTEMD_USER_DIR/slap.service" <<EOF
[Unit]
Description=SLAP Scoreboard Live Automation Platform
After=network-online.target

[Service]
Type=simple
ExecStart=$INSTALL_BIN --no-caspar --no-tray --no-open
Restart=on-failure
RestartSec=3

[Install]
WantedBy=default.target
EOF

    if [[ "$ENABLE_SERVICE" -eq 1 ]] && command -v systemctl >/dev/null 2>&1; then
        if systemctl --user daemon-reload >/dev/null 2>&1; then
            systemctl --user enable --now slap.service
            echo "Enabled and started systemd user service: slap.service"
        else
            echo "systemd user session inactive; unit written to $SYSTEMD_USER_DIR/slap.service"
        fi
    fi

    ensure_dialout_group

    if [[ "$WITH_OBS" -eq 1 ]]; then
        ensure_obs_studio
    fi

    echo ""
    echo "Deployed SLAP cleanly to: $INSTALL_BIN"
}

invoke_package() {
    cd "$ROOT_DIR"
    ensure_debian_deps
    ensure_toolchain

    local gui_pkgs=(libxkbcommon-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libgtk-3-dev libgl1-mesa-dev libegl1-mesa-dev)
    local missing_gui=()
    for p in "${gui_pkgs[@]}"; do
        if ! dpkg -s "$p" >/dev/null 2>&1; then
            missing_gui+=("$p")
        fi
    done
    if [[ "${#missing_gui[@]}" -gt 0 ]] && command -v apt-get >/dev/null 2>&1; then
        echo "Installing Debian GUI build packages for slap-launcher: ${missing_gui[*]}..."
        run_priv apt-get update -qq
        run_priv DEBIAN_FRONTEND=noninteractive apt-get install -y "${missing_gui[@]}"
    fi

    cargo build --release --bin slap
    cargo build --release --features launcher --bin slap-launcher

    local arch
    arch="$(dpkg --print-architecture 2>/dev/null || uname -m)"
    local dist_dir="$ROOT_DIR/dist"
    local stage_tar="$dist_dir/stage_linux_tar"
    local stage_deb="$dist_dir/stage_linux_deb"
    local stage_ldeb="$dist_dir/stage_linux_launcher_deb"

    rm -rf "$stage_tar" "$stage_deb" "$stage_ldeb"
    mkdir -p "$dist_dir" "$stage_tar" \
        "$stage_deb/DEBIAN" \
        "$stage_deb/usr/bin" \
        "$stage_deb/usr/share/applications" \
        "$stage_deb/usr/share/icons/hicolor/256x256/apps" \
        "$stage_deb/usr/share/slap" \
        "$stage_deb/usr/lib/systemd/user" \
        "$stage_ldeb/DEBIAN" \
        "$stage_ldeb/usr/bin" \
        "$stage_ldeb/usr/share/applications" \
        "$stage_ldeb/usr/share/icons/hicolor/256x256/apps"

    local rel_bin="$ROOT_DIR/target/release/slap"
    local rel_launcher="$ROOT_DIR/target/release/slap-launcher"
    local standalone_bin="$dist_dir/slap-linux-$arch"
    local standalone_launcher="$dist_dir/slap-launcher-linux-$arch"
    install -m 0755 "$rel_bin" "$standalone_bin"
    install -m 0755 "$rel_launcher" "$standalone_launcher"

    # Portable .tar.gz bundle (both slap + slap-launcher)
    install -m 0755 "$rel_bin" "$stage_tar/slap"
    install -m 0755 "$rel_launcher" "$stage_tar/slap-launcher"
    cp -f "$ROOT_DIR/config/SLAP_OBS_SceneCollection.json" "$stage_tar/SLAP_OBS_SceneCollection.json"
    install -m 0755 "$ROOT_DIR/slap-manage.sh" "$stage_tar/slap-manage.sh"
    cp -f "$ROOT_DIR/README.md" "$stage_tar/README.md"
    local tar_path="$dist_dir/SLAP-v${VERSION}-linux-${arch}.tar.gz"
    rm -f "$tar_path"
    tar -C "$stage_tar" -czf "$tar_path" .

    # Core server Debian .deb package
    install -m 0755 "$rel_bin" "$stage_deb/usr/bin/slap"
    cp -f "$ROOT_DIR/config/SLAP_OBS_SceneCollection.json" "$stage_deb/usr/share/slap/SLAP_OBS_SceneCollection.json"
    local icon_src=""
    if icon_src="$(find_icon_source)"; then
        install -m 0644 "$icon_src" "$stage_deb/usr/share/icons/hicolor/256x256/apps/slap.png"
        install -m 0644 "$icon_src" "$stage_ldeb/usr/share/icons/hicolor/256x256/apps/slap-launcher.png"
    fi
    cat > "$stage_deb/usr/share/applications/slap.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=SLAP Scoreboard
Comment=Scoreboard Live Automation Platform for Fair-Play MP-70
Exec=/usr/bin/slap --no-caspar --open
Icon=slap
Terminal=false
Categories=AudioVideo;Video;Sports;
StartupNotify=false
EOF
    cat > "$stage_deb/usr/lib/systemd/user/slap.service" <<'EOF'
[Unit]
Description=SLAP Scoreboard Live Automation Platform
After=network-online.target

[Service]
Type=simple
ExecStart=/usr/bin/slap --no-caspar --no-tray --no-open
Restart=on-failure
RestartSec=3

[Install]
WantedBy=default.target
EOF
    cat > "$stage_deb/DEBIAN/control" <<EOF
Package: slap
Version: ${VERSION}
Section: video
Priority: optional
Architecture: ${arch}
Maintainer: Justin Earl <139028643+sworrl@users.noreply.github.com>
Depends: libc6, libudev1
Homepage: https://github.com/sworrl/SLAP
Description: Scoreboard Live Automation Platform for Fair-Play MP-70 controllers
 Reads Fair-Play MP-70 RS-232 serial frames and drives Liquid Glass HTML
 broadcast overlays over WebSockets and CasparCG AMCP.
EOF
    local deb_path="$dist_dir/slap_${VERSION}_${arch}.deb"
    rm -f "$deb_path"
    dpkg-deb --build --root-owner-group "$stage_deb" "$deb_path" >/dev/null

    # Launcher Debian .deb package (powered by Gantry)
    install -m 0755 "$rel_launcher" "$stage_ldeb/usr/bin/slap-launcher"
    cat > "$stage_ldeb/usr/share/applications/slap-launcher.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=SLAP Launcher
Comment=SLAP Desktop Suite Launcher and Verified Updater (powered by Gantry)
Exec=/usr/bin/slap-launcher
Icon=slap-launcher
Terminal=false
Categories=AudioVideo;Video;Sports;
StartupNotify=false
EOF
    cat > "$stage_ldeb/DEBIAN/control" <<EOF
Package: slap-launcher
Version: ${VERSION}
Section: video
Priority: optional
Architecture: ${arch}
Maintainer: Justin Earl <139028643+sworrl@users.noreply.github.com>
Depends: libc6, libgl1, libxkbcommon0
Homepage: https://github.com/sworrl/SLAP
Description: SLAP desktop suite launcher and SHA-256 updater (powered by Gantry)
 Native egui launcher for starting SLAP Server, opening Control Room / Phone
 Remote, launching the simulator, and installing verified GitHub updates.
EOF
    local ldeb_path="$dist_dir/slap-launcher_${VERSION}_${arch}.deb"
    rm -f "$ldeb_path"
    dpkg-deb --build --root-owner-group "$stage_ldeb" "$ldeb_path" >/dev/null

    rm -rf "$stage_tar" "$stage_deb" "$stage_ldeb"

    (
        cd "$dist_dir"
        sha256sum "slap-linux-${arch}" "slap-launcher-linux-${arch}" "SLAP-v${VERSION}-linux-${arch}.tar.gz" "slap_${VERSION}_${arch}.deb" "slap-launcher_${VERSION}_${arch}.deb" > SHA256SUMS-linux.txt
    )

    echo "Packaged:"
    ls -lh "$standalone_bin" "$standalone_launcher" "$tar_path" "$deb_path" "$ldeb_path"
}

invoke_update() {
    cd "$ROOT_DIR"
    if [[ -d "$ROOT_DIR/.git" ]] && command -v git >/dev/null 2>&1; then
        echo "Pulling latest updates..."
        git pull --ff-only || echo "git pull skipped or failed; continuing with local source."
    fi
    invoke_build
    invoke_deploy
}

invoke_doctor() {
    refresh_cargo_path
    echo "=== SLAP Debian Environment & Health Check ==="
    if [[ -r /etc/os-release ]]; then
        local pretty
        pretty="$(grep -E '^PRETTY_NAME=' /etc/os-release | cut -d= -f2- | tr -d '"')"
        echo "OS:           $pretty"
    fi
    if command -v rustc >/dev/null 2>&1; then
        echo "Rust:         $(rustc --version)"
    else
        echo "Rust:         NOT INSTALLED (only needed to compile from source)"
    fi
    if pkg-config --exists libudev >/dev/null 2>&1; then
        echo "libudev:      $(pkg-config --modversion libudev)"
    else
        echo "libudev:      dev headers not installed (install libudev-dev + pkg-config to build)"
    fi
    local found_bin=""
    if [[ -x "$INSTALL_BIN" ]]; then
        found_bin="$INSTALL_BIN"
    elif command -v slap >/dev/null 2>&1; then
        found_bin="$(command -v slap)"
    fi
    if [[ -n "$found_bin" ]]; then
        local sha ver
        sha="$(sha256sum "$found_bin" | awk '{print substr($1,1,12)}')"
        ver="$("$found_bin" --version 2>/dev/null || echo 'slap')"
        echo "Installed:    $found_bin ($ver, sha256:$sha...)"
    else
        echo "Installed:    Not installed at $INSTALL_BIN"
    fi
    local pids
    pids="$(pgrep -x slap 2>/dev/null | tr '\n' ' ' || true)"
    echo "Running PIDs: ${pids:-none}"
    if [[ -f "$SYSTEMD_USER_DIR/slap.service" ]]; then
        local st="unit present"
        if command -v systemctl >/dev/null 2>&1; then
            st="$(systemctl --user is-enabled slap.service 2>/dev/null | head -n1 || true)"
            st="${st:-unit present (session inactive)}"
        fi
        echo "Systemd unit: $SYSTEMD_USER_DIR/slap.service ($st)"
    else
        echo "Systemd unit: Not installed"
    fi
    local u="${USER:-$(id -un)}"
    if id -nG "$u" | grep -qw "dialout"; then
        echo "Serial perm:  $u is in dialout"
    else
        echo "Serial perm:  $u not in dialout (run: sudo usermod -aG dialout $u)"
    fi
    if command -v obs >/dev/null 2>&1; then
        echo "OBS Studio:   $(command -v obs)"
    else
        echo "OBS Studio:   Not found"
    fi
    if [[ -f "$OBS_SCENES_DIR/SLAP_Broadcast.json" ]]; then
        echo "OBS Scene:    Installed (SLAP_Broadcast.json)"
    else
        echo "OBS Scene:    Missing"
    fi
    local db_file="$DATA_DIR/slap.db"
    if [[ -f "$db_file" ]]; then
        echo "SQLite DB:    $db_file ($(du -h "$db_file" | awk '{print $1}'))"
    else
        echo "SQLite DB:    Not initialized yet (created on first run)"
    fi
    local devs
    devs="$(ls /dev/ttyUSB* /dev/ttyACM* /dev/ttyS* 2>/dev/null | tr '\n' ' ' || true)"
    echo "Serial devs:  ${devs:-None detected}"
}

invoke_uninstall() {
    stop_running_slap
    if [[ -f "$SYSTEMD_USER_DIR/slap.service" ]]; then
        if command -v systemctl >/dev/null 2>&1; then
            systemctl --user disable slap.service >/dev/null 2>&1 || true
        fi
        rm -f "$SYSTEMD_USER_DIR/slap.service"
        if command -v systemctl >/dev/null 2>&1; then
            systemctl --user daemon-reload >/dev/null 2>&1 || true
        fi
        echo "Removed systemd unit: $SYSTEMD_USER_DIR/slap.service"
    fi
    if [[ -f "$INSTALL_BIN" ]]; then
        rm -f "$INSTALL_BIN"
        echo "Removed: $INSTALL_BIN"
    fi
    rm -f "$APPS_DIR/slap.desktop" "$APPS_DIR/slap-simulator.desktop" "$ICON_DIR/slap.png"
    if [[ "$PURGE_DATA" -eq 1 && -d "$DATA_DIR" ]]; then
        rm -rf "$DATA_DIR"
        echo "Purged user database & logos: $DATA_DIR"
    elif [[ -d "$DATA_DIR" ]]; then
        echo "Kept saved team/game database at $DATA_DIR (re-run with --purge-data to delete it)."
    fi
    echo "SLAP uninstall complete."
}

case "$ACTION" in
    build)     invoke_build ;;
    deploy)    invoke_deploy ;;
    install)   invoke_deploy ;;
    update)    invoke_update ;;
    package)   invoke_package ;;
    status)    invoke_doctor ;;
    doctor)    invoke_doctor ;;
    uninstall) invoke_uninstall ;;
    menu)
        echo ""
        echo "SLAP v${VERSION} Debian Setup & Maintenance"
        echo "  1. Install / Build & Deploy SLAP (Zero-Experience Setup)"
        echo "  2. Install SLAP + OBS Studio (apt)"
        echo "  3. Update from Git & Redeploy"
        echo "  4. Build & Test Only (cargo test + release)"
        echo "  5. Package Standalone .deb and .tar.gz (dist/)"
        echo "  6. Run Doctor / Status Check"
        echo "  7. Uninstall SLAP (Keeps Team/Game DB)"
        echo "  0. Exit"
        read -r -p "Select option [1]: " choice
        choice="${choice:-1}"
        case "$choice" in
            1) invoke_deploy ;;
            2) WITH_OBS=1; invoke_deploy ;;
            3) invoke_update ;;
            4) invoke_build ;;
            5) invoke_package ;;
            6) invoke_doctor ;;
            7) invoke_uninstall ;;
            *) echo "Exiting." ;;
        esac
        ;;
esac
