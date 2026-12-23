#include "../texture_rgba_renderer_plugin.cc"

#include <cstdint>
#include <cstring>
#include <iostream>

namespace {

struct TestTextureRegistrar {
  GObject parent_instance;
  guint mark_count;
  std::vector<FlTexture*>* marked;
  gboolean mark_result;
  guint unregister_count;
  gboolean unregister_result;
};

struct TestTextureRegistrarClass {
  GObjectClass parent_class;
};

static void test_texture_registrar_interface_init(
    FlTextureRegistrarInterface* interface);

G_DEFINE_TYPE_WITH_CODE(
    TestTextureRegistrar, test_texture_registrar, G_TYPE_OBJECT,
    G_IMPLEMENT_INTERFACE(fl_texture_registrar_get_type(),
                          test_texture_registrar_interface_init))

static gboolean test_register_texture(FlTextureRegistrar*, FlTexture*) {
  return TRUE;
}

static FlTexture* test_lookup_texture(FlTextureRegistrar*, int64_t) {
  return nullptr;
}

static gboolean test_mark_texture_frame_available(FlTextureRegistrar* registrar,
                                                  FlTexture* texture) {
  auto* self = reinterpret_cast<TestTextureRegistrar*>(registrar);
  ++self->mark_count;
  self->marked->push_back(texture);
  return self->mark_result;
}

static gboolean test_unregister_texture(FlTextureRegistrar* registrar,
                                        FlTexture*) {
  auto* self = reinterpret_cast<TestTextureRegistrar*>(registrar);
  ++self->unregister_count;
  return self->unregister_result;
}

static void test_shutdown(FlTextureRegistrar*) {}

static void test_texture_registrar_interface_init(
    FlTextureRegistrarInterface* interface) {
  interface->register_texture = test_register_texture;
  interface->lookup_texture = test_lookup_texture;
  interface->mark_texture_frame_available = test_mark_texture_frame_available;
  interface->unregister_texture = test_unregister_texture;
  interface->shutdown = test_shutdown;
}

static void test_texture_registrar_class_init(TestTextureRegistrarClass*) {}

static void test_texture_registrar_init(TestTextureRegistrar* self) {
  self->mark_count = 0;
  self->marked = new std::vector<FlTexture*>();
  self->mark_result = TRUE;
  self->unregister_count = 0;
  self->unregister_result = TRUE;
}

// Long enough for everything that waits for `ms`.
void main_loop_for(guint ms) {
  bool over = false;
  // After everything else that is due, also on a busy computer.
  g_timeout_add_full(
      G_PRIORITY_LOW, ms,
      [](gpointer over) -> gboolean {
        *reinterpret_cast<bool*>(over) = true;
        return G_SOURCE_REMOVE;
      },
      &over, nullptr);
  while (!over) {
    g_main_context_iteration(nullptr, TRUE);
  }
}

void mark_finalized(gpointer data, GObject*) {
  *reinterpret_cast<bool*>(data) = true;
}

bool check(bool condition, const char* message) {
  if (!condition) {
    std::cerr << "FAIL: " << message << '\n';
  }
  return condition;
}

bool copy_pixels(TextureRgba* texture, const uint8_t** buffer, uint32_t* width,
                 uint32_t* height, GError** error) {
  return texture_rgba_copy_pixels(
      reinterpret_cast<FlPixelBufferTexture*>(texture), buffer, width, height,
      error);
}

}  // namespace

int main() {
  auto* registrar = reinterpret_cast<TestTextureRegistrar*>(
      g_object_new(test_texture_registrar_get_type(), nullptr));
  TextureRgba* texture = texture_rgba_new(FL_TEXTURE_REGISTRAR(registrar));
  // Production assigns this sentinel immediately after registrar registration.
  texture->texture_id = 17;

  const uint8_t frame_a[] = {
      1, 2,  3,  4,  5,  6,  7,  8,  90, 90, 90, 90, 90, 90, 90, 90,
      9, 10, 11, 12, 13, 14, 15, 16, 91, 91, 91, 91, 91, 91, 91, 91,
  };
  const uint8_t frame_b[] = {
      21, 22, 23, 24, 25, 26, 27, 28, 92, 92, 92, 92, 92, 92, 92, 92,
      29, 30, 31, 32, 33, 34, 35, 36, 93, 93, 93, 93, 93, 93, 93, 93,
  };
  const uint8_t packed_a[] = {
      1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
  };
  const uint8_t packed_b[] = {
      21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36,
  };

  bool passed = true;
  passed &= check(
      FlutterRgbaRendererPluginTryOnRgba(texture, frame_a, sizeof(frame_a), 2,
                                         2, 16) == 1,
      "C-ABI first frame was rejected");
  const uint8_t* place = texture->buffer;
  passed &= check(
      texture_rgba_mark_frame(texture, frame_b, sizeof(frame_b), 2, 2, 16),
      "latest pending frame was rejected");
  passed &= check(texture->buffer == place,
                  "a frame that replaces a waiting one took another place");
  passed &= check(registrar->mark_count == 2,
                  "each pending-frame update did not notify the registrar");
  passed &= check(FlutterRgbaRendererPluginTryNotifyPending(texture) == 1,
                  "C-ABI pending frame could not be re-notified");
  passed &= check(registrar->mark_count == 3,
                  "pending-frame re-notification did not reach the registrar");

  const uint8_t* copied = nullptr;
  uint32_t width = 0;
  uint32_t height = 0;
  GError* error = nullptr;
  passed &= check(FlutterRgbaRendererPluginIsPending(texture) == 1,
                  "a waiting frame was not reported");
  passed &= check(copy_pixels(texture, &copied, &width, &height, &error),
                  "latest pending frame was not copied");
  passed &= check(FlutterRgbaRendererPluginIsPending(texture) == 0,
                  "a copied frame still waits");
  passed &= check(error == nullptr, "successful copy reported an error");
  passed &= check(width == 2 && height == 2,
                  "copied frame dimensions were incorrect");
  passed &= check(
      copied != nullptr && std::memcmp(copied, packed_b, sizeof(packed_b)) == 0,
      "stride-packed latest frame bytes were incorrect");
  passed &= check(FlutterRgbaRendererPluginTryNotifyPending(texture) == 1,
                  "idle live texture rejected re-notification");
  passed &= check(registrar->mark_count == 3,
                  "idle texture emitted a spurious frame notification");

  registrar->mark_result = FALSE;
  passed &= check(
      FlutterRgbaRendererPluginTryOnRgba(texture, frame_a, sizeof(frame_a), 2,
                                         2, 16) == 0,
      "C-ABI failed registrar notification was accepted");
  copied = nullptr;
  width = 0;
  height = 0;
  passed &= check(copy_pixels(texture, &copied, &width, &height, &error),
                  "last presented frame was lost after notification failure");
  passed &= check(error == nullptr, "prior-frame copy reported an error");
  passed &= check(width == 2 && height == 2 && copied != nullptr &&
                      std::memcmp(copied, packed_b, sizeof(packed_b)) == 0,
                  "notification failure corrupted the presented frame");
  registrar->mark_result = TRUE;
  passed &= check(
      texture_rgba_mark_frame(texture, frame_a, sizeof(frame_a), 2, 2, 16),
      "pre-retirement pending frame was rejected");
  registrar->mark_result = FALSE;
  passed &= check(FlutterRgbaRendererPluginTryNotifyPending(texture) == 0,
                  "failed pending-frame re-notification was accepted");
  copied = nullptr;
  width = 0;
  height = 0;
  passed &= check(copy_pixels(texture, &copied, &width, &height, &error),
                  "failed re-notification consumed the pending frame");
  passed &= check(error == nullptr, "re-notification retry copy reported an error");
  passed &= check(width == 2 && height == 2 && copied != nullptr &&
                      std::memcmp(copied, packed_a, sizeof(packed_a)) == 0,
                  "re-notification retry copied the wrong pending frame");
  const uint8_t* presented = copied;
  registrar->mark_result = TRUE;
  passed &= check(
      texture_rgba_mark_frame(texture, frame_b, sizeof(frame_b), 2, 2, 16),
      "retirement-bound pending frame was rejected");
  texture_rgba_retire(texture);
  passed &= check(texture->buffer == nullptr && !texture->buffer_ready &&
                      texture->buffer_width == 0 && texture->buffer_height == 0,
                  "retirement retained pending frame state");
  passed &= check(
      texture->prior_buffer == presented &&
          std::memcmp(texture->prior_buffer, packed_a, sizeof(packed_a)) == 0,
      "retirement released the presented frame too early");
  copied = nullptr;
  width = 0;
  height = 0;
  passed &= check(!copy_pixels(texture, &copied, &width, &height, &error),
                  "a pending frame crossed the retirement boundary");
  passed &= check(error != nullptr &&
                      std::strcmp(error->message, "texture is retired") == 0,
                  "retired copy did not report the retirement cause");
  g_clear_error(&error);
  passed &= check(
      !texture_rgba_mark_frame(texture, frame_b, sizeof(frame_b), 2, 2, 16),
      "a retired texture accepted a new frame");
  passed &= check(FlutterRgbaRendererPluginTryNotifyPending(texture) == 0,
                  "a retired texture accepted re-notification");
  passed &= check(FlutterRgbaRendererPluginIsPending(texture) == 0,
                  "nobody takes the frame of a retired texture");

  g_object_unref(texture);

  auto* plugin = TEXTURE_RGBA_RENDERER_PLUGIN(
      g_object_new(texture_rgba_renderer_plugin_get_type(), nullptr));
  plugin->texture_registrar = FL_TEXTURE_REGISTRAR(registrar);

  bool failed_texture_finalized = false;
  TextureRgba* failed_texture = texture_rgba_new(plugin->texture_registrar);
  failed_texture->texture_id = 23;
  g_object_weak_ref(G_OBJECT(failed_texture), mark_finalized,
                    &failed_texture_finalized);
  plugin->renderers->emplace(101, failed_texture);
  registrar->unregister_result = FALSE;
  passed &= check(!close_texture(plugin, 101),
                  "failed unregister was reported as successful close");
  passed &= check(registrar->unregister_count == 1,
                  "failed unregister did not reach the registrar exactly once");
  passed &= check(!failed_texture_finalized,
                  "failed unregister finalized callback-reachable storage");
  passed &= check(plugin->renderers->find(101) != plugin->renderers->end() &&
                      plugin->renderers->find(101)->second == failed_texture,
                  "failed unregister did not retain its exact texture owner");
  passed &= check(!plugin->renderers->emplace(101, nullptr).second,
                  "failed unregister allowed a replacement owner");
  passed &= check(!texture_rgba_is_live(failed_texture),
                  "failed-close owner remained pointer-discoverable");
  passed &= check(
      !texture_rgba_mark_frame(failed_texture, frame_a, sizeof(frame_a), 2, 2,
                               16),
      "failed-close owner accepted a later frame");

  registrar->unregister_result = TRUE;
  passed &= check(!close_texture(plugin, 101),
                  "terminal failed close was retried through the public owner");
  passed &= check(registrar->unregister_count == 1,
                  "terminal failed close issued a second unregister");

  bool closed_texture_finalized = false;
  TextureRgba* closed_texture = texture_rgba_new(plugin->texture_registrar);
  closed_texture->texture_id = 29;
  g_object_weak_ref(G_OBJECT(closed_texture), mark_finalized,
                    &closed_texture_finalized);
  plugin->renderers->emplace(102, closed_texture);
  hand_over_ms = 20;
  raster_grace_ms = 60;
  registrar->mark_result = TRUE;
  passed &= check(
      texture_rgba_mark_frame(closed_texture, frame_a, sizeof(frame_a), 2, 2,
                              16),
      "last frame before the close was rejected");
  copied = nullptr;
  passed &= check(copy_pixels(closed_texture, &copied, &width, &height, &error),
                  "last frame before the close was not copied");
  passed &= check(close_texture(plugin, 102),
                  "successful unregister did not close its exact texture");
  passed &= check(registrar->unregister_count == 2,
                  "successful close did not issue one exact unregister");
  passed &= check(!closed_texture_finalized && copied != nullptr &&
                      std::memcmp(copied, packed_a, sizeof(packed_a)) == 0,
                  "close freed the pixels under a frame in progress");
  while (!closed_texture_finalized &&
         g_main_context_iteration(nullptr, TRUE)) {
  }
  passed &= check(plugin->renderers->find(102) == plugin->renderers->end(),
                  "successful close retained its renderer-map entry");

  // A window that is used again deletes the texture of its former session where its
  // OpenGL context is current, which is where it asks for pictures.
  bool former_finalized = false;
  TextureRgba* former =
      texture_rgba_new(plugin->texture_registrar, plugin->closed);
  former->texture_id = 31;
  g_object_weak_ref(G_OBJECT(former), mark_finalized, &former_finalized);
  plugin->renderers->emplace(103, former);
  passed &= check(
      texture_rgba_mark_frame(former, frame_a, sizeof(frame_a), 2, 2, 16) &&
          copy_pixels(former, &copied, &width, &height, &error),
      "the former session has no picture");
  passed &= check(close_texture(plugin, 103), "the former session did not end");
  TextureRgba* next =
      texture_rgba_new(plugin->texture_registrar, plugin->closed);
  next->texture_id = 37;
  plugin->renderers->emplace(104, next);
  passed &= check(
      texture_rgba_mark_frame(next, frame_b, sizeof(frame_b), 2, 2, 16) &&
          copy_pixels(next, &copied, &width, &height, &error),
      "the next session has no picture");
  passed &= check(!former_finalized,
                  "a texture was deleted under a frame in progress");
  main_loop_for(200);
  passed &= check(!former_finalized && former->prior_buffer != nullptr,
                  "a texture was deleted without its OpenGL context");
  passed &= check(copy_pixels(next, &copied, &width, &height, &error),
                  "the next session lost its picture");
  passed &= check(former_finalized,
                  "the picture of the former session stays in the window");
  registrar->unregister_count = 2;

  // A large picture goes back to the system at the close, because the displays
  // that are shown then may need its memory. Its address stays valid for a frame
  // in progress, which finds black there, until no such frame can be left. The
  // texture itself waits for the window after that.
  const uint32_t side = 1024;
  const size_t size = static_cast<size_t>(side) * side * 4;
  std::vector<uint8_t> large(size, 7);
  bool large_finalized = false;
  TextureRgba* closing =
      texture_rgba_new(plugin->texture_registrar, plugin->closed);
  closing->texture_id = 41;
  g_object_weak_ref(G_OBJECT(closing), mark_finalized, &large_finalized);
  plugin->renderers->emplace(105, closing);
  passed &= check(
      texture_rgba_mark_frame(closing, large.data(), static_cast<int>(size),
                              side, side, 0),
      "a large picture was rejected");
  passed &= check(FlutterRgbaRendererPluginIsPending(closing) == 1,
                  "a picture that waits for the window is not pending");
  // The window has not taken it, so the next one needs no more memory.
  const uint8_t* waiting = closing->buffer;
  large[0] = 8;
  passed &= check(
      texture_rgba_mark_frame(closing, large.data(), static_cast<int>(size),
                              side, side, 0) &&
          closing->buffer == waiting && waiting[0] == 8,
      "a picture that nobody has taken was not replaced in its place");
  passed &= check(copy_pixels(closing, &copied, &width, &height, &error) &&
                      copied == waiting && width == side,
                  "a large picture was not copied");
  passed &= check(FlutterRgbaRendererPluginIsPending(closing) == 0,
                  "a picture that the window has taken is still pending");
  passed &= check(close_texture(plugin, 105), "a large picture did not close");
  size_t left = 0;
  for (size_t i = 0; i < size; ++i) {
    left += copied[i] != 0;
  }
  passed &= check(left < 2 * 4096, "the memory of a closed picture stays");
  passed &= check(closing->prior_buffer == copied && !large_finalized,
                  "the address of a closed picture is gone too early");
  // Also long after that, only the raster thread may take the address away.
  main_loop_for(200);
  passed &= check(!large_finalized && closing->prior_buffer == copied &&
                      copied[size / 2] == 0,
                  "a large texture was deleted without its OpenGL context");
  passed &= check(copy_pixels(next, &copied, &width, &height, &error) &&
                      large_finalized,
                  "a large texture stays in the window");
  registrar->unregister_count = 2;

  // A window that gets no further picture. As Flutter does, this asks only the
  // textures that were announced. One of them rests, and the other one never had
  // a picture, because there is no memory for it.
  for (const bool rests : {true, false}) {
    auto* window = TEXTURE_RGBA_RENDERER_PLUGIN(
        g_object_new(texture_rgba_renderer_plugin_get_type(), nullptr));
    window->texture_registrar = FL_TEXTURE_REGISTRAR(registrar);
    bool gone = false;
    TextureRgba* leaving =
        texture_rgba_new(window->texture_registrar, window->closed);
    leaving->texture_id = 43;
    g_object_weak_ref(G_OBJECT(leaving), mark_finalized, &gone);
    window->renderers->emplace(1, leaving);
    passed &= check(
        texture_rgba_mark_frame(leaving, frame_a, sizeof(frame_a), 2, 2, 16) &&
            copy_pixels(leaving, &copied, &width, &height, &error),
        "the display that is closed next has no picture");
    TextureRgba* staying =
        texture_rgba_new(window->texture_registrar, window->closed);
    staying->texture_id = 47;
    window->renderers->emplace(2, staying);
    if (rests) {
      passed &= check(
          texture_rgba_mark_frame(staying, frame_b, sizeof(frame_b), 2, 2, 16) &&
              copy_pixels(staying, &copied, &width, &height, &error),
          "the display that rests has no picture");
    }
    registrar->marked->clear();
    passed &= check(close_texture(window, 1), "a display did not close");
    passed &= check(registrar->marked->empty(),
                    "a picture was announced while a frame may be in progress");
    main_loop_for(40);
    passed &= check(!gone && registrar->marked->size() == 1 &&
                        registrar->marked->front() == FL_TEXTURE(staying),
                    "nobody asks the display that is still open");
    copied = nullptr;
    const bool has_picture =
        copy_pixels(staying, &copied, &width, &height, &error);
    passed &= check(has_picture == rests && (error == nullptr) == rests,
                    "the announcement changed what the open display shows");
    passed &= check(!rests || std::memcmp(copied, packed_b, sizeof(packed_b)) == 0,
                    "the display that rests lost its picture");
    g_clear_error(&error);
    passed &= check(gone, "a closed texture stays in a window that rests");
    g_object_unref(window);
  }
  registrar->unregister_count = 2;

  // The window ends while the texture of a closed session waits.
  bool last_finalized = false;
  g_object_weak_ref(G_OBJECT(next), mark_finalized, &last_finalized);
  passed &= check(close_texture(plugin, 104), "the last session did not end");
  main_loop_for(200);
  passed &= check(!last_finalized, "the last texture did not wait");
  registrar->unregister_count = 2;

  g_object_unref(plugin);
  passed &= check(!last_finalized,
                  "a texture was deleted under the last frame of its window");
  passed &= check(registrar->unregister_count == 3,
                  "plugin teardown did not retry the retained exact owner");
  passed &= check(!failed_texture_finalized,
                  "teardown freed a texture under a frame in progress");
  // Both go when no frame of that window can be left.
  while (!(failed_texture_finalized && last_finalized) &&
         g_main_context_iteration(nullptr, TRUE)) {
  }
  g_object_unref(registrar);
  if (!passed) {
    return 1;
  }
  std::cout << "texture_rgba_renderer_plugin_test: PASS\n";
  return 0;
}
