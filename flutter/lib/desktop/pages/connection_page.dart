// main window right pane

import 'dart:async';
import 'dart:math';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/common/widgets/connection_page_title.dart';
import 'package:flutter_hbb/common/widgets/public_port_setting.dart';
import 'package:flutter_hbb/common/widgets/popup_menu_position.dart';
import 'package:flutter_hbb/consts.dart';
import 'package:flutter_hbb/desktop/widgets/menu_button.dart' as menu_button;
import 'package:flutter_hbb/desktop/widgets/popup_menu.dart';
import 'package:flutter_hbb/models/server_status_refresh_loop.dart';
import 'package:flutter_hbb/models/state_model.dart';
import 'package:get/get.dart';
import 'package:window_manager/window_manager.dart';
import 'package:flutter_hbb/models/peer_model.dart';

import '../../common.dart';
import '../../common/formatter/direct_address.dart';
import '../../common/widgets/peer_tab_page.dart';
import '../../common/widgets/autocomplete.dart';
import '../../models/platform_model.dart';
import '../../desktop/widgets/material_mod_popup_menu.dart' as mod_menu;

class DirectListenerStatusWidget extends StatefulWidget {
  const DirectListenerStatusWidget({Key? key, this.onSvcStatusChanged})
      : super(key: key);

  final VoidCallback? onSvcStatusChanged;

  @override
  State<DirectListenerStatusWidget> createState() =>
      _DirectListenerStatusWidgetState();
}

class _DirectListenerStatusWidgetState
    extends State<DirectListenerStatusWidget> {
  // The desktop GUI and controlled `--server` are separate processes. Read listener state over
  // main IPC; only an unreachable listener needs the password fact to select its explanation.
  // Keep this asynchronous because the cross-process read can wait for the IPC timeout.
  // Unknown until the service has answered.
  String? _status;
  bool _isReachable = false;
  // A failed IPC round trip can approach the interval. The loop never overlaps status reads.
  late final _updates = ServerStatusRefreshLoop(
    interval: const Duration(seconds: 1),
    isNeeded: () => canBeSeen,
    refresh: _refreshStatus,
    onError: (error, stackTrace) =>
        debugPrint('The state of the service cannot be read: $error'),
  );
  late final AppLifecycleListener _visibility;

  double get em => 14.0;
  double? get height => bind.isIncomingOnly() ? null : em * 3;

  @override
  void initState() {
    super.initState();
    _updates.start();
    _visibility = wakeWhenVisible(_updates);
  }

  @override
  void dispose() {
    _visibility.dispose();
    unawaited(_updates.close());
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final isIncomingOnly = bind.isIncomingOnly();

    basicWidget() => Row(
          crossAxisAlignment: CrossAxisAlignment.center,
          children: [
            Container(
              height: 8,
              width: 8,
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(4),
                // Green means the direct TCP listener is actually bound, not merely configured.
                color: _status == null
                    ? Colors.grey
                    : _isReachable
                        ? Color.fromARGB(255, 50, 190, 166)
                        : kColorWarn,
              ),
            ).marginSymmetric(horizontal: em),
            Flexible(
              child: Container(
                width: isIncomingOnly ? 226 : null,
                child: _buildReachabilityMessage(),
              ),
            ),
          ],
        );

    return Container(
      height: height,
      child: basicWidget(),
    ).paddingOnly(right: isIncomingOnly ? 8 : 0);
  }

  _buildReachabilityMessage() {
    widget.onSvcStatusChanged?.call();
    // Desktop capture has no separate per-session mobile capture-consent state, so this row reports
    // only direct-listener reachability and, when unavailable, the provisioning/running reason.
    return Text(
      _status ?? '',
      style: TextStyle(fontSize: em),
    );
  }

  /// What to say about the ports that are open, or about the one that another program has.
  Future<String> _statusOfPort(bool isReachable) async {
    final port = PublicPort.decode(await bind.mainGetCommon(key: 'public-port'));
    String about(String text, int? number) =>
        aboutPort(translate, text, number);
    if (!isReachable) {
      return about(
          'Not reachable — another program uses port {}', port?.chosen);
    }
    if (port == null) return translate('Reachable');
    final chosen = about('Reachable on port {}', port.chosen);
    final former = port.former;
    if (former == null) return chosen;
    return port.isOpen
        ? '$chosen. ${port.explain(translate)}'
        : '${about('Reachable on port {}', former)}. ${about('Port {} does not open.', port.chosen)}';
  }

  Future<void> _refreshStatus() async {
    if (!mounted) return;
    // Without an answer it is the service that is missing, not the password.
    var status = translate('Not reachable — the service is not running');
    var isReachable = false;
    try {
      final listener =
          await bind.mainGetCommon(key: 'direct-listener-bound');
      if (!mounted) return;
      final isFormerPassword = listener == 'former-password';
      if (listener == 'true' || listener == 'port-in-use' || isFormerPassword) {
        isReachable = listener != 'port-in-use';
        status = await _statusOfPort(isReachable);
        if (isFormerPassword) {
          status +=
              '. ${translate('Only this desktop, with the password of the old version. Set a different one for the whole computer.')}';
        }
      } else {
        // The reason takes another question. Until then, nobody is reachable here.
        if (_isReachable) {
          setState(() {
            _status = null;
            _isReachable = false;
          });
        }
        if (await bind.mainGetCommon(key: 'permanent-password-set') == 'false') {
          status = translate(
              'Not reachable — set a permanent password to open the port');
        }
      }
      final failedUpdate = await bind.mainGetCommon(key: 'failed-update');
      if (failedUpdate.isNotEmpty) {
        status +=
            '. ${aboutPort(translate, 'The update to {} did not work, so the version before it is back.', failedUpdate)}';
      }
    } catch (error) {
      debugPrint('The state of the service cannot be read: $error');
    }
    if (mounted && (status != _status || isReachable != _isReachable)) {
      setState(() {
        _status = status;
        _isReachable = isReachable;
      });
    }
  }
}

/// Connection page for connecting to a remote peer.
class ConnectionPage extends StatefulWidget {
  const ConnectionPage({Key? key}) : super(key: key);

  @override
  State<ConnectionPage> createState() => _ConnectionPageState();
}

/// State for the connection page.
class _ConnectionPageState extends State<ConnectionPage>
    with SingleTickerProviderStateMixin, WindowListener {
  /// Controller for the direct-address input bar.
  final _addressController = DirectAddressTextEditingController();

  final RxBool _addressInputFocused = false.obs;
  final FocusNode _addressFocusNode = FocusNode();

  String selectedConnectionType = 'Connect';

  bool isWindowMinimized = false;

  final AllPeersLoader _allPeersLoader = AllPeersLoader();

  // https://github.com/flutter/flutter/issues/157244
  Iterable<Peer> _autocompleteOpts = [];

  @override
  void initState() {
    super.initState();
    _allPeersLoader.init(setState);
    _addressFocusNode.addListener(onFocusChanged);
    WidgetsBinding.instance.addPostFrameCallback((_) async {
      if (!mounted) return;
      try {
        final restored = await _addressController
            .restoreInitialAddress(() => bind.mainGetLastRemoteId());
        if (restored && mounted) setState(() {});
      } catch (_) {
        if (mounted) showToast(translate('Failed'));
      }
    });
    Get.put<DirectAddressTextEditingController>(_addressController);
    windowManager.addListener(this);
  }

  @override
  void dispose() {
    _addressController.dispose();
    windowManager.removeListener(this);
    _allPeersLoader.clear();
    _addressFocusNode.removeListener(onFocusChanged);
    _addressFocusNode.dispose();
    if (Get.isRegistered<DirectAddressTextEditingController>()) {
      Get.delete<DirectAddressTextEditingController>();
    }
    super.dispose();
  }

  @override
  void onWindowEvent(String eventName) {
    super.onWindowEvent(eventName);
    if (eventName == 'minimize') {
      isWindowMinimized = true;
    } else if (eventName == 'maximize' || eventName == 'restore') {
      if (isWindowMinimized && isWindows) {
        // windows can't update when minimized.
        Get.forceAppUpdate();
      }
      isWindowMinimized = false;
    }
  }

  @override
  void onWindowEnterFullScreen() {
    // Remove edge border by setting the value to zero.
    stateGlobal.resizeEdgeSize.value = 0;
  }

  @override
  void onWindowLeaveFullScreen() {
    // Restore edge border to default edge size.
    stateGlobal.resizeEdgeSize.value = stateGlobal.isMaximized.isTrue
        ? kMaximizeEdgeSize
        : windowResizeEdgeSize;
  }

  @override
  void onWindowClose() {
    super.onWindowClose();
    bind.mainOnMainWindowClose();
  }

  void onFocusChanged() {
    _addressInputFocused.value = _addressFocusNode.hasFocus;
    if (_addressFocusNode.hasFocus) {
      if (_allPeersLoader.needLoad) {
        unawaited(_allPeersLoader.getAllPeers().catchError((Object _) {
          if (mounted) showToast(translate('Failed'));
        }));
      }

      final textLength = _addressController.text.length;
      // Select all to facilitate removing text, just following the behavior of address input of chrome.
      _addressController.selection =
          TextSelection(baseOffset: 0, extentOffset: textLength);
    }
  }

  @override
  Widget build(BuildContext context) {
    final isOutgoingOnly = bind.isOutgoingOnly();
    return Column(
      children: [
        Expanded(
            child: Column(
          children: [
            Row(
              children: [
                Flexible(child: _buildRemoteAddressTextField(context)),
              ],
            ).marginOnly(top: 22),
            SizedBox(height: 12),
            Divider().paddingOnly(right: 12),
            Expanded(child: PeerTabPage()),
          ],
        ).paddingOnly(left: 12.0)),
        if (!isOutgoingOnly) const Divider(height: 1),
        if (!isOutgoingOnly) DirectListenerStatusWidget()
      ],
    );
  }

  /// Callback for the connect button.
  /// Connects to the selected peer.
  void onConnect(
      {bool isFileTransfer = false,
      bool isViewCamera = false,
      bool isTerminal = false}) {
    final address = _addressController.address;
    connect(context, address,
        isFileTransfer: isFileTransfer,
        isViewCamera: isViewCamera,
        isTerminal: isTerminal);
  }

  /// UI for the remote direct-address TextField.
  /// Search for a peer.
  Widget _buildRemoteAddressTextField(BuildContext context) {
    var w = Container(
      width: 320 + 20 * 2,
      padding: const EdgeInsets.fromLTRB(20, 24, 20, 22),
      decoration: BoxDecoration(
          borderRadius: const BorderRadius.all(Radius.circular(13)),
          border: Border.all(color: Theme.of(context).colorScheme.background)),
      child: Ink(
        child: Column(
          children: [
            getConnectionPageTitle(context).marginOnly(bottom: 15),
            Row(
              children: [
                Expanded(
                    child: RawAutocomplete<Peer>(
                  optionsBuilder: (TextEditingValue textEditingValue) {
                    if (textEditingValue.text == '') {
                      _autocompleteOpts = const Iterable<Peer>.empty();
                    } else if (_allPeersLoader.peers.isEmpty &&
                        _allPeersLoader.isPeersLoading) {
                      Peer emptyPeer = Peer.fromJson({'id': ''});
                      _autocompleteOpts = [emptyPeer];
                    } else {
                      _autocompleteOpts =
                          _allPeersLoader.suggestionsFor(textEditingValue.text);
                    }
                    return _autocompleteOpts;
                  },
                  focusNode: _addressFocusNode,
                  textEditingController: _addressController,
                  displayStringForOption: (peer) => peer.id,
                  fieldViewBuilder: (
                    BuildContext context,
                    TextEditingController fieldTextEditingController,
                    FocusNode fieldFocusNode,
                    VoidCallback onFieldSubmitted,
                  ) {
                    return Obx(() => TextField(
                          autocorrect: false,
                          enableSuggestions: false,
                          keyboardType: TextInputType.visiblePassword,
                          focusNode: fieldFocusNode,
                          style: const TextStyle(
                            fontFamily: 'WorkSans',
                            fontSize: 22,
                            height: 1.4,
                          ),
                          maxLines: 1,
                          cursorColor:
                              Theme.of(context).textTheme.titleLarge?.color,
                          decoration: InputDecoration(
                              filled: false,
                              counterText: '',
                              hintText: _addressInputFocused.value
                                  ? null
                                  : translate('Direct address'),
                              contentPadding: const EdgeInsets.symmetric(
                                  horizontal: 15, vertical: 13)),
                          controller: fieldTextEditingController,
                          onSubmitted: (_) {
                            onConnect();
                          },
                        ));
                  },
                  onSelected: (_) => FocusScope.of(context).unfocus(),
                  optionsViewBuilder: (BuildContext context,
                      AutocompleteOnSelected<Peer> onSelected,
                      Iterable<Peer> options) {
                    options = _autocompleteOpts;
                    double maxHeight = options.length * 50;
                    if (options.length == 1) {
                      maxHeight = 52;
                    } else if (options.length == 3) {
                      maxHeight = 146;
                    } else if (options.length == 4) {
                      maxHeight = 193;
                    }
                    maxHeight = maxHeight.clamp(0, 200);

                    return Align(
                      alignment: Alignment.topLeft,
                      child: Container(
                          decoration: BoxDecoration(
                            boxShadow: [
                              BoxShadow(
                                color: Colors.black.withOpacity(0.3),
                                blurRadius: 5,
                                spreadRadius: 1,
                              ),
                            ],
                          ),
                          child: ClipRRect(
                              borderRadius: BorderRadius.circular(5),
                              child: Material(
                                elevation: 4,
                                child: ConstrainedBox(
                                  constraints: BoxConstraints(
                                    maxHeight: maxHeight,
                                    maxWidth: 319,
                                  ),
                                  child: _allPeersLoader.peers.isEmpty &&
                                          _allPeersLoader.isPeersLoading
                                      ? Container(
                                          height: 80,
                                          child: Center(
                                            child: CircularProgressIndicator(
                                              strokeWidth: 2,
                                            ),
                                          ))
                                      : Padding(
                                          padding:
                                              const EdgeInsets.only(top: 5),
                                          child: ListView(
                                            children: options
                                                .map((peer) =>
                                                    AutocompletePeerTile(
                                                        onSelect: () =>
                                                            onSelected(peer),
                                                        peer: peer))
                                                .toList(),
                                          ),
                                        ),
                                ),
                              ))),
                    );
                  },
                )),
              ],
            ),
            Padding(
              padding: const EdgeInsets.only(top: 13.0),
              child: Row(mainAxisAlignment: MainAxisAlignment.end, children: [
                SizedBox(
                  height: 28.0,
                  child: ElevatedButton(
                    onPressed: () {
                      onConnect();
                    },
                    child: Text(translate("Connect")),
                  ),
                ),
                const SizedBox(width: 8),
                ConnectionMenuButton(onConnect: onConnect),
              ]),
            ),
          ],
        ),
      ),
    );
    return Container(
        constraints: const BoxConstraints(maxWidth: 600), child: w);
  }
}

/// The arrow beside "Connect", with the other kinds of connection.
class ConnectionMenuButton extends StatefulWidget {
  const ConnectionMenuButton({super.key, required this.onConnect});

  final void Function({bool isFileTransfer, bool isViewCamera, bool isTerminal})
      onConnect;

  @override
  State<ConnectionMenuButton> createState() => _ConnectionMenuButtonState();
}

class _ConnectionMenuButtonState extends State<ConnectionMenuButton> {
  final _menuOpen = false.obs;

  @override
  Widget build(BuildContext context) {
    return Container(
      height: 28.0,
      width: 28.0,
      decoration: BoxDecoration(
        border: Border.all(color: Theme.of(context).dividerColor),
        borderRadius: BorderRadius.circular(8),
      ),
      child: Center(
        child: Builder(
          builder: (context) {
            return Obx(() => menu_button.MenuButton(
                  color: Colors.transparent,
                  hoverColor: Theme.of(context).hoverColor,
                  padding: EdgeInsets.zero,
                  tooltip: translate('More'),
                  child: Center(
                    child: _menuOpen.value
                        ? Transform.rotate(
                            angle: pi,
                            child: Icon(IconFont.more, size: 14),
                          )
                        : Icon(IconFont.more, size: 14),
                  ),
                  onPressed: () async {
                    final button =
                        context.findRenderObject() as RenderBox;
                    final offset = button.localToGlobal(Offset(
                      Directionality.of(context) == TextDirection.rtl
                          ? button.size.width
                          : 0,
                      button.size.height,
                    ));
                    _menuOpen.value = true;
                    await mod_menu
                        .showMenu(
                      context: context,
                      position: popupMenuPosition(context, offset),
                      items: [
                        (
                          'Transfer file',
                          () => widget.onConnect(isFileTransfer: true)
                        ),
                        (
                          'View camera',
                          () => widget.onConnect(isViewCamera: true)
                        ),
                        (
                          '${translate('Terminal')} (beta)',
                          () => widget.onConnect(isTerminal: true)
                        ),
                      ]
                          .map((e) => MenuEntryButton<String>(
                                childBuilder: (TextStyle? style) =>
                                    Text(
                                  translate(e.$1),
                                  style: style,
                                ),
                                proc: () => e.$2(),
                                padding: EdgeInsets.symmetric(
                                    horizontal:
                                        kDesktopMenuPadding.left),
                                dismissOnClicked: true,
                              ))
                          .map((e) => e.build(
                              context,
                              const MenuConfig(
                                  commonColor: CustomPopupMenuTheme
                                      .commonColor,
                                  height:
                                      CustomPopupMenuTheme.height,
                                  dividerHeight:
                                      CustomPopupMenuTheme
                                          .dividerHeight)))
                          .expand((i) => i)
                          .toList(),
                      elevation: 8,
                    )
                        .then((_) {
                      _menuOpen.value = false;
                    });
                  },
                ));
          },
        ),
      ),
    );
  }
}
