# Packaging

## Local install (any distro)

```
./packaging/install.sh            # build from source, then install
./packaging/install.sh --no-build # install what is already in target/release
```

Installs `scd`, `sc` and `sc-gui` to `~/.local/bin`, a launcher and icon, and an
uninstaller at `~/.local/share/simpleclip/uninstall.sh`. No root.

## Starting the daemon at login

The daemon keeps this in step with the Settings toggle by itself: on Hyprland the managed
`~/.config/hypr/simpleclip.lua` (or `.conf`) starts it, elsewhere an XDG autostart entry is written to
`~/.config/autostart/simpleclip.desktop`. If your session runs neither, use the systemd unit:

```
mkdir -p ~/.config/systemd/user
cp packaging/systemd/simpleclip.service ~/.config/systemd/user/
systemctl --user enable --now simpleclip.service
```

The daemon needs the Wayland and portal environment, which a graphical-session user unit inherits.

## Shortcuts on a compositor without portal support

Bind these in the compositor's own settings:

```
sc save          # the last N seconds
sc screenshot
sc open          # the app window
```

## Release tarball

A tag `vX.Y.Z` builds `simpleclip-X.Y.Z-linux-x86_64.tar.gz` (the three programs) in an Arch
container and attaches it to a GitHub release, with the changelog entry as the notes. The in-app
updater downloads that file. It is linked against current Arch's FFmpeg.

## Add-ons

```
python3 packaging/addons/build.py            # build every add-on, pack the zips, write the catalog
python3 packaging/addons/publish.py          # merge them into the addons branch (in dist/addons-branch)
python3 packaging/addons/publish.py --push   # and push it
```

`build.py` writes `dist/addons/<id>-<version>.zip` and `dist/addons/catalog.json`. The app reads
the catalog from this repository's `addons` branch and checks each download against its SHA-256.
The previous package of each add-on stays on the branch.

## Arch package

`packaging/aur/PKGBUILD` builds the tagged release. After tagging, set `pkgver`, run `updpkgsums` and
`makepkg --printsrcinfo > .SRCINFO`, and push both files to the AUR.

## Planned

- AppImage / Flatpak
