#ifndef WAYLAND_POINTER_LOCK_H_
#define WAYLAND_POINTER_LOCK_H_

#include <flutter_linux/flutter_linux.h>

// Answers the relative mouse mode of the session in this window, if the window is on Wayland.
void wayland_pointer_lock_init(GtkWindow* window, FlEngine* engine);

#endif  // WAYLAND_POINTER_LOCK_H_
