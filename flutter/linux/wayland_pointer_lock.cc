// The relative mouse on Wayland. No program may move the pointer there. Instead the desktop holds it in place while our
// window has the focus (pointer-constraints), and tells how the mouse moves meanwhile (relative-pointer).

#include "wayland_pointer_lock.h"

#if defined(GDK_WINDOWING_WAYLAND) && defined(HAS_WAYLAND_PROTOCOLS)

#include <cstring>
#include <gdk/gdkwayland.h>
#include <wayland-client.h>
#include "pointer-constraints-unstable-v1-client-protocol.h"
#include "relative-pointer-unstable-v1-client-protocol.h"

namespace {

struct PointerLock {
  GtkWindow* window;
  FlMethodChannel* channel;
  zwp_pointer_constraints_v1* constraints;
  zwp_relative_pointer_manager_v1* movements;
  zwp_locked_pointer_v1* lock;
  zwp_relative_pointer_v1* mouse;
  bool is_wanted;
  // The desktop lets go while another window has the focus, and takes hold again by itself.
  bool is_held;
};

void on_global(void* data, wl_registry* registry, uint32_t name, const char* interface, uint32_t /*version*/) {
  auto* self = static_cast<PointerLock*>(data);
  if (strcmp(interface, zwp_pointer_constraints_v1_interface.name) == 0) {
    self->constraints = static_cast<zwp_pointer_constraints_v1*>(
        wl_registry_bind(registry, name, &zwp_pointer_constraints_v1_interface, 1));
  } else if (strcmp(interface, zwp_relative_pointer_manager_v1_interface.name) == 0) {
    self->movements = static_cast<zwp_relative_pointer_manager_v1*>(
        wl_registry_bind(registry, name, &zwp_relative_pointer_manager_v1_interface, 1));
  }
}

void on_global_remove(void* /*data*/, wl_registry* /*registry*/, uint32_t /*name*/) {}

const wl_registry_listener kRegistryListener = {on_global, on_global_remove};

void on_held(void* data, zwp_locked_pointer_v1* /*lock*/) { static_cast<PointerLock*>(data)->is_held = true; }

void on_let_go(void* data, zwp_locked_pointer_v1* /*lock*/) { static_cast<PointerLock*>(data)->is_held = false; }

const zwp_locked_pointer_v1_listener kLockListener = {on_held, on_let_go};

void on_moved(void* data, zwp_relative_pointer_v1* /*mouse*/, uint32_t /*time_high*/, uint32_t /*time_low*/,
              wl_fixed_t dx, wl_fixed_t dy, wl_fixed_t /*dx_unaccelerated*/, wl_fixed_t /*dy_unaccelerated*/) {
  auto* self = static_cast<PointerLock*>(data);
  if (!self->is_held) return;
  g_autoptr(FlValue) movement = fl_value_new_map();
  fl_value_set_string_take(movement, "dx", fl_value_new_float(wl_fixed_to_double(dx)));
  fl_value_set_string_take(movement, "dy", fl_value_new_float(wl_fixed_to_double(dy)));
  fl_method_channel_invoke_method(self->channel, "onMouseDelta", movement, nullptr, nullptr, nullptr);
}

const zwp_relative_pointer_v1_listener kMouseListener = {on_moved};

// In a queue of its own, so that no event of GTK is handled in the middle of this.
void find_protocols(wl_display* display, PointerLock* self) {
  wl_event_queue* queue = wl_display_create_queue(display);
  auto* asking = static_cast<wl_display*>(wl_proxy_create_wrapper(display));
  wl_proxy_set_queue(reinterpret_cast<wl_proxy*>(asking), queue);
  wl_registry* registry = wl_display_get_registry(asking);
  wl_proxy_wrapper_destroy(asking);
  wl_registry_add_listener(registry, &kRegistryListener, self);
  wl_display_roundtrip_queue(display, queue);
  wl_registry_destroy(registry);
  // What they make reports to the main loop.
  if (self->constraints != nullptr) wl_proxy_set_queue(reinterpret_cast<wl_proxy*>(self->constraints), nullptr);
  if (self->movements != nullptr) wl_proxy_set_queue(reinterpret_cast<wl_proxy*>(self->movements), nullptr);
  wl_event_queue_destroy(queue);
}

void let_go(PointerLock* self) {
  g_clear_pointer(&self->lock, zwp_locked_pointer_v1_destroy);
  g_clear_pointer(&self->mouse, zwp_relative_pointer_v1_destroy);
  self->is_held = false;
}

bool hold(PointerLock* self) {
  if (self->lock != nullptr) return true;
  GdkWindow* window = gtk_widget_get_window(GTK_WIDGET(self->window));
  if (window == nullptr) return false;
  GdkDisplay* display = gdk_window_get_display(window);
  if (self->constraints == nullptr || self->movements == nullptr) {
    find_protocols(gdk_wayland_display_get_wl_display(display), self);
    if (self->constraints == nullptr || self->movements == nullptr) return false;
  }
  GdkDevice* device = gdk_seat_get_pointer(gdk_display_get_default_seat(display));
  wl_pointer* pointer = device == nullptr ? nullptr : gdk_wayland_device_get_wl_pointer(device);
  wl_surface* surface = gdk_wayland_window_get_wl_surface(window);
  if (pointer == nullptr || surface == nullptr) return false;
  self->mouse = zwp_relative_pointer_manager_v1_get_relative_pointer(self->movements, pointer);
  zwp_relative_pointer_v1_add_listener(self->mouse, &kMouseListener, self);
  self->lock = zwp_pointer_constraints_v1_lock_pointer(self->constraints, surface, pointer, nullptr,
                                                       ZWP_POINTER_CONSTRAINTS_V1_LIFETIME_PERSISTENT);
  zwp_locked_pointer_v1_add_listener(self->lock, &kLockListener, self);
  return true;
}

void on_call(FlMethodChannel* /*channel*/, FlMethodCall* call, gpointer data) {
  auto* self = static_cast<PointerLock*>(data);
  const gchar* method = fl_method_call_get_name(call);
  g_autoptr(FlMethodResponse) response = nullptr;
  if (strcmp(method, "enableNativeRelativeMouseMode") == 0) {
    self->is_wanted = hold(self);
    g_autoptr(FlValue) is_on = fl_value_new_bool(self->is_wanted);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(is_on));
  } else if (strcmp(method, "disableNativeRelativeMouseMode") == 0) {
    self->is_wanted = false;
    let_go(self);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else {
    response = FL_METHOD_RESPONSE(fl_method_not_implemented_response_new());
  }
  fl_method_call_respond(call, response, nullptr);
}

// Ctrl+Alt frees the pointer. Dart does that too, but it can hang or be busy with a session that does, and in a session the
// desktop keeps none of its own shortcuts.
gboolean on_key(GtkWidget* /*window*/, GdkEventKey* event, gpointer data) {
  auto* self = static_cast<PointerLock*>(data);
  const bool is_ctrl = event->keyval == GDK_KEY_Control_L || event->keyval == GDK_KEY_Control_R;
  const bool is_alt = event->keyval == GDK_KEY_Alt_L || event->keyval == GDK_KEY_Alt_R || event->keyval == GDK_KEY_Meta_L;
  if (self->is_wanted && ((is_ctrl && (event->state & GDK_MOD1_MASK)) || (is_alt && (event->state & GDK_CONTROL_MASK)))) {
    self->is_wanted = false;
    let_go(self);
    fl_method_channel_invoke_method(self->channel, "onMouseReleased", nullptr, nullptr, nullptr, nullptr);
  }
  // Dart has to see it too, so that no key stays down at the other computer.
  return FALSE;
}

// A window that goes and comes, as when it is brought to the front, has another surface afterwards.
void on_unmap(GtkWidget* /*window*/, gpointer data) { let_go(static_cast<PointerLock*>(data)); }

void on_map(GtkWidget* /*window*/, gpointer data) {
  auto* self = static_cast<PointerLock*>(data);
  if (self->is_wanted) hold(self);
}

void pointer_lock_free(gpointer data) {
  auto* self = static_cast<PointerLock*>(data);
  let_go(self);
  g_clear_pointer(&self->constraints, zwp_pointer_constraints_v1_destroy);
  g_clear_pointer(&self->movements, zwp_relative_pointer_manager_v1_destroy);
  fl_method_channel_set_method_call_handler(self->channel, nullptr, nullptr, nullptr);
  g_object_unref(self->channel);
  g_free(self);
}

}  // namespace

void wayland_pointer_lock_init(GtkWindow* window, FlEngine* engine) {
  if (!GDK_IS_WAYLAND_DISPLAY(gtk_widget_get_display(GTK_WIDGET(window)))) return;
  auto* self = g_new0(PointerLock, 1);
  self->window = window;
  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  self->channel = fl_method_channel_new(fl_engine_get_binary_messenger(engine), "org.rustdesk.rustdesk/host",
                                        FL_METHOD_CODEC(codec));
  fl_method_channel_set_method_call_handler(self->channel, on_call, self, nullptr);
  g_signal_connect(window, "key-press-event", G_CALLBACK(on_key), self);
  g_signal_connect(window, "unmap", G_CALLBACK(on_unmap), self);
  g_signal_connect_after(window, "map", G_CALLBACK(on_map), self);
  // Ends with the window.
  g_object_set_data_full(G_OBJECT(window), "wayland-pointer-lock", self, pointer_lock_free);
}

#else

void wayland_pointer_lock_init(GtkWindow* /*window*/, FlEngine* /*engine*/) {}

#endif  // defined(GDK_WINDOWING_WAYLAND) && defined(HAS_WAYLAND_PROTOCOLS)
