#!/usr/bin/env bash
# Stage an AppDir from the generic fixture app and pack it with appimagetool
# (the competitive lane's AppImage adapter).
#
#   appimage-build.sh <project> <appdir> <artifact>
#
# The AppDir itself is the uncompressed size the suite measures; the
# produced .AppImage is the packed artifact.
set -euo pipefail

if [ "$#" -ne 3 ]; then
  echo "usage: appimage-build.sh <project> <appdir> <artifact>" >&2
  exit 2
fi

project="$1"
appdir="$2"
artifact="$3"

rm -rf "$appdir"
mkdir -p "$appdir/usr/bin"
cp "$project/hello.sh" "$appdir/usr/bin/hello.sh"
chmod +x "$appdir/usr/bin/hello.sh"

cat > "$appdir/AppRun" <<'EOF'
#!/bin/sh
exec /usr/bin/hello.sh
EOF
chmod +x "$appdir/AppRun"

cat > "$appdir/hello.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=hello
Exec=hello.sh
Icon=hello
Categories=Utility;
Terminal=true
EOF

# A valid 1x1 RGBA PNG (appimagetool requires an icon named after the desktop
# entry's Icon= key).
printf '%s' 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==' | base64 -d > "$appdir/hello.png"

if [ -n "${APPIMAGETOOL:-}" ]; then
  tool="$APPIMAGETOOL"
else
  tool="$(command -v appimagetool || true)"
fi
if [ -z "$tool" ]; then
  echo "appimage-build.sh: appimagetool not found (set APPIMAGETOOL)" >&2
  exit 127
fi

rm -f "$artifact"
"$tool" --no-appstream "$appdir" "$artifact"
