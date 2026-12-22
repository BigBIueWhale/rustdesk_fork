# The signing key of the Android app

Android installs an update only if it is signed with the same key as the installed app. Nobody can restore a lost key: there is no store and no
service behind this app. `scripts/pins.env` names the certificate of the key that is in use (`ANDROID_SIGNING_CERT_SHA256`).

`hardened.1` and `hardened.5` were signed with a key that is lost. So every phone has to remove such an app once
([how](RELEASE-NOTES.md#android)).

## Use it

`scripts/build apk` signs with a test key and says so in the name of the file. `scripts/build apk --final-key` signs for publishing. It
refuses a key whose certificate is not the one in `pins.env`.

## Keep it

The key is the folder `.harness-state/android-final-key` of the project on the SSD, two small files that only the account of the owner can
read. It has no password of its own, so whoever has the folder can sign.

- Keep two copies in two other places, each on an encrypted medium and without a network. Try from time to time whether they can be read.
- Never put it into the repository, a build image, arguments or environment variables.

## When it is lost

1. Put a copy back in its place. `openssl x509 -in certificate.pem -outform DER | sha256sum` has to give the value in `pins.env`.
2. If there is none, `scripts/build android-key` makes a new key and prints its certificate. Put that into `pins.env` and say so in the
   changelog. Every phone has to remove the app once more, which deletes everything in it.

## When somebody else may have it

Stop publishing. Make a new key as above, on a computer that was not affected. Tell everybody who has the app that packages with the old
certificate cannot be trusted any more, and that they have to remove the app and install the new one after
[checking it](RELEASE-VERIFICATION.md). A phone with the old app would accept an update from whoever has the key.
