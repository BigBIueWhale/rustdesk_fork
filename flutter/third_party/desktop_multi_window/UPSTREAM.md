# Vendored desktop_multi_window

This directory is an exact source import of
`https://github.com/rustdesk-org/rustdesk_desktop_multi_window` commit
`b47e8385e5a75d38319ad706a64b0ead3108b093`, previously pinned directly by
`flutter/pubspec.yaml` and `flutter/pubspec.lock`.

The functional source change in the imported plugin is the Linux
subwindow-destruction lifetime correction in `linux/flutter_window.cc`,
`linux/flutter_window.h`, `linux/window_channel.cc`, and
`linux/window_channel.h`. The upstream callback erased the manager-owned
`FlutterWindow` from inside that same object's GTK `delete-event` callback and
then read the freed object while returning. The vendored correction makes close
scheduling idempotent, inhibits GTK's synchronous default destruction, and
defers the owning-map erase to the GTK idle queue. RustDesk's Dart `onDestroy`
handler is asynchronous because it retires textures and sessions before the
subwindow engine may disappear. Native code therefore also waits for the method
response before scheduling the idle erase. Both the Dart cleanup and the
method-response callback have returned before destruction begins.

The Linux plugin records which Flutter engine owns each plugin registration.
RustDesk's main-engine shutdown coordinator uses one explicit close-and-wait
operation that rejects any other caller and retains its method result until the
exact secondary owner has been removed and destroyed outside the manager lock.
This makes that returned Dart future a real destruction barrier before the main
engine may shut down. Ordinary and self-issued close requests keep their
initiation semantics; a secondary engine cannot receive a result after its own
destruction, and its existing response-bound `onDestroy` transaction remains
the owner of terminal destruction.

GTK destroys the secondary view's child renderer before the view necessarily
releases and finalizes its Flutter engine. The engine raster thread can still be
inside `FlCompositorOpenGL::present_layers` at that point, while renderer
finalization would otherwise dispose the compositor and clear its locked frame
mutex. The vendored Linux window teardown therefore retains the exact
`FlViewRenderer` across GTK destruction and releases that final reference from
the GTK idle queue only after the corresponding `FlEngine` has finalized. This
keeps the compositor alive until engine shutdown has retired its presentation
callbacks without delaying teardown, suppressing errors, or retaining it after
engine finality.

The imported Linux source also installed process-global GTK button-press and
button-release emission hooks with the subwindow object as callback data, but
retained and removed only the press-hook ID. The vendored correction owns both
IDs and removes both hooks before destroying the GTK window, so no global hook
can retain a dangling `FlutterWindow` pointer after owner retirement.

The vendored Dart also carries behavior-preserving analyzer hygiene required by
the release gate: it removes an impossible null-aware call and unused imports,
calls `super.initState()`, uses a real `@override`, matches overridden parameter
names, and replaces deprecated `describeEnum(edge)` with the equivalent
`edge.name` wire value. These are deliberate recorded deviations from the exact
upstream commit, not an unrecorded refresh.

The vendored Windows implementation retains the registrar's Flutter view handle
for main window ID 0 and resolves its `GA_ROOT` ancestor when an operation is
performed. RustDesk's runner registers plugins before `SetChildContent` parents
that view, so resolving and caching the root during registration permanently
mistook the child view for the top-level runner HWND. The lazy resolution keeps
ID-0 show, hide, focus, frame, and close operations attached to the actual native
window after runner initialization.

The vendored Windows secondary-window close path also retains the HWND, Flutter
engine, method channel, and manager-owned window until RustDesk's asynchronous
Dart `onDestroy` handler returns. The method result covers success, error, and
not-implemented completion, and schedules native destruction on a later window
message so the result callback and its channel have unwound before the owner is
erased. `WM_DESTROY` records terminal state without deleting the C++ owner;
`WM_NCDESTROY` completes Flutter/default handling, clears the exact HWND user-data
pointer and channel admission, and records native finality. Only after
`DestroyWindow` returns to the registered-message handler does that handler erase
the manager owner. Repeated close requests cannot start a second teardown. This
mirrors the existing Linux response-bound lifetime correction instead of
destroying the engine while remote, camera, or terminal session cleanup is still
awaiting.

On Windows the main window leaves the manager when its engine ends
(`MainWindowAttachment`). Before, a session window that was still closing could
call it through the messenger of the ended engine, and
`FlutterWindowsEngine::SendPlatformMessage` crashed on a null engine. The call
now gets the error for an unknown window.

The shared Dart method adapter owns envelope extraction and callback completion,
including the awaited window-event dispatcher. It returns one fixed error code
and message with no details for a failed request and logs only the exception
type. Original exception text and `PlatformException` fields cannot reach the
method reply, since they may contain a credential-bearing JSON source. Successful
payloads, sender IDs, replies, and explicit handler removal retain their protocol.

On Linux every method call of the plugin waits for its turn in the main loop, and
`Focus` uses the function stored under `rustdesk-raise`, for the reasons that
`../window_manager/UPSTREAM.md` gives.

The original Apache-2.0 license is retained in `LICENSE`. Do not refresh this
directory from upstream without reviewing and recording the exact new commit,
reapplying or retiring the local lifetime correction, regenerating the Flutter
lockfile, preserving or deliberately retiring the analyzer corrections, and
rerunning the exact Linux full-peer close transaction plus the Windows and macOS
build/verifier gates.
