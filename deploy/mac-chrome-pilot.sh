#!/bin/bash
# A local development build only. Never install it as a launch agent.
set -euo pipefail
umask 077
[[ $(id -u) != 0 && -n "${EA_DESIGNATED_TEST_MACHINE:-}" && "$EA_DESIGNATED_TEST_MACHINE" == "$(scutil --get LocalHostName)" ]] || exit 77
pkg="$(cd "$(dirname "$0")/../apps/mac-bridge" && pwd)"
out="$HOME/Applications/EA Chrome Pilot.app"
[[ ! -e "$out" && ! -L "$out" && ! -L "$HOME/Applications" ]]
read -r identity team < <(python3 - <<'PY'
import subprocess,re,hashlib,ssl
def get(*args):
    return subprocess.check_output(['security',*args],text=True)
ids=re.findall(r'([0-9A-F]{40}) "Apple Development:', get('find-identity','-v','-p','codesigning'))
if len(ids)!=1:
    raise SystemExit("Exactly one Apple Development identity required")
pem=get('find-certificate','-a','-c','Apple Development:','-p')
for cert in re.findall('-----BEGIN CERTIFICATE-----.*?-----END CERTIFICATE-----',pem,re.S):
    if hashlib.sha1(ssl.PEM_cert_to_DER_cert(cert)).hexdigest().upper()==ids[0]:
        subject=subprocess.check_output(['openssl','x509','-noout','-subject','-nameopt','sep_multiline'],input=cert,text=True)
        team=re.search(r'OU=([A-Z0-9]{10})\b',subject)
        if team:
            print(ids[0],team.group(1))
            break
PY
)
swift build --package-path "$pkg" -c release --product EAChromePilot
mkdir -p "$HOME/Applications"
stage="$(mktemp -d "$HOME/Applications/.ea-chrome.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
app="$stage/EA Chrome Pilot.app"
mkdir -p "$app/Contents/MacOS"
install -m 700 "$pkg/.build/release/EAChromePilot" "$app/Contents/MacOS/"
cp -R "$pkg/Resources" "$app/Contents/"
info="$app/Contents/Info.plist"
label=com.enterpriseagent.bridge.chromepilot
plutil -create xml1 "$info"
plutil -insert CFBundleIdentifier -string "$label" "$info"
plutil -insert CFBundleExecutable -string EAChromePilot "$info"
plutil -insert CFBundleName -string 'EA Chrome Pilot' "$info"
plutil -insert CFBundleDevelopmentRegion -string en "$info"
plutil -insert CFBundleVersion -string 1 "$info"
plutil -insert CFBundlePackageType -string APPL "$info"
plutil -insert EATeam -string "$team" "$info"
plutil -insert EATestMachine -string "$EA_DESIGNATED_TEST_MACHINE" "$info"
/usr/bin/codesign --options runtime --timestamp=none --sign "$identity" "$app"
/usr/bin/codesign --verify --strict -R="anchor apple generic and identifier \"$label\" and certificate leaf[subject.OU] = \"$team\"" "$app"
mv "$app" "$out"
echo "Local Chrome pilot signed and verified."
