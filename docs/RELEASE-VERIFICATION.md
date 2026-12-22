# Check a package

Install only a package that you have checked. A checksum that lies beside the package on the same page proves nothing: whoever can
exchange the one can exchange the other.

There are two ways.

**Compare it with a checksum that you got in another way**, for example from the person who built it, in person or over a connection that
you already trust. It belongs to one version and one commit of the source.

```sh
sha256sum rustdesk-x86_64.deb
```

On Windows: `Get-FileHash rustdesk-setup.exe` in PowerShell. Every character has to be the same.

**Build it yourself** from the commit that the release names, and compare. Two builds of the same commit give the same file. How to build
is in [scripts/README.md](../scripts/README.md).

## Android

Android accepts an update only if it is signed with the same key as the installed app. So check the signature before the first
installation, with `apksigner` of the Android SDK:

```sh
apksigner verify --verbose --print-certs rustdesk-arm64.apk
```

The SHA-256 of the certificate has to be the value `ANDROID_SIGNING_CERT_SHA256` in `scripts/pins.env` of that commit, which you got in
the way described above.

Packages for Debian and Windows are not signed.
