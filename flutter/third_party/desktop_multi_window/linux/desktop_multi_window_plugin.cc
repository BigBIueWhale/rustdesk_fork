#include "include/desktop_multi_window/desktop_multi_window_plugin.h"

#include <flutter_linux/flutter_linux.h>
#include <gtk/gtk.h>

#include <cstring>

#include "multi_window_manager.h"
#include "desktop_multi_window_plugin_internal.h"

#define DESKTOP_MULTI_WINDOW_PLUGIN(obj) \
  (G_TYPE_CHECK_INSTANCE_CAST((obj), desktop_multi_window_plugin_get_type(), \
                              DesktopMultiWindowPlugin))

extern bool rustdesk_is_subwindow;

struct _DesktopMultiWindowPlugin {
  GObject parent_instance;
  int64_t window_id;
};

G_DEFINE_TYPE(DesktopMultiWindowPlugin, desktop_multi_window_plugin, g_object_get_type())

// Called when a method call is received from Flutter.
static void desktop_multi_window_plugin_handle_method_call(
    DesktopMultiWindowPlugin *self,
    FlMethodCall *method_call) {
  g_autoptr(FlMethodResponse) response;

  const gchar *method = fl_method_call_get_name(method_call);

  if (g_strcmp0(method, "createWindow") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto *arguments = fl_value_get_string(args);
    auto window = MultiWindowManager::Instance()->Create(arguments);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(fl_value_new_int(window)));
  } else if (g_strcmp0(method, "show") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(args);
    MultiWindowManager::Instance()->Show(window_id);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else if (g_strcmp0(method, "hide") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(args);
    MultiWindowManager::Instance()->Hide(window_id);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else if (g_strcmp0(method, "isHidden") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(args);
    auto isHidden = MultiWindowManager::Instance()->IsHidden(window_id);
    response = FL_METHOD_RESPONSE(
        fl_method_success_response_new(fl_value_new_bool(isHidden)));
  } else if (g_strcmp0(method, "close") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(args);
    MultiWindowManager::Instance()->Close(window_id);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else if (g_strcmp0(method, "closeWindowAndWaitForNativeDestroy") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(args);
    if (self->window_id != 0 || window_id <= 0) {
      response = FL_METHOD_RESPONSE(fl_method_error_response_new(
          "invalid-close-owner",
          "only the main engine may await secondary-window destruction",
          nullptr));
    } else {
      auto *retained_call =
          static_cast<FlMethodCall *>(g_object_ref(method_call));
      if (MultiWindowManager::Instance()->CloseAndWait(
          window_id, [retained_call]() {
            g_autoptr(FlMethodResponse) close_response = FL_METHOD_RESPONSE(
                fl_method_success_response_new(nullptr));
            fl_method_call_respond(retained_call, close_response, nullptr);
            g_object_unref(retained_call);
          })) {
        return;
      }
      g_object_unref(retained_call);
      response = FL_METHOD_RESPONSE(fl_method_error_response_new(
          "close-already-pending",
          "secondary-window destruction already has an owner", nullptr));
    }
  } else if (g_strcmp0(method, "center") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(args);
    MultiWindowManager::Instance()->Center(window_id);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else if (g_strcmp0(method, "setFrame") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(fl_value_lookup_string(args, "windowId"));
    auto left = fl_value_get_float(fl_value_lookup_string(args, "left"));
    auto top = fl_value_get_float(fl_value_lookup_string(args, "top"));
    auto width = fl_value_get_float(fl_value_lookup_string(args, "width"));
    auto height = fl_value_get_float(fl_value_lookup_string(args, "height"));
    MultiWindowManager::Instance()->SetFrame(window_id, left, top, width, height);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else if (g_strcmp0(method, "getFrame") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(fl_value_lookup_string(args, "windowId"));
    g_autoptr(FlValue) result = MultiWindowManager::Instance()->GetFrame(window_id);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(result));
  } else if (g_strcmp0(method, "setTitle") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(fl_value_lookup_string(args, "windowId"));
    auto title = fl_value_get_string(fl_value_lookup_string(args, "title"));
    MultiWindowManager::Instance()->SetTitle(window_id, title);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else if (g_strcmp0(method, "getAllSubWindowIds") == 0) {
    auto window_ids = MultiWindowManager::Instance()->GetAllSubWindowIds();
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(
        fl_value_new_int64_list(window_ids.data(), window_ids.size())));
  } else if (g_strcmp0(method, "focus") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(args);
    MultiWindowManager::Instance()->Focus(window_id);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else if (g_strcmp0(method, "setFullscreen") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(fl_value_lookup_string(args, "windowId"));
    auto fullscreen = fl_value_get_bool(fl_value_lookup_string(args, "fullscreen"));
    MultiWindowManager::Instance()->SetFullscreen(window_id, fullscreen);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else if (g_strcmp0(method, "isFullScreen") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(fl_value_lookup_string(args, "windowId"));
    auto isFullScreen = MultiWindowManager::Instance()->IsFullScreen(window_id);
    response = FL_METHOD_RESPONSE(
        fl_method_success_response_new(fl_value_new_bool(isFullScreen)));
  } else if (g_strcmp0(method, "startDragging") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(args);
    MultiWindowManager::Instance()->StartDragging(window_id);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else if (g_strcmp0(method, "minimize") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(args);
    MultiWindowManager::Instance()->Minimize(window_id);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else if (g_strcmp0(method, "maximize") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(args);
    MultiWindowManager::Instance()->Maximize(window_id);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else if (g_strcmp0(method, "unmaximize") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(args);
    MultiWindowManager::Instance()->Unmaximize(window_id);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else if (g_strcmp0(method, "isMaximized") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(args);
    auto isMaximized = MultiWindowManager::Instance()->IsMaximized(window_id);
    g_autoptr(FlValue) result = fl_value_new_bool(isMaximized);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(result));
  } else if (g_strcmp0(method, "isMinimized") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(args);
    auto isMinimized = MultiWindowManager::Instance()->IsMinimized(window_id);
    g_autoptr(FlValue) result = fl_value_new_bool(isMinimized);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(result));
  } else if (g_strcmp0(method, "startResizing") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(fl_value_lookup_string(args, "windowId"));
    MultiWindowManager::Instance()->StartResizing(window_id, args);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else if (g_strcmp0(method, "showTitleBar") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(fl_value_lookup_string(args, "windowId"));
    auto show = fl_value_get_bool(fl_value_lookup_string(args, "show"));
    MultiWindowManager::Instance()->ShowTitlebar(window_id, show);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else if (g_strcmp0(method, "isPreventClose") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(args);
    auto isPreventClose = MultiWindowManager::Instance()->IsPreventClose(window_id);
    g_autoptr(FlValue) result = fl_value_new_bool(isPreventClose);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(result));
  } else if (g_strcmp0(method, "setPreventClose") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(fl_value_lookup_string(args, "windowId"));
    auto setPreventClose = fl_value_get_bool(fl_value_lookup_string(args, "setPreventClose"));
    MultiWindowManager::Instance()->SetPreventClose(window_id, setPreventClose);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else if (g_strcmp0(method, "getXID") == 0) {
    auto *args = fl_method_call_get_args(method_call);
    auto window_id = fl_value_get_int(fl_value_lookup_string(args, "windowId"));
    auto xid = MultiWindowManager::Instance()->GetXID(window_id);
    g_autoptr(FlValue) result = fl_value_new_int(xid);
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(result));
  } else {
    response = FL_METHOD_RESPONSE(fl_method_not_implemented_response_new());
  }

  fl_method_call_respond(method_call, response, nullptr);
}

static void desktop_multi_window_plugin_dispose(GObject *object) {
  G_OBJECT_CLASS(desktop_multi_window_plugin_parent_class)->dispose(object);
}

static void desktop_multi_window_plugin_class_init(DesktopMultiWindowPluginClass *klass) {
  G_OBJECT_CLASS(klass)->dispose = desktop_multi_window_plugin_dispose;
}

static void desktop_multi_window_plugin_init(DesktopMultiWindowPlugin *self) {}

static gboolean handle_in_main_loop(gpointer data) {
  auto* call = FL_METHOD_CALL(data);
  desktop_multi_window_plugin_handle_method_call(
      DESKTOP_MULTI_WINDOW_PLUGIN(g_object_get_data(G_OBJECT(call), "plugin")), call);
  return G_SOURCE_REMOVE;
}

// Flutter also calls this in the middle of drawing: while it waits for a picture of the right size, it does what else is due
// (fl_compositor_opengl_render in 3.47.9). A window that is hidden or made just then takes the GL context away from it, and the
// program aborts. So every call waits for its turn in the main loop, which does not run meanwhile. Their order stays.
static void method_call_cb(FlMethodChannel *channel, FlMethodCall *method_call,
                           gpointer user_data) {
  g_object_set_data_full(G_OBJECT(method_call), "plugin", g_object_ref(user_data), g_object_unref);
  g_idle_add_full(G_PRIORITY_DEFAULT, handle_in_main_loop, g_object_ref(method_call), g_object_unref);
}

void desktop_multi_window_plugin_register_with_registrar_internal(
    FlPluginRegistrar *registrar, int64_t window_id) {
  DesktopMultiWindowPlugin *plugin = DESKTOP_MULTI_WINDOW_PLUGIN(
      g_object_new(desktop_multi_window_plugin_get_type(), nullptr));
  plugin->window_id = window_id;

  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  g_autoptr(FlMethodChannel) channel =
      fl_method_channel_new(fl_plugin_registrar_get_messenger(registrar),
                            "mixin.one/flutter_multi_window",
                            FL_METHOD_CODEC(codec));
  fl_method_channel_set_method_call_handler(channel, method_call_cb,
                                            g_object_ref(plugin),
                                            g_object_unref);

  g_object_unref(plugin);
}

void desktop_multi_window_plugin_register_with_registrar(FlPluginRegistrar *registrar) {
  if (rustdesk_is_subwindow) {
    g_info("[rustdesk multi-window plugin] subwindow opened, skipping desktop_multi_window_plugin_register_with_registrar");
    return;
  }
  desktop_multi_window_plugin_register_with_registrar_internal(registrar, 0);
  auto view = fl_plugin_registrar_get_view(registrar);
  auto window = gtk_widget_get_toplevel(GTK_WIDGET(view));
  if (GTK_IS_WINDOW(window)) {
    auto window_channel = WindowChannel::RegisterWithRegistrar(registrar, 0);
    MultiWindowManager::Instance()->AttachMainWindow(window, std::move(window_channel));
  } else {
    g_critical("can not find GtkWindow instance for main window.");
  }
}
