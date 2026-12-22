# flutter_custom_cursor

Imported from the authenticated pub.dev `flutter_custom_cursor` 0.0.4 package.
Archive SHA-256: `3850a32ac6de351ccc5e4286b6d94ff70c10abecd44479ea6c5aaea17264285d`.
Upstream: https://github.com/Kingtous/flutter_custom_cursor

The runtime Dart, Linux, macOS and Windows source and build descriptions are
retained with the upstream Apache-2.0 license. Example applications, placeholder
tests and template documentation are omitted. Native ownership verification lives
in `scripts/test-linux-cursor-image.py` and `scripts/test-linux-cursor-image.cc`.
Linux cursor registration owns its copied pixbuf with `g_autoptr`, releasing the
reference when registration returns, including when cursor creation fails.
An image that cannot become a cursor gets an error as its answer. Upstream built a
string from a null pointer there, which ends the program.
