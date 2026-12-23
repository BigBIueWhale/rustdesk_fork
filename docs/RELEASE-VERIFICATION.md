# Check a package

Install only a package that you have checked. A checksum that lies beside the package on the same page proves nothing: whoever can
exchange the one can exchange the other.

There are two ways.

**Compare it with a checksum that you got in another way**, for example from the person who built it, in person or over a connection that
you already trust. It belongs to one version and one commit of the source.

```sh
sha256sum rustdesk-1.4.7-hardened.7.deb
```

On Windows: `Get-FileHash rustdesk-1.4.7-hardened.7-setup.exe` in PowerShell, and in the same way for the `.msi` and for `-viewer.exe`. Every character
has to be the same. Check the viewer at home, before you take it to a computer that is not yours.

**Build it yourself** from the commit that the release names, and compare. The release says which packages were built twice with the same
result. How to build is in [scripts/README.md](../scripts/README.md). So far only we can expect the same bytes: the images with the compilers
are not published, and nobody has tried yet what an image of one's own gives. If your package differs, that alone proves nothing against ours.

## Android

Android accepts an update only if it is signed with the same key as the installed app. So check the signature before the first
installation, with `apksigner` of the Android SDK:

```sh
apksigner verify --verbose --print-certs rustdesk-1.4.7-hardened.7-arm64-v8a.apk
```

The SHA-256 of the certificate has to be the value `ANDROID_SIGNING_CERT_SHA256` in `scripts/pins.env` of that commit, which you got in
the way described above.

An app that you have built yourself is signed with another key, so the whole files always differ. This compares everything else:

```sh
scripts/compare-apps.py rustdesk-1.4.7-hardened.7-arm64-v8a.apk rustdesk-1.4.7-hardened.7-arm64-v8a-TEST-KEY.apk
```

Packages for Debian and Windows are not signed.
