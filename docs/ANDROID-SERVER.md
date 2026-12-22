# Control a phone

An Android phone (version 11 or later) can be controlled like a computer, within what Android allows. The app of the present source is
not finished; see [the status](../HARDENING_STATUS.md#android).

## Set it up

1. Install the app and [check it](RELEASE-VERIFICATION.md) before.
2. On the page “Share screen”, set a password. Without one the phone does not listen.
3. Press “Start screen sharing”. Android asks whether the app may record the screen: this is what lets you see it.
4. To control and not only see, switch on “RustDesk Input” in Android's settings for accessibility. If Android refuses because the app was
   not installed from a store, open the information about the app, then ⋮ and “Allow restricted settings”.
5. Allow the app to run without battery saving. Otherwise Android may end it.
6. For all files, allow access to all files. Without it, a transfer still reaches the files that Android allows.

Connect to the address of the phone, TCP port 21118. In a mobile network a phone usually has no address that can be reached from outside; at
home, a router can forward the port.

## What to expect

- The service goes on when you swipe the app away. Stop on the page ends it. The page always shows whether the phone can be reached, and why
  not.
- **After a restart, somebody has to be at the phone** to let Android record the screen again. The same holds after a crash, and from
  Android 15 on each time the screen has been locked. Files and the address stay reachable after a restart.
- Protected windows, such as those of banking apps, stay black. Android does not let other apps see them.
- Input goes through Android's accessibility service. It covers touch, the usual buttons and text, but not everything that a keyboard does.
- A clip that is copied on the phone does not reach you yet. In the other direction it works.
- Whoever has the password can see and do everything that these permissions allow.
- Recordings and logs are in the folder of the app. “Save all to a folder” copies the recordings to where you want them. Removing the app
  deletes them and the password.
