# Control a phone

An Android phone (version 11 or later) can be controlled like a computer, within what Android allows. It has been tried in emulators with Android 11, 14
and 16, not on a real phone yet; see [the status](../HARDENING_STATUS.md#android).

## Set it up

1. Install the app and [check it](RELEASE-VERIFICATION.md) before.
2. On the page “Share screen”, open ⋮ at the top and set a password. Take the one that RustDesk suggests: whoever steals the phone can try a thousand
   passwords every second. Without a password the phone does not listen.
3. Press “Start screen sharing”. Android asks whether the app may send notifications and always run in the background, which it needs to stay
   reachable, and then whether it may record the screen: this is what lets you see it.
4. To control and not only see, switch on “RustDesk Input” in Android's settings for accessibility. If Android refuses because the app was
   not installed from a store, open the information about the app, then ⋮ and “Allow restricted settings”.
5. For all files, allow access to all files. Without it, a transfer still reaches the files that Android allows.

Connect to the address of the phone, TCP port 21118. In a mobile network a phone usually has no address that can be reached from outside; at
home, a router can forward the port.

## What to expect

- The service goes on when you swipe the app away. Stop on the page ends it. The page always shows whether the phone can be reached, and why
  not.
- **After a restart, a crash or an update** the phone can be reached again by itself, also before its PIN is entered. Until Android may record the
  screen again, “RustDesk Input” shows it, slower and without sound, so you can unlock the phone and answer Android's question from afar. Type
  the PIN on your keyboard: the field for it is black, but the phone shows how many digits there were. On Android 11 and 12 you see the field;
  press the digits in the picture there. From
  the second release of Android 16 on, only a person at the phone can answer it. After you have pressed Stop, only a person starts it again.
- Protected windows, such as those of banking apps, stay black. Android does not let other apps see them.
- Input goes through Android's accessibility service. It covers touch, the usual buttons and text, but not everything that a keyboard does.
- Text that is copied on the phone reaches you while “RustDesk Input” is on and the phone is unlocked. Pictures stay on it. The
  other direction works always.
- Whoever has the password can see and do everything that these permissions allow.
- Recordings and logs are in the folder of the app. “Save all to a folder” copies the recordings to where you want them. Removing the app
  deletes them and the password.
