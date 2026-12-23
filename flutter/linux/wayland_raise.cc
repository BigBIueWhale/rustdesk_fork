// On Wayland no program can take back a window that is minimized, or put one in front of those of others: the desktop only marks
// its icon, and nobody sees who is calling. But the program that has the keyboard may choose which window comes next
// (xdg-activation). A new window gets the keyboard, so a tiny invisible one does, and passes it on.
//
// GTK would do the last step, but it knows only the serial of a click, and there was none.

#include "wayland_raise.h"

#if defined(GDK_WINDOWING_WAYLAND) && defined(HAS_WAYLAND_PROTOCOLS)

#include <gdk/gdkwayland.h>
#include <unistd.h>
#include "wayland_global.h"
#include "xdg-activation-v1-client-protocol.h"

namespace {

// The plugins use the same name.
const char kRaiseKey[] = "rustdesk-raise";
const char kShownKey[] = "rustdesk-shown-at";
// A window that has just been opened gets the keyboard by itself.
const gint64 kNew = 2 * G_USEC_PER_SEC;
const guint kPatience = 1500;

struct Raising {
  GtkWindow* window;
  GtkWidget* helper;
  wl_keyboard* keyboard;
  xdg_activation_v1* activation;
  xdg_activation_token_v1* token;
  guint timeout;
};

// One at a time: only one window can be in front.
Raising* raising = nullptr;

void finish() {
  Raising* done = raising;
  raising = nullptr;
  if (done->timeout != 0) g_source_remove(done->timeout);
  if (done->window != nullptr) {
    g_object_remove_weak_pointer(G_OBJECT(done->window), reinterpret_cast<gpointer*>(&done->window));
  }
  g_clear_pointer(&done->token, xdg_activation_token_v1_destroy);
  g_clear_pointer(&done->activation, xdg_activation_v1_destroy);
  if (done->keyboard != nullptr) {
    // Without the release the desktop would go on sending every key to it.
    if (wl_keyboard_get_version(done->keyboard) >= WL_KEYBOARD_RELEASE_SINCE_VERSION) {
      wl_keyboard_release(done->keyboard);
    } else {
      wl_keyboard_destroy(done->keyboard);
    }
  }
  g_clear_pointer(&done->helper, gtk_widget_destroy);
  g_free(done);
}

void on_token(void* /*data*/, xdg_activation_token_v1* /*token*/, const char* name) {
  GdkWindow* window = raising->window == nullptr ? nullptr : gtk_widget_get_window(GTK_WIDGET(raising->window));
  wl_surface* surface = window == nullptr ? nullptr : gdk_wayland_window_get_wl_surface(window);
  if (surface != nullptr) xdg_activation_v1_activate(raising->activation, name, surface);
  finish();
}

const xdg_activation_token_v1_listener kTokenListener = {on_token};

void on_enter(void* /*data*/, wl_keyboard* /*keyboard*/, uint32_t serial, wl_surface* surface, wl_array* /*keys*/) {
  GdkWindow* helper = raising->helper == nullptr ? nullptr : gtk_widget_get_window(raising->helper);
  if (raising->token != nullptr || helper == nullptr || surface != gdk_wayland_window_get_wl_surface(helper)) return;
  raising->token = xdg_activation_v1_get_activation_token(raising->activation);
  xdg_activation_token_v1_add_listener(raising->token, &kTokenListener, nullptr);
  GdkSeat* seat = gdk_display_get_default_seat(gtk_widget_get_display(raising->helper));
  xdg_activation_token_v1_set_serial(raising->token, serial, gdk_wayland_seat_get_wl_seat(seat));
  xdg_activation_token_v1_set_surface(raising->token, surface);
  xdg_activation_token_v1_commit(raising->token);
}

const wl_keyboard_listener kKeyboardListener = {
    [](void*, wl_keyboard*, uint32_t, int32_t keymap, uint32_t) { close(keymap); },
    on_enter,
    [](void*, wl_keyboard*, uint32_t, wl_surface*) {},
    [](void*, wl_keyboard*, uint32_t, uint32_t, uint32_t, uint32_t) {},
    [](void*, wl_keyboard*, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t) {},
    [](void*, wl_keyboard*, int32_t, int32_t) {},
};

// Its icon in the taskbar is marked at least.
gboolean give_up(gpointer /*data*/) {
  raising->timeout = 0;
  if (raising->window != nullptr) gtk_window_present(raising->window);
  finish();
  return G_SOURCE_REMOVE;
}

gboolean draw_nothing(GtkWidget* /*helper*/, cairo_t* cr, gpointer /*data*/) {
  cairo_set_operator(cr, CAIRO_OPERATOR_CLEAR);
  cairo_paint(cr);
  return TRUE;
}

// Without the keyboard the window only gets a mark in the taskbar.
void raise_window(GtkWindow* window, gboolean may_take_keyboard) {
  const auto* shown = static_cast<gint64*>(g_object_get_data(G_OBJECT(window), kShownKey));
  const bool is_new = shown == nullptr || g_get_monotonic_time() - *shown < kNew;
  GtkWidget* widget = GTK_WIDGET(window);
  if (!may_take_keyboard) {
    // A window that is just coming to the front needs no mark.
    if (raising != nullptr || gtk_window_is_active(window) || !gtk_widget_get_mapped(widget)) return;
    wl_display* desktop = gdk_wayland_display_get_wl_display(gtk_widget_get_display(widget));
    auto* activation = wayland::bind<xdg_activation_v1>(desktop, &xdg_activation_v1_interface);
    if (activation == nullptr) return;
    raising = g_new0(Raising, 1);
    raising->window = window;
    g_object_add_weak_pointer(G_OBJECT(window), reinterpret_cast<gpointer*>(&raising->window));
    raising->activation = activation;
    // GTK would name the last click into one of our windows. When that is what the user did last, the window would get the focus.
    raising->token = xdg_activation_v1_get_activation_token(activation);
    xdg_activation_token_v1_add_listener(raising->token, &kTokenListener, nullptr);
    xdg_activation_token_v1_commit(raising->token);
    return;
  }
  if (is_new || gtk_window_is_active(window) || !gtk_widget_get_mapped(widget)) {
    gtk_window_present(window);
    return;
  }
  if (raising != nullptr) finish();
  GdkDisplay* display = gtk_widget_get_display(widget);
  GdkSeat* seat = gdk_display_get_default_seat(display);
  // To ask for a keyboard where there never was one is an error that ends the program.
  if (seat == nullptr || (gdk_seat_get_capabilities(seat) & GDK_SEAT_CAPABILITY_KEYBOARD) == 0) {
    gtk_window_present(window);
    return;
  }
  raising = g_new0(Raising, 1);
  raising->window = window;
  g_object_add_weak_pointer(G_OBJECT(window), reinterpret_cast<gpointer*>(&raising->window));
  raising->activation =
      wayland::bind<xdg_activation_v1>(gdk_wayland_display_get_wl_display(display), &xdg_activation_v1_interface);
  if (raising->activation == nullptr) {
    gtk_window_present(window);
    finish();
    return;
  }
  raising->keyboard = wl_seat_get_keyboard(gdk_wayland_seat_get_wl_seat(seat));
  wl_keyboard_add_listener(raising->keyboard, &kKeyboardListener, nullptr);
  raising->timeout = g_timeout_add(kPatience, give_up, nullptr);

  GtkWidget* helper = gtk_window_new(GTK_WINDOW_TOPLEVEL);
  raising->helper = helper;
  gtk_window_set_title(GTK_WINDOW(helper), gtk_window_get_title(window));
  gtk_window_set_decorated(GTK_WINDOW(helper), FALSE);
  gtk_window_set_default_size(GTK_WINDOW(helper), 1, 1);
  gtk_widget_set_visual(helper, gdk_screen_get_rgba_visual(gtk_widget_get_screen(helper)));
  gtk_widget_set_app_paintable(helper, TRUE);
  g_signal_connect(helper, "draw", G_CALLBACK(draw_nothing), nullptr);
  // It has the keyboard for a moment, so Alt+F4 of somebody who does not know of it goes to it.
  g_signal_connect(helper, "delete-event", G_CALLBACK(gtk_true), nullptr);
  g_signal_connect(helper, "destroy", G_CALLBACK(gtk_widget_destroyed), &raising->helper);
  gtk_widget_show(helper);
}

void on_shown(GtkWidget* window, gpointer /*data*/) {
  auto* now = g_new(gint64, 1);
  *now = g_get_monotonic_time();
  g_object_set_data_full(G_OBJECT(window), kShownKey, now, g_free);
}

}  // namespace

void wayland_raise_init(GtkWindow* window) {
  if (!GDK_IS_WAYLAND_DISPLAY(gtk_widget_get_display(GTK_WIDGET(window)))) return;
  if (gtk_widget_get_mapped(GTK_WIDGET(window))) on_shown(GTK_WIDGET(window), nullptr);
  g_signal_connect(window, "map", G_CALLBACK(on_shown), nullptr);
  g_object_set_data(G_OBJECT(window), kRaiseKey, reinterpret_cast<gpointer>(raise_window));
}

#else

void wayland_raise_init(GtkWindow* /*window*/) {}

#endif  // defined(GDK_WINDOWING_WAYLAND) && defined(HAS_WAYLAND_PROTOCOLS)
