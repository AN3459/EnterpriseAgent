#!/bin/bash
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
pkg="$root/apps/mac-bridge"
app="$HOME/Applications/EA Desktop Bridge.app"
label=com.enterpriseagent.bridge
plist="$HOME/Library/LaunchAgents/$label.plist"
domain="gui/$(id -u)"
verify(){
 codesign --verify --deep --strict --verbose=2 "$1"
 [[ "$(plutil -extract CFBundleIdentifier raw "$1/Contents/Info.plist")" == "$label" ]]
 [[ "$(plutil -extract EAProtocol raw "$1/Contents/Info.plist")" == desktop_v1 ]]
 [[ "${EA_TEAM_ID:?}" =~ ^[A-Z0-9]{10}$ ]]
 codesign --verify -R="anchor apple generic and identifier \"$label\" and certificate leaf[subject.OU] = \"$EA_TEAM_ID\"" "$1"
 spctl --assess --type execute "$1"
}
drain(){
 if launchctl print "$domain/$label" >/dev/null 2>&1; then launchctl bootout "$domain/$label"; fi
}
case "${1:-}" in
doctor)
 if [[ -d "$app" ]];then verify "$app"; exec "$app/Contents/MacOS/EABridge" --doctor; fi
 exec swift run --package-path "$pkg" EABridge --doctor ;;
package)
 out="${2:?specify a new .app output path}"
 [[ "$out" == *.app && ! -e "$out" ]]
 swift build --package-path "$pkg" -c release --product EABridge
 mkdir -p "$out/Contents/MacOS"
 cp "$pkg/.build/release/EABridge" "$out/Contents/MacOS/"
 cp -R "$pkg/Resources" "$out/Contents/"
 info="$out/Contents/Info.plist"
 plutil -create xml1 "$info"
 plutil -insert CFBundleIdentifier -string "$label" "$info"
 plutil -insert CFBundleExecutable -string EABridge "$info"
 plutil -insert CFBundleVersion -string 1 "$info"
 plutil -insert CFBundlePackageType -string APPL "$info"
 plutil -insert EATeam -string "${EA_TEAM_ID:?}" "$info"
 plutil -insert EAProtocol -string desktop_v1 "$info"
 plutil -insert LSUIElement -bool YES "$info"
 codesign --options runtime --timestamp --sign "${EA_SIGN_IDENTITY:?}" "$out"
 codesign --verify --strict "$out" ;;
install|upgrade)
 [[ $(id -u) != 0 ]]
 verify "${2:?signed notarized app required}"
 mkdir -p "$HOME/Applications" "$(dirname "$plist")"
 [[ ! -e "$app.previous" && ! -e "$app.new" ]]
 ditto "$2" "$app.new"; verify "$app.new"
 drain
 if [[ -e "$app" ]]; then mv "$app" "$app.previous";fi
 mv "$app.new" "$app"
 python3 - "$plist" "$label" "$app" <<'PY'
import plistlib,sys
path,label,app=sys.argv[1:]
with open(path,'wb') as f: plistlib.dump(dict(Label=label,ProgramArguments=[app+'/Contents/MacOS/EABridge'],MachServices={label+'.control':True},RunAtLoad=True,LimitLoadToSessionType='Aqua'),f)
PY
 launchctl bootstrap "$domain" "$plist" ;;
status) launchctl print "$domain/$label" ;;
drain) drain ;;
restart) verify "$app"; drain; launchctl bootstrap "$domain" "$plist" ;;
uninstall) drain; [[ ! -e "$app.disabled" ]]; mv "$app" "$app.disabled"; mv "$plist" "$plist.disabled"; echo 'Review system permissions on the Mac.' ;;
*) exit 64 ;;
esac
