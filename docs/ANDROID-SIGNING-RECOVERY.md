# The signing key of the Android app

Android installs an update only if it is signed with the same key as the installed app. Nobody can restore a lost key: there is no store and no
service behind this app. `scripts/pins.env` names the certificate of the key that is in use (`ANDROID_SIGNING_CERT_SHA256`), and the build
refuses another one.

## Keep it

- Two encrypted copies in two places, without a network. Try from time to time whether they can be read.
- The password in another place than the key.
- Neither ever in the repository, in a build image, in arguments or in environment variables. The build reads both from private files at the
  moment of signing.

## When it is lost

1. Restore a copy whose certificate is the one in `pins.env`.
2. If there is none, make a new key with `scripts/gen-android-keystore.sh`, put its certificate into `pins.env` and say so in the changelog. Every
   phone has to uninstall the old app once, which deletes its settings, and to install the new one.

## When somebody else may have it

Stop publishing. Make a new key as above, on a computer that was not affected. Tell everybody who has the app that packages with the old
certificate cannot be trusted any more, and that they have to uninstall the app and install the new one after
[checking it](RELEASE-VERIFICATION.md). A phone with the old app would accept an update from whoever has the key.
