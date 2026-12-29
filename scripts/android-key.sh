#!/bin/sh
# Makes the one key that the app for Android is signed with, for good: phones take a new version only from
# whoever has it. To be run once, by whoever releases Wunoo. Needs `keytool` (of any JDK) and `gh`.
#     scripts/android-key.sh FILE        such as ~/wunoo-android.p12
# GitHub gets a copy to build with, which nobody can read there any more. Keep FILE and its password where
# they do not get lost, and where nobody else gets them: without them there is no new version ever again.
set -eu
file=${1:?where to keep the key}
[ ! -e "$file" ] || { echo "There is a $file already, and it stays as it is." >&2; exit 1; }
password=$(python3 -c "import secrets; print(secrets.token_urlsafe(24))")
umask 077
export password
keytool -genkeypair -storetype PKCS12 -keystore "$file" -storepass:env password -alias wunoo -keyalg RSA -keysize 4096 \
    -validity 18250 -dname "CN=Wunoo, O=Tnsor Labs"
base64 < "$file" | tr -d '\n' | gh secret set WUNOO_ANDROID_KEY -R Tnsor-Labs/wunoo
printf %s "$password" | gh secret set WUNOO_ANDROID_KEY_PASSWORD -R Tnsor-Labs/wunoo
printf '%s\n' "$password" > "$file.password"
echo "The key is $file, and its password $file.password. Keep a copy of both somewhere else."
