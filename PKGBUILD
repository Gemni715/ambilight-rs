# Maintainer: ambilight-rs — native Rust port of the DX Light (Robobloq
# quiklight) Ambilight/Sync feature for Arch Linux / CachyOS (Wayland).
#
# Builds from the local source tree (this directory) and packages the binary,
# udev rules, desktop entry, icon and docs into an Arch package.
#
#   Build the package:   makepkg -f          (run inside this directory)
#   Install it:          sudo pacman -U ambilight-rs-<pkgver>-<pkgrel>-x86_64.pkg.tar.zst
#
# There is no remote source: `cargo build --release --locked` runs in $startdir
# and reuses the existing ./target when it is up to date, so rebuilds after a
# source change are incremental (seconds) rather than from scratch.
#
# A Rust toolchain is required to build (cargo).  On CachyOS the `rustup`
# package provides cargo/rustc in /usr/bin; on stock Arch install `cargo`.

pkgname=ambilight-rs
pkgver=0.3.0
pkgrel=1
pkgdesc="Native Rust port of the DX Light (Robobloq quiklight) Ambilight/Sync feature for Arch Linux / CachyOS (Wayland)"
arch=('x86_64')
license=('MIT')

# Runtime: pipewire (screen capture stream), wayland (winit native backend,
# dlopen'd), vulkan-icd-loader (wgpu renderer, dlopen'd), and the XDG portal
# (screen-capture selection dialog).  glibc/libgcc_s/libm are base packages.
depends=('pipewire' 'wayland' 'vulkan-icd-loader' 'xdg-desktop-portal' 'curl')

# The portal frontend is desktop-specific; the Vulkan ICD driver is
# hardware-specific — list the common ones as optional.
optdepends=(
    'xdg-desktop-portal-kde: portal frontend for KDE Plasma (screen capture)'
    'xdg-desktop-portal-gnome: portal frontend for GNOME'
    'xdg-desktop-portal-wlr: portal frontend for wlroots compositors (sway, river)'
    'nvidia-utils: Vulkan driver for NVIDIA GPUs'
    'vulkan-radeon: Vulkan driver for AMD GPUs'
    'vulkan-intel: Vulkan driver for Intel GPUs'
)

makedepends=('cargo')

# Pin makepkg's `debug` option off for this package.  When enabled, makepkg
# appends DEBUG_RUSTFLAGS (pacman's rust.conf sets it to -C debuginfo=2, plus
# a path remap) to RUSTFLAGS; on the CI runner that extra debug info made the
# final fat-LTO link exceed the available memory and get OOM-killed (SIGKILL)
# — the v0.2.0 release run failed on exactly this.  The release binary is
# already stripped by the cargo profile (strip = true), so debug info adds
# nothing here.  PKGBUILD options take precedence over makepkg.conf, so this
# makes the package build deterministic on any system.
options=('!debug')

install=$pkgname.install

source=()
sha256sums=()

# The Rust `cc` crate (used by libspa-sys/pipewire-sys to compile C wrappers)
# appends $CFLAGS to every C compilation.  Arch/CachyOS makepkg exports
# CFLAGS containing `-flto=auto`, which produces GCC *GIMPLE* objects that
# rust-lld cannot consume — the final link then fails with
# "undefined symbol: spa_format_parse_libspa_rs" (and friends).  Strip the
# C/C++/link flags for the cargo invocation; rustc codegen is controlled by
# the release profile + RUSTFLAGS, which are fine to keep.
_uncargo_env() {
    unset CFLAGS CXXFLAGS CPPFLAGS LDFLAGS LDFLAGS_I386
}

build() {
    cd "$startdir"
    _uncargo_env
    cargo build --release --locked
}

check() {
    cd "$startdir"
    _uncargo_env
    cargo test --locked
}

package() {
    cd "$startdir"

    # Binary (already stripped + LTO by the release profile).
    install -Dm755 target/release/ambilight-rs \
        "$pkgdir/usr/bin/ambilight-rs"

    # udev rules — hidraw access for the Robobloq USB light (MODE/GROUP +
    # uaccess tag).  Installed under /usr/lib so pacman owns it.
    install -Dm644 udev/99-robobloq.rules \
        "$pkgdir/usr/lib/udev/rules.d/99-robobloq.rules"

    # Desktop entry + icon (launchable from the application menu).
    install -Dm644 packaging/ambilight-rs.desktop \
        "$pkgdir/usr/share/applications/ambilight-rs.desktop"
    install -Dm644 packaging/ambilight-rs.svg \
        "$pkgdir/usr/share/icons/hicolor/scalable/apps/ambilight-rs.svg"

    # systemd --user unit (mission priority 6: permanent background operation
    # with autostart + crash recovery).  Enable with:
    #   systemctl --user enable --now app-ambilight-rs.service
    install -Dm644 packaging/app-ambilight-rs.service \
        "$pkgdir/usr/lib/systemd/user/app-ambilight-rs.service"

    # Documentation, example config and license.
    install -Dm644 README.md \
        "$pkgdir/usr/share/doc/ambilight-rs/README.md"
    install -Dm644 CHANGELOG.md \
        "$pkgdir/usr/share/doc/ambilight-rs/CHANGELOG.md"
    install -Dm644 config.example.toml \
        "$pkgdir/usr/share/doc/ambilight-rs/config.example.toml"
    install -Dm644 LICENSE \
        "$pkgdir/usr/share/licenses/ambilight-rs/LICENSE"
}