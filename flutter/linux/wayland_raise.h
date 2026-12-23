#ifndef WAYLAND_RAISE_H_
#define WAYLAND_RAISE_H_

#include <gtk/gtk.h>

// Lets the plugins of the windows bring this one to the front on Wayland too. They find the function under kRaiseKey.
void wayland_raise_init(GtkWindow* window);

#endif  // WAYLAND_RAISE_H_
