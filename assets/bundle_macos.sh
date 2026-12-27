#!/bin/bash
# 把 mfm 執行檔包成 mfm.app（只能在 macOS 上執行）。
#
# 用法（在專案根目錄）：
#     assets/bundle_macos.sh <執行檔> <版本> <輸出資料夾>
set -euo pipefail

binary=$1
version=$2
out=$3
assets=$(cd "$(dirname "$0")" && pwd)

app="$out/mfm.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/mfm"
chmod +x "$app/Contents/MacOS/mfm"

# 圖示：icon-macos.png（1024px）自帶圓角方形底與四周留邊
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
iconset="$work/mfm.iconset"
mkdir "$iconset"
for size in 16 32 128 256 512; do
    sips -z $size $size "$assets/icon-macos.png" --out "$iconset/icon_${size}x${size}.png" >/dev/null
done
for size in 16 32 128 256 512; do
    double=$((size * 2))
    sips -z $double $double "$assets/icon-macos.png" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/mfm.icns"

# 「服務」功能表的名稱
service() {
    mkdir "$app/Contents/Resources/$1.lproj"
    printf '"Open in mfm" = "%s";\n' "$2" > "$app/Contents/Resources/$1.lproj/ServicesMenu.strings"
}
service en "Open in mfm"
service zh-Hant "在 mfm 中打開"
service zh-Hans "在 mfm 中打開"

# 以內嵌在執行檔裡的同一份 Info.plist 為底，補上套件需要的欄位
plist="$app/Contents/Info.plist"
cp "$assets/Info.plist" "$plist"
plutil -insert CFBundleExecutable -string mfm "$plist"
plutil -insert CFBundlePackageType -string APPL "$plist"
plutil -insert CFBundleIconFile -string mfm "$plist"
plutil -insert CFBundleShortVersionString -string "$version" "$plist"
plutil -insert CFBundleVersion -string "$version" "$plist"
plutil -insert LSMinimumSystemVersion -string "${MACOSX_DEPLOYMENT_TARGET:-11.0}" "$plist"
plutil -insert NSHighResolutionCapable -bool true "$plist"
plutil -lint "$plist"

# 臨時（ad-hoc）簽章：不含開發者身分，但少了它，下載後的套件會被當成「已損毀」，
# 連「強制打開」都不能選。
codesign --force --sign - "$app"
codesign --verify --strict --verbose=2 "$app"
