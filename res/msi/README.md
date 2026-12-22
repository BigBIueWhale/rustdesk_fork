# The Windows installer

This WiX project becomes `rustdesk.msi`. [build-windows.ps1](../../scripts/build-windows.ps1) prepares it, restores the pinned WiX packages without a
network, builds the package for x64 and makes the result the same each time. It runs in a Windows VM ([scripts/README.md](../../scripts/README.md)).

`preprocess.py` takes the version from `FORK_VERSION` ([docs/VERSIONING.md](../../docs/VERSIONING.md#package-versions)).

This project is mainly derived from <https://github.com/MediaPortal/MediaPortal-2.git> .
