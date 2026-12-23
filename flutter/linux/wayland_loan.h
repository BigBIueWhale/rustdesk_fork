#ifndef WAYLAND_LOAN_H_
#define WAYLAND_LOAN_H_

#include <gtk/gtk.h>

#if defined(GDK_WINDOWING_WAYLAND) && defined(HAS_WAYLAND_PROTOCOLS)

namespace wayland {

// The desktop lends a session its pointer and its shortcuts. Flutter runs Dart in the thread of GTK, so when anything there hangs,
// nobody reads the keys any more that would give them back, and the person sits before a dead window with a dead desktop.
// This watches the main loop from another thread meanwhile. When it has not turned for about four seconds, `give_back` gets
// `*object`, which is nullptr from then on. If the loop turns again, `on_lost` is called in it.
void lend(void** object, void (*give_back)(void*), void (*on_lost)(void*), void* data);

// Ends the watch, before the owner gives the object back himself. Does nothing without one.
void settle(void** object);

}  // namespace wayland

#endif  // defined(GDK_WINDOWING_WAYLAND) && defined(HAS_WAYLAND_PROTOCOLS)

#endif  // WAYLAND_LOAN_H_
