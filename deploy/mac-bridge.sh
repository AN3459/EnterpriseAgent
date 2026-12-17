#!/bin/bash
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
pkg="$root/apps/mac-bridge"
app="$HOME/Applications/EA Desktop Bridge.app"
previous="$HOME/Applications/EA Desktop Bridge.previous.app"
next="$HOME/Applications/EA Desktop Bridge.next.app"
retired="$HOME/Applications/EA Desktop Bridge.retired.app"
label=com.enterpriseagent.bridge
plist="$HOME/Library/LaunchAgents/$label.plist"
domain="gui/$(id -u)"
verify(){
 local label="${2:-com.enterpriseagent.bridge}" product="${3:-EABridge}"
 [[ -d "$1" && ! -L "$1" && -x "$1/Contents/MacOS/$product" && ! -L "$1/Contents/MacOS/$product" ]]
 [[ "$(plutil -extract CFBundleExecutable raw "$1/Contents/Info.plist")" == "$product" ]]
 codesign --verify --deep --strict --verbose=2 "$1"
 [[ "$(plutil -extract CFBundleIdentifier raw "$1/Contents/Info.plist")" == "$label" ]]
 [[ "$(plutil -extract EATeam raw "$1/Contents/Info.plist")" == "${EA_TEAM_ID:?}" ]]
 [[ "$(plutil -extract EAProtocol raw "$1/Contents/Info.plist")" == desktop_v1 ]]
 [[ "${EA_TEAM_ID:?}" =~ ^[A-Z0-9]{10}$ ]]
 codesign --verify -R="anchor apple generic and identifier \"$label\" and certificate leaf[subject.OU] = \"$EA_TEAM_ID\"" "$1"
 spctl --assess --type execute "$1"
 if plutil -extract EAFixturePilot raw "$1/Contents/Info.plist" >/dev/null 2>&1; then
    [[ "$product" == EABridge && "$(plutil -extract EAFixturePilot raw "$1/Contents/Info.plist")" == true ]] || exit 77
    [[ -n "${EA_DESIGNATED_TEST_MACHINE:-}" && "$EA_DESIGNATED_TEST_MACHINE" == "$(scutil --get LocalHostName)" ]] || exit 77
    [[ "$EA_DESIGNATED_TEST_MACHINE" == "$(plutil -extract EATestMachine raw "$1/Contents/Info.plist")" ]] || exit 77
 fi
}
drain(){
 if launchctl print "$domain/$label" >/dev/null 2>&1; then launchctl bootout "$domain/$label"; fi
}
case "${1:-}" in
verify-pilot)
 # Read-only. Check the installed components as a set before any TCC prompt.
 [[ -n "${EA_DESIGNATED_TEST_MACHINE:-}" && "$EA_DESIGNATED_TEST_MACHINE" == "$(scutil --get LocalHostName)" ]] || exit 77
 daemon="${EA_DAEMON_HOME:-$HOME/.enterprise-agent}/bin/ea-daemon"
 fixture="${2:?specify installed signed fixture .app}"
 [[ -x "$daemon" && ! -L "$daemon" && -n "${EA_PILOT_HOST:-}" && -n "${EA_PILOT_DEPARTMENT:-}" ]]
 verify "$app"
 info="$app/Contents/Info.plist"
 [[ "$(plutil -extract EAFixturePilot raw "$info")" == true ]]
 [[ "$(plutil -extract EAHost raw "$info")" == "$EA_PILOT_HOST" ]]
 [[ "$(plutil -extract EADepartment raw "$info")" == "$EA_PILOT_DEPARTMENT" ]]
 verify "/Applications/EA Controller.app" com.enterpriseagent.controller EAController
 verify "$fixture" com.enterpriseagent.fixture EAFixture
 codesign --verify --strict -R="anchor apple generic and identifier \"com.enterpriseagent.daemon\" and certificate leaf[subject.OU] = \"$EA_TEAM_ID\"" "$daemon"
 printf 'desktop_v1 signed components verified. Runtime and permissions still require separate checks.\n' ;;
doctor)
 if [[ -d "$app" ]];then verify "$app"; exec "$app/Contents/MacOS/EABridge" --doctor; fi
 [[ -f "$pkg/Package.swift" ]] || { echo 'Bridge offline or not installed'; exit 69; }
 exec swift run --package-path "$pkg" EABridge --doctor ;;
package|package-controller|package-fixture|package-test-bridge)
 [[ "${EA_TEAM_ID:?}" =~ ^[A-Z0-9]{10}$ && -n "${EA_SIGN_IDENTITY:?}" && "$EA_SIGN_IDENTITY" != "-" ]]
 product=EABridge
 case "$1" in
 package-controller) product=EAController; label=com.enterpriseagent.controller ;;
 package-fixture) product=EAFixture; label=com.enterpriseagent.fixture ;;
 esac
 out="${2:?specify a new .app output path}"
 [[ "$out" == *.app && ! -e "$out" && ! -L "$out" ]]
 swift build --package-path "$pkg" -c release --product "$product"
 mkdir -p "$out/Contents/MacOS"
 cp "$pkg/.build/release/$product" "$out/Contents/MacOS/"
 cp -R "$pkg/Resources" "$out/Contents/"
 info="$out/Contents/Info.plist"
 plutil -create xml1 "$info"
 plutil -insert CFBundleIdentifier -string "$label" "$info"
 plutil -insert CFBundleExecutable -string "$product" "$info"
 plutil -insert CFBundleVersion -string 1 "$info"
 plutil -insert CFBundlePackageType -string APPL "$info"
 plutil -insert EATeam -string "${EA_TEAM_ID:?}" "$info"
 plutil -insert EAProtocol -string desktop_v1 "$info"
 if [[ "$product" != EAFixture ]]; then plutil -insert LSUIElement -bool YES "$info";fi
 if [[ "$1" == package-test-bridge ]]; then
   plutil -insert EAHost -string "${EA_PILOT_HOST:?Set registered host}" "$info"
   plutil -insert EADepartment -string "${EA_PILOT_DEPARTMENT:?Set trust domain}" "$info"
   plutil -insert EAFixturePilot -bool YES "$info"
   plutil -insert EATestMachine -string "${EA_DESIGNATED_TEST_MACHINE:?Specify the designated Mac LocalHostName}" "$info"
 fi
 codesign --options runtime --timestamp --sign "${EA_SIGN_IDENTITY:?}" "$out"
 codesign --verify --strict "$out" ;;
install|upgrade)
 [[ $(id -u) != 0 ]]
 verify "${2:?signed notarized app required}"
 mkdir -p "$HOME/Applications" "$(dirname "$plist")"
 [[ ! -L "$app" && ! -e "$previous" && ! -L "$previous" && ! -e "$next" && ! -L "$next" && ! -L "$plist" ]]
 ditto "$2" "$next"; verify "$next"
 drain
 if [[ -e "$app" ]]; then mv "$app" "$previous";fi
 mv "$next" "$app"
 python3 - "$plist" "$label" "$app" <<'PY'
import plistlib,sys
path,label,app=sys.argv[1:]
with open(path,'wb') as f: plistlib.dump(dict(Label=label,ProgramArguments=[app+'/Contents/MacOS/EABridge'],MachServices={label+'.control':True},RunAtLoad=True,LimitLoadToSessionType='Aqua'),f)
PY
 launchctl bootstrap "$domain" "$plist" ;;
rollback)
 [[ $(id -u) != 0 && -f "$plist" && ! -L "$plist" && ! -L "$app" && ! -L "$previous" && ! -e "$retired" && ! -L "$retired" ]]
 verify "$previous"
 drain
 if [[ -e "$app" ]]; then mv "$app" "$retired"; fi
 mv "$previous" "$app"
 verify "$app"
 launchctl bootstrap "$domain" "$plist" ;;
status) launchctl print "$domain/$label" ;;
drain) drain ;;
restart) verify "$app"; drain; launchctl bootstrap "$domain" "$plist" ;;
uninstall) drain; [[ ! -e "$app.disabled" ]]; mv "$app" "$app.disabled"; mv "$plist" "$plist.disabled"; echo 'Review system permissions on the Mac.' ;;
*) exit 64 ;;
esac
