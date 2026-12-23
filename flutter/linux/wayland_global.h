#ifndef WAYLAND_GLOBAL_H_
#define WAYLAND_GLOBAL_H_

#include <cstring>
#include <wayland-client.h>

namespace wayland {

// A binding of our own to what the desktop offers under this name, version 1, or nullptr. It asks in a queue of its own, so that
// no event of GTK is handled in the middle of this. What the binding makes reports to the main loop.
template <typename Global>
Global* bind(wl_display* display, const wl_interface* interface) {
  struct Search {
    const wl_interface* interface;
    void* found;
  } search = {interface, nullptr};
  static const wl_registry_listener kListener = {
      [](void* data, wl_registry* registry, uint32_t name, const char* offered, uint32_t /*version*/) {
        auto* search = static_cast<Search*>(data);
        if (search->found == nullptr && strcmp(offered, search->interface->name) == 0) {
          search->found = wl_registry_bind(registry, name, search->interface, 1);
        }
      },
      [](void* /*data*/, wl_registry* /*registry*/, uint32_t /*name*/) {}};
  wl_event_queue* queue = wl_display_create_queue(display);
  auto* asking = static_cast<wl_display*>(wl_proxy_create_wrapper(display));
  wl_proxy_set_queue(reinterpret_cast<wl_proxy*>(asking), queue);
  wl_registry* registry = wl_display_get_registry(asking);
  wl_proxy_wrapper_destroy(asking);
  wl_registry_add_listener(registry, &kListener, &search);
  wl_display_roundtrip_queue(display, queue);
  wl_registry_destroy(registry);
  if (search.found != nullptr) wl_proxy_set_queue(static_cast<wl_proxy*>(search.found), nullptr);
  wl_event_queue_destroy(queue);
  return static_cast<Global*>(search.found);
}

}  // namespace wayland

#endif  // WAYLAND_GLOBAL_H_
