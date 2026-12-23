// original cm window in Sciter version.

import 'dart:async';
import 'dart:math';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/common/widgets/audio_input.dart';
import 'package:flutter_hbb/consts.dart';
import 'package:flutter_hbb/desktop/widgets/tabbar_widget.dart';
import 'package:flutter_hbb/desktop/widgets/unasked_window.dart';
import 'package:flutter_hbb/main.dart';
import 'package:flutter_hbb/models/chat_model.dart';
import 'package:flutter_hbb/models/cm_file_model.dart';
import 'package:flutter_hbb/utils/platform_channel.dart';
import 'package:get/get.dart';
import 'package:percent_indicator/linear_percent_indicator.dart';
import 'package:provider/provider.dart';
import 'package:window_manager/window_manager.dart';
import 'package:flutter_svg/flutter_svg.dart';

import '../../common.dart';
import '../../common/widgets/chat_page.dart';
import '../../models/file_model.dart';
import '../../models/platform_model.dart';
import '../../models/server_model.dart';

class DesktopServerPage extends StatefulWidget {
  const DesktopServerPage({Key? key}) : super(key: key);

  @override
  State<DesktopServerPage> createState() => _DesktopServerPageState();
}

class _DesktopServerPageState extends State<DesktopServerPage>
    with WindowListener, AutomaticKeepAliveClientMixin {
  final tabController = gFFI.serverModel.tabController;

  _DesktopServerPageState() {
    gFFI.ffiModel.updateEventListener(gFFI.sessionId, "");
    Get.put<DesktopTabController>(tabController);
  }

  @override
  void initState() {
    windowManager.addListener(this);
    windowManager.addListener(unaskedWindow);
    super.initState();
  }

  @override
  void dispose() {
    windowManager.removeListener(this);
    windowManager.removeListener(unaskedWindow);
    super.dispose();
  }

  @override
  void onWindowClose() {
    super.onWindowClose();
    // The end of `_close` asks once more.
    if (_isClosing) return;
    _isClosing = true;
    _close().catchError((Object error) {
      debugPrint('CM close request failed: ${error.runtimeType}');
      if (mounted) showToast(translate('Failed'));
    }).whenComplete(() => _isClosing = false);
  }

  bool _isClosing = false;

  Future<void> _close() async {
    if (await _isDesktopEnding()) {
      // Nobody wants to disconnect: the desktop closes every window before it ends, and the viewer
      // goes on at the login screen or after the restart.
      await hideCmWindow();
      while (await _isDesktopEnding()) {
        await Future.delayed(const Duration(seconds: 2));
      }
      // Somebody has cancelled it.
      if (gFFI.serverModel.clients.isNotEmpty) await showCmWindow();
      return;
    }
    await gFFI.serverModel.closeAll();
    await gFFI.close();
    if (isMacOS) {
      RdPlatformChannel.instance.terminate();
    } else {
      await windowManager.setPreventClose(false);
      await windowManager.close();
    }
  }

  Future<bool> _isDesktopEnding() async =>
      isLinux && await bind.mainGetCommon(key: 'desktop-ending') == 'true';

  @override
  Widget build(BuildContext context) {
    super.build(context);
    return unaskedWindow.around(MultiProvider(
      providers: [
        ChangeNotifierProvider.value(value: gFFI.serverModel),
        ChangeNotifierProvider.value(value: gFFI.chatModel),
      ],
      child: Consumer<ServerModel>(
        builder: (context, serverModel, child) {
          final body = Scaffold(
            backgroundColor: Theme.of(context).colorScheme.background,
            body: Column(children: [
              Expanded(child: ConnectionManager()),
              unaskedWindow.line(onTap: gFFI.chatModel.requestChatInputFocus),
            ]),
          );
          return isLinux
              ? buildVirtualWindowFrame(context, body)
              : workaroundWindowBorder(
                  context,
                  Container(
                    decoration: BoxDecoration(
                        border:
                            Border.all(color: MyTheme.color(context).border!)),
                    child: body,
                  ));
        },
      ),
    ));
  }

  @override
  bool get wantKeepAlive => true;
}

class ConnectionManager extends StatefulWidget {
  @override
  State<StatefulWidget> createState() => ConnectionManagerState();
}

class ConnectionManagerState extends State<ConnectionManager> {
  ConnectionManagerState() {
    gFFI.serverModel.tabController.onSelected = (client_id_str) {
      final client_id = int.tryParse(client_id_str);
      if (client_id != null) {
        final client =
            gFFI.serverModel.clients.firstWhereOrNull((e) => e.id == client_id);
        if (client != null) {
          gFFI.chatModel.changeCurrentKey(MessageKey(client.peerId, client.id));
          if (client.unreadChatMessageCount.value > 0) {
            WidgetsBinding.instance.addPostFrameCallback((_) {
              client.unreadChatMessageCount.value = 0;
              // A call can change to this tab too, while the owner types.
              gFFI.chatModel.showChatPage(MessageKey(client.peerId, client.id),
                  takeFocus: false);
            });
          }
          windowManager.setTitle(getWindowNameWithId(client.peerId));
          gFFI.cmFileModel.updateCurrentClient(client);
        }
      }
    };
    gFFI.chatModel.isConnManager = true;
  }

  @override
  void initState() {
    unawaited(gFFI.serverModel.updateClientState());
    super.initState();
  }

  @override
  Widget build(BuildContext context) {
    final serverModel = Provider.of<ServerModel>(context);
    return serverModel.clients.isEmpty
        ? Column(
            children: [
              buildTitleBar(),
              Expanded(
                child: Center(
                  child: Text(translate("Waiting")),
                ),
              ),
            ],
          )
        : DesktopTab(
            showTitle: false,
            showMaximize: false,
            showMinimize: true,
            showClose: true,
            onWindowCloseButton: handleWindowCloseButton,
            controller: serverModel.tabController,
            selectedBorderColor: MyTheme.accent,
            maxLabelWidth: 100,
            tail: null, //buildScrollJumper(),
            tabBuilder: (key, icon, label, themeConf) {
              final client = serverModel.clients
                  .firstWhereOrNull((client) => client.id.toString() == key);
              return Row(
                mainAxisAlignment: MainAxisAlignment.center,
                children: [
                  Tooltip(
                      message: key,
                      waitDuration: Duration(seconds: 1),
                      child: label),
                  unreadMessageCountBuilder(client?.unreadChatMessageCount)
                      .marginOnly(left: 4),
                ],
              );
            },
            pageViewBuilder: (pageView) => LayoutBuilder(
              builder: (context, constrains) {
                var borderWidth = 0.0;
                if (constrains.maxWidth >
                    kConnectionManagerWindowSizeClosedChat.width) {
                  borderWidth = kConnectionManagerWindowSizeOpenChat.width -
                      constrains.maxWidth;
                } else {
                  borderWidth = kConnectionManagerWindowSizeClosedChat.width -
                      constrains.maxWidth;
                }
                if (borderWidth < 0 || borderWidth > 50) {
                  borderWidth = 0;
                }
                final realClosedWidth =
                    kConnectionManagerWindowSizeClosedChat.width -
                        borderWidth;
                final realChatPageWidth =
                    constrains.maxWidth - realClosedWidth;
                return Container(
                  color: Theme.of(context).scaffoldBackgroundColor,
                  child: Consumer<ChatModel>(builder: (_, model, child) {
                    final sidePage = constrains.maxWidth >
                            kConnectionManagerWindowSizeClosedChat.width
                        ? buildSidePage()
                        : null;
                    return Row(children: [
                      if (sidePage != null)
                        SizedBox(width: realChatPageWidth, child: sidePage),
                      SizedBox(
                          key: const ValueKey('page'),
                          width: sidePage == null
                              ? constrains.maxWidth
                              : realClosedWidth,
                          child: pageView),
                    ]);
                  }),
                );
              },
            ),
          );
  }

  /// A terminal or a tunnel has none: the viewer has no chat there, and nobody would read what the owner writes.
  Widget? buildSidePage() {
    final selected = gFFI.serverModel.tabController.state.value.selected;
    if (selected < 0 || selected >= gFFI.serverModel.clients.length) {
      return null;
    }
    switch (gFFI.serverModel.clients[selected].type_()) {
      case ClientType.file:
        return _FileTransferLogPage();
      case ClientType.remote:
      case ClientType.camera:
        return ChatPage(type: ChatPageType.desktopCM);
      case ClientType.terminal:
      case ClientType.portForward:
        return null;
    }
  }

  Widget buildTitleBar() {
    return SizedBox(
      height: kDesktopRemoteTabBarHeight,
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.center,
        children: [
          const _AppIcon(),
          Expanded(
            child: GestureDetector(
              onPanStart: (d) {
                windowManager.startDragging();
              },
              child: Container(
                color: Theme.of(context).colorScheme.background,
              ),
            ),
          ),
          const SizedBox(
            width: 4.0,
          ),
          const _CloseButton()
        ],
      ),
    );
  }

  Widget buildScrollJumper() {
    final offstage = gFFI.serverModel.clients.length < 2;
    final sc = gFFI.serverModel.tabController.state.value.scrollController;
    return Offstage(
        offstage: offstage,
        child: Row(
          children: [
            ActionIcon(
                icon: Icons.arrow_left, iconSize: 22, onTap: sc.backward),
            ActionIcon(
                icon: Icons.arrow_right, iconSize: 22, onTap: sc.forward),
          ],
        ));
  }

  Future<bool> handleWindowCloseButton() async {
    var tabController = gFFI.serverModel.tabController;
    final connLength = tabController.length;
    if (connLength <= 1) {
      windowManager.close();
      return true;
    } else {
      final bool res;
      if (!option2bool(kOptionEnableConfirmClosingTabs,
          bind.mainGetLocalOption(key: kOptionEnableConfirmClosingTabs))) {
        res = true;
      } else {
        res = await closeConfirmDialog();
      }
      if (res) {
        windowManager.close();
      }
      return res;
    }
  }
}

Widget buildConnectionCard(Client client) {
  return Consumer<ServerModel>(
    builder: (context, value, child) => Column(
      mainAxisAlignment: MainAxisAlignment.start,
      crossAxisAlignment: CrossAxisAlignment.start,
      key: ValueKey(client.id),
      children: [
        CmHeader(client: client),
        client.type_() == ClientType.file ||
                client.type_() == ClientType.portForward ||
                client.type_() == ClientType.terminal ||
                client.disconnected
            ? Offstage()
            : _PrivilegeBoard(client: client),
        Expanded(
          child: Align(
            alignment: Alignment.bottomCenter,
            child: CmControlPanel(client: client),
          ),
        )
      ],
    ).paddingSymmetric(vertical: 4.0, horizontal: 8.0),
  );
}

class _AppIcon extends StatelessWidget {
  const _AppIcon({Key? key}) : super(key: key);

  @override
  Widget build(BuildContext context) {
    return Container(
      margin: EdgeInsets.symmetric(horizontal: 4.0),
      child: loadIcon(30),
    );
  }
}

class _CloseButton extends StatelessWidget {
  const _CloseButton({Key? key}) : super(key: key);

  @override
  Widget build(BuildContext context) {
    return IconButton(
      onPressed: () {
        windowManager.close();
      },
      icon: const Icon(
        IconFont.close,
        size: 18,
      ),
      splashColor: Colors.transparent,
      hoverColor: Colors.transparent,
    );
  }
}

class CmHeader extends StatelessWidget {
  final Client client;

  const CmHeader({Key? key, required this.client}) : super(key: key);

  @override
  Widget build(BuildContext context) {
    return Container(
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(10.0),
        gradient: LinearGradient(
          begin: Alignment.topRight,
          end: Alignment.bottomLeft,
          colors: [
            Color(0xff00bfe1),
            Color(0xff0071ff),
          ],
        ),
      ),
      margin: EdgeInsets.symmetric(horizontal: 5.0, vertical: 10.0),
      padding: EdgeInsets.only(
        top: 10.0,
        bottom: 10.0,
        left: 10.0,
        right: 5.0,
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          _buildInitialAvatar().marginOnly(right: 10.0),
          Expanded(
            child: Column(
              mainAxisAlignment: MainAxisAlignment.start,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                FittedBox(
                    child: Text(
                  client.name,
                  style: TextStyle(
                    color: Colors.white,
                    fontWeight: FontWeight.bold,
                    fontSize: 20,
                    overflow: TextOverflow.ellipsis,
                  ),
                  maxLines: 1,
                )),
                FittedBox(
                  child: Text(
                    "(${client.peerId})",
                    style: TextStyle(color: Colors.white, fontSize: 14),
                  ),
                ),
                if (client.type_() == ClientType.terminal)
                  FittedBox(
                    child: Text(
                      translate("Terminal"),
                      style: TextStyle(color: Colors.white70, fontSize: 12),
                    ),
                  ),
                if (client.type_() == ClientType.file)
                  FittedBox(
                    child: Text(
                      translate("Transfer file"),
                      style: TextStyle(color: Colors.white70, fontSize: 12),
                    ),
                  ),
                if (client.type_() == ClientType.camera)
                  FittedBox(
                    child: Text(
                      translate("View camera"),
                      style: TextStyle(color: Colors.white70, fontSize: 12),
                    ),
                  ),
                if (client.portForward.isNotEmpty)
                  FittedBox(
                    child: Text(
                      "${translate('TCP tunneling')}: ${client.portForward}",
                      style: TextStyle(color: Colors.white70, fontSize: 12),
                    ),
                  ),
                SizedBox(height: 10.0),
                FittedBox(
                    child: Row(
                  children: [
                    Text(
                      client.authorized
                          ? client.disconnected
                              ? translate("Disconnected")
                              : translate("Connected")
                          : "${translate("Request access to your device")}...",
                      style: TextStyle(color: Colors.white),
                    ).marginOnly(right: 8.0),
                    if (client.authorized)
                      Obx(() {
                        final elapsed = client.elapsedSeconds.value;
                        return Text(
                          elapsed == null
                              ? '--:--:--'
                              : formatDurationToTime(Duration(seconds: elapsed)),
                          style: TextStyle(color: Colors.white),
                        );
                      })
                  ],
                ))
              ],
            ),
          ),
          Offstage(
            offstage: !client.authorized ||
                (client.type_() != ClientType.remote &&
                    client.type_() != ClientType.file &&
                    client.type_() != ClientType.camera),
            child: IconButton(
              onPressed: () {
                if (client.type_() == ClientType.file) {
                  gFFI.chatModel.toggleCMFilePage();
                } else {
                  gFFI.chatModel
                      .toggleCMChatPage(MessageKey(client.peerId, client.id));
                }
              },
              icon: SvgPicture.asset(client.type_() == ClientType.file
                  ? 'assets/file_transfer.svg'
                  : 'assets/chat2.svg'),
              splashRadius: kDesktopIconButtonSplashRadius,
            ),
          )
        ],
      ),
    );
  }

  Widget _buildInitialAvatar() {
    return Container(
      width: 70,
      height: 70,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: str2color(client.name),
        borderRadius: BorderRadius.circular(15.0),
      ),
      child: Text(
        client.name.isNotEmpty ? client.name[0] : '?',
        style: TextStyle(
          fontWeight: FontWeight.bold,
          color: Colors.white,
          fontSize: 55,
        ),
      ),
    );
  }
}

class _PrivilegeBoard extends StatefulWidget {
  final Client client;

  const _PrivilegeBoard({Key? key, required this.client}) : super(key: key);

  @override
  State<StatefulWidget> createState() => _PrivilegeBoardState();
}

class _PrivilegeBoardState extends State<_PrivilegeBoard> {
  late final client = widget.client;
  // R-S16(d)(ii)/R-S19: the CM permission chips are READ-ONLY status indicators. Connect-time
  // capabilities are pinned + derived from AuthConnType and immutable mid-session (the runtime
  // SwitchPermission widener is excised), so the chips only DISPLAY the granted state — a tap
  // would have been a silent no-op (the icon flips but the peer keeps the capability), so there is
  // no tap actuator at all.
  Widget buildPermissionIcon(bool enabled, IconData iconData, String tooltipText) {
    return Tooltip(
      message: "$tooltipText: ${enabled ? "ON" : "OFF"}",
      waitDuration: Duration.zero,
      child: Container(
        decoration: BoxDecoration(
          color: enabled ? MyTheme.accent.withOpacity(0.6) : Colors.grey[700],
          borderRadius: BorderRadius.circular(10.0),
        ),
        padding: EdgeInsets.all(8.0),
        child: Column(
          mainAxisAlignment: MainAxisAlignment.spaceAround,
          children: [
            Expanded(
              child: Icon(
                iconData,
                color: Colors.white,
              ),
            ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final crossAxisCount = 4;
    final spacing = 10.0;
    return Container(
      width: double.infinity,
      height: 160.0,
      margin: EdgeInsets.all(5.0),
      padding: EdgeInsets.all(5.0),
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(10.0),
        color: Theme.of(context).colorScheme.background,
        boxShadow: [
          BoxShadow(
            color: Colors.black.withOpacity(0.2),
            spreadRadius: 1,
            blurRadius: 1,
            offset: Offset(0, 1.5),
          ),
        ],
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.center,
        children: [
          Text(
            translate("Permissions"),
            style: TextStyle(fontSize: 16, fontWeight: FontWeight.bold),
            textAlign: TextAlign.center,
          ).marginOnly(left: 4.0, bottom: 8.0),
          Expanded(
            child: GridView.count(
              crossAxisCount: crossAxisCount,
              padding: EdgeInsets.symmetric(horizontal: spacing),
              mainAxisSpacing: spacing,
              crossAxisSpacing: spacing,
              children: client.type_() == ClientType.camera
                  ? [
                      buildPermissionIcon(client.audio, Icons.volume_up_rounded,
                          translate('Enable audio')),
                      // R-G7 (§19): the camera-view 'recording' chip is removed — recording is an
                      // N-pinned capability (see the non-camera branch below); only the audio
                      // content-capability chip remains here.
                    ]
                  : [
                      buildPermissionIcon(client.keyboard, Icons.keyboard,
                          translate('Enable keyboard/mouse')),
                      buildPermissionIcon(client.clipboard,
                          Icons.assignment_rounded, translate('Enable clipboard')),
                      buildPermissionIcon(client.audio, Icons.volume_up_rounded,
                          translate('Enable audio')),
                      buildPermissionIcon(client.file, Icons.upload_file_rounded,
                          translate('Enable file copy and paste')),
                      // R-G7 / R-S16(d)(ii) (§19): the per-connection permission chips for the
                      // N-PINNED capabilities (restart / recording / block-input / privacy-mode —
                      // also terminal, which never had chips here) are REMOVED. Those
                      // capabilities are pinned-off and the runtime SwitchPermission widener is
                      // excised, so a chip could neither show a real state nor widen one — it would
                      // imply a control that cannot act. Only the content-capability chips
                      // (keyboard / clipboard / audio / file) survive, rendered read-only.
                    ],
            ),
          ),
        ],
      ),
    );
  }
}

const double buttonBottomMargin = 8;

class _CmAudioInputButton extends StatefulWidget {
  final Client client;

  const _CmAudioInputButton({Key? key, required this.client}) : super(key: key);

  @override
  State<_CmAudioInputButton> createState() => _CmAudioInputButtonState();
}

class _CmAudioInputButtonState extends State<_CmAudioInputButton> {
  static final _selectionPending = ValueNotifier(false);

  Future<void> _selectDevice(Client client, CmVoiceCallOwner voiceOwner) async {
    bool isCurrent() =>
        mounted &&
        identical(widget.client, client) &&
        voiceOwner.id > 0 &&
        voiceOwner.registryGeneration > 0 &&
        voiceOwner.callId > 0 &&
        client.id == voiceOwner.id &&
        client.registryGeneration == voiceOwner.registryGeneration &&
        client.voiceCallId == voiceOwner.callId &&
        Provider.of<ServerModel>(context, listen: false)
            .clients.any((current) => identical(current, client)) &&
        !client.disconnected &&
        !client.incomingVoiceCall &&
        client.inVoiceCall;
    if (_selectionPending.value || !isCurrent()) return;
    _selectionPending.value = true;
    try {
      final devicesInfo = await AudioInput.getDevicesInfo(true, true);
      if (!isCurrent()) return;
      final devices = devicesInfo.devices;
      if (devices.isEmpty) {
        msgBox(
          gFFI.sessionId,
          'custom-nocancel-info',
          'Prompt',
          'no_audio_input_device_tip',
          '',
          gFFI.dialogManager,
        );
        return;
      }

      final button = context.findRenderObject()! as RenderBox;
      final overlay =
          Navigator.of(context).overlay!.context.findRenderObject()! as RenderBox;
      final device = await showMenu<String>(
        context: context,
        position: RelativeRect.fromRect(
          Rect.fromPoints(
            button.localToGlobal(Offset.zero, ancestor: overlay),
            button.localToGlobal(button.size.bottomRight(Offset.zero),
                ancestor: overlay),
          ),
          Offset.zero & overlay.size,
        ),
        items: devices.entries
            .map((d) => PopupMenuItem<String>(
                  value: d.key,
                  height: 18,
                  padding: EdgeInsets.zero,
                  child: Builder(
                    builder: (menuContext) => IgnorePointer(
                      child: RadioMenuButton(
                        value: d.key,
                        groupValue: devicesInfo.current,
                        onChanged: (value) {
                          if (value != null) Navigator.of(menuContext).pop(value);
                        },
                        child: Container(
                          constraints: BoxConstraints(
                              maxWidth:
                                  kConnectionManagerWindowSizeClosedChat.width - 80),
                          child: Text(
                            d.value,
                            overflow: TextOverflow.ellipsis,
                            maxLines: 1,
                          ),
                        ),
                      ),
                    ),
                  ),
                ))
            .toList(),
      );
      if (device == null || !isCurrent()) return;
      await AudioInput.setDevice(device, true, true);
    } catch (error) {
      debugPrint('Failed to select CM audio input: $error');
      if (isCurrent()) showToast(translate('Failed'));
    } finally {
      _selectionPending.value = false;
    }
  }

  @override
  Widget build(BuildContext context) {
    final client = widget.client;
    final voiceOwner = CmVoiceCallOwner(client);
    return ValueListenableBuilder<bool>(
      valueListenable: _selectionPending,
      builder: (context, pending, child) => Opacity(
        opacity: pending ? 0.6 : 1,
        child: AbsorbPointer(
          absorbing: pending,
          child: CmControlPanel.buildButton(context,
              color: MyTheme.accent,
              onClick: () => _selectDevice(client, voiceOwner),
              icon: Icon(Icons.call_rounded, color: Colors.white, size: 14),
              text: 'Audio input',
              textColor: Colors.white),
        ),
      ),
    );
  }
}

class CmControlPanel extends StatelessWidget {
  final Client client;

  const CmControlPanel({Key? key, required this.client}) : super(key: key);

  @override
  Widget build(BuildContext context) {
    // R-A2/R-G7: approve-mode is pinned "password", so every client arrives already authorized —
    // there is no unauthorized / click-to-accept panel.
    return client.disconnected
        ? buildDisconnected(context)
        : buildAuthorized(context);
  }

  buildAuthorized(BuildContext context) {
    final voiceOwner = CmVoiceCallOwner(client);
    return Column(
      mainAxisAlignment: MainAxisAlignment.end,
      children: [
        Offstage(
          offstage: !client.inVoiceCall,
          child: Row(
            children: [
              Expanded(
                child: _CmAudioInputButton(client: client),
              ),
              Expanded(
                child: buildButton(
                  context,
                  color: Colors.red,
                  onClick: () => closeVoiceCall(voiceOwner),
                  icon: Icon(
                    Icons.call_end_rounded,
                    color: Colors.white,
                    size: 14,
                  ),
                  text: "Stop voice call",
                  textColor: Colors.white,
                ),
              )
            ],
          ),
        ),
        Offstage(
          offstage: !client.incomingVoiceCall,
          child: Row(
            children: [
              Expanded(
                child: buildButton(context,
                    color: MyTheme.accent,
                    onClick: () => handleVoiceCall(voiceOwner, true),
                    icon: Icon(
                      Icons.call_rounded,
                      color: Colors.white,
                      size: 14,
                    ),
                    text: "Accept",
                    textColor: Colors.white),
              ),
              Expanded(
                child: buildButton(
                  context,
                  color: Colors.red,
                  onClick: () => handleVoiceCall(voiceOwner, false),
                  icon: Icon(
                    Icons.phone_disabled_rounded,
                    color: Colors.white,
                    size: 14,
                  ),
                  text: "Dismiss",
                  textColor: Colors.white,
                ),
              )
            ],
          ),
        ),
        if (client.onlyShown)
          Text(
            translate(
                'The other computer asked for administrator rights. Only it can end this session.'),
            textAlign: TextAlign.center,
          ).marginSymmetric(horizontal: 8)
        else
          Row(
            children: [
              Expanded(
                child: buildButton(context,
                    color: Colors.redAccent,
                    onClick: handleDisconnect,
                    text: 'Disconnect',
                    icon: Icon(
                      Icons.link_off_rounded,
                      color: Colors.white,
                      size: 14,
                    ),
                    textColor: Colors.white),
              ),
            ],
          )
      ],
    ).marginOnly(bottom: buttonBottomMargin);
  }

  buildDisconnected(BuildContext context) {
    return Row(
      mainAxisAlignment: MainAxisAlignment.center,
      children: [
        Expanded(
            child: buildButton(context,
                color: MyTheme.accent,
                onClick: handleClose,
                text: 'Close',
                textColor: Colors.white)),
      ],
    ).marginOnly(bottom: buttonBottomMargin);
  }

  static Widget buildButton(BuildContext context,
      {required Color? color,
      required GestureTapCallback onClick,
      Widget? icon,
      BoxBorder? border,
      required String text,
      required Color? textColor,
      String? tooltip}) {
    Widget textWidget;
    if (icon != null) {
      textWidget = Text(
        translate(text),
        style: TextStyle(color: textColor),
        textAlign: TextAlign.center,
      );
    } else {
      textWidget = Expanded(
        child: Text(
          translate(text),
          style: TextStyle(color: textColor),
          textAlign: TextAlign.center,
        ),
      );
    }
    final borderRadius = BorderRadius.circular(10.0);
    final btn = Container(
      height: 28,
      decoration: BoxDecoration(
          color: color, borderRadius: borderRadius, border: border),
      child: InkWell(
        borderRadius: borderRadius,
        onTap: onClick,
        child: Row(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            Offstage(offstage: icon == null, child: icon).marginOnly(right: 5),
            textWidget,
          ],
        ),
      ),
    );
    return (tooltip != null
            ? Tooltip(
                message: translate(tooltip),
                child: btn,
              )
            : btn)
        .marginAll(4);
  }

  Future<void> handleDisconnect() async {
    try {
      if (!await bind.cmCloseConnection(
          connId: client.id, registryGeneration: client.registryGeneration)) {
        showToast(translate('Failed'));
      }
    } catch (error) {
      debugPrint('CM disconnect request failed: ${error.runtimeType}');
      showToast(translate('Failed'));
    }
  }

  // R-G7 (§19): handleAccept (the manual click-to-accept sender) is removed with the Accept
  // button — approve-mode is pinned 'password', so acceptance is automatic.

  Future<void> handleClose() async {
    try {
      final removed = await bind.cmRemoveDisconnectedConnection(
          connId: client.id, registryGeneration: client.registryGeneration);
      if (!removed) {
        showToast(translate('Failed'));
        return;
      }
      if (await bind.cmGetClientsLength() == 0) {
        await windowManager.close();
      }
    } catch (error) {
      debugPrint('CM history dismissal failed: ${error.runtimeType}');
      showToast(translate('Failed'));
    }
  }

  Future<void> handleVoiceCall(CmVoiceCallOwner owner, bool accept) async {
    try {
      if (!await bind.cmHandleIncomingVoiceCall(
          id: owner.id,
          registryGeneration: owner.registryGeneration,
          callId: owner.callId,
          accept: accept)) {
        showToast(translate('Failed'));
      }
    } catch (error) {
      debugPrint('CM voice response request failed: ${error.runtimeType}');
      showToast(translate('Failed'));
    }
  }

  Future<void> closeVoiceCall(CmVoiceCallOwner owner) async {
    try {
      if (!await bind.cmCloseVoiceCall(
          id: owner.id,
          registryGeneration: owner.registryGeneration,
          callId: owner.callId)) {
        showToast(translate('Failed'));
      }
    } catch (error) {
      debugPrint('CM voice close request failed: ${error.runtimeType}');
      showToast(translate('Failed'));
    }
  }
}

class _FileTransferLogPage extends StatefulWidget {
  _FileTransferLogPage({Key? key}) : super(key: key);

  @override
  State<_FileTransferLogPage> createState() => __FileTransferLogPageState();
}

class __FileTransferLogPageState extends State<_FileTransferLogPage> {
  @override
  Widget build(BuildContext context) {
    return statusList();
  }

  Widget generateCard(Widget child) {
    return Container(
      decoration: BoxDecoration(
        color: Theme.of(context).cardColor,
        borderRadius: BorderRadius.all(
          Radius.circular(15.0),
        ),
      ),
      child: child,
    );
  }

  iconLabel(CmFileLog item) {
    switch (item.action) {
      case CmFileAction.none:
        return Container();
      case CmFileAction.localToRemote:
      case CmFileAction.remoteToLocal:
        return Column(
          children: [
            Transform.rotate(
              angle: item.action == CmFileAction.remoteToLocal ? 0 : pi,
              child: SvgPicture.asset(
                "assets/arrow.svg",
                colorFilter: svgColor(Theme.of(context).tabBarTheme.labelColor),
              ),
            ),
            Text(item.action == CmFileAction.remoteToLocal
                ? translate('Send')
                : translate('Receive'))
          ],
        );
      case CmFileAction.remove:
        return Column(
          children: [
            Icon(
              Icons.delete,
              color: Theme.of(context).tabBarTheme.labelColor,
            ),
            Text(translate('Delete'))
          ],
        );
      case CmFileAction.createDir:
        return Column(
          children: [
            Icon(
              Icons.create_new_folder,
              color: Theme.of(context).tabBarTheme.labelColor,
            ),
            Text(translate('Create Folder'))
          ],
        );
      case CmFileAction.rename:
        return Column(
          children: [
            Icon(
              Icons.drive_file_move_outlined,
              color: Theme.of(context).tabBarTheme.labelColor,
            ),
            Text(translate('Rename'))
          ],
        );
    }
  }

  Widget statusList() {
    return PreferredSize(
      preferredSize: const Size(200, double.infinity),
      child: Container(
          padding: const EdgeInsets.all(12.0),
          child: Obx(
            () {
              final jobTable = gFFI.cmFileModel.currentJobTable;
              statusListView(List<CmFileLog> jobs) => ListView.builder(
                    controller: ScrollController(),
                    itemBuilder: (BuildContext context, int index) {
                      final item = jobs[index];
                      return Padding(
                        padding: const EdgeInsets.only(bottom: 5),
                        child: generateCard(
                          Column(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              Row(
                                crossAxisAlignment: CrossAxisAlignment.center,
                                children: [
                                  SizedBox(
                                    width: 50,
                                    child: iconLabel(item),
                                  ).paddingOnly(left: 15),
                                  const SizedBox(
                                    width: 16.0,
                                  ),
                                  Expanded(
                                    child: Column(
                                      mainAxisSize: MainAxisSize.min,
                                      crossAxisAlignment:
                                          CrossAxisAlignment.start,
                                      children: [
                                        Text(
                                          item.fileName,
                                        ).paddingSymmetric(vertical: 10),
                                        if (item.totalSize > 0)
                                          Text(
                                            '${translate("Total")} ${readableFileSize(item.totalSize.toDouble())}${item.listGoesOn ? '+' : ''}',
                                            style: TextStyle(
                                              fontSize: 12,
                                              color: MyTheme.darkGray,
                                            ),
                                          ),
                                        if (item.totalSize > 0)
                                          Offstage(
                                            offstage: item.state !=
                                                JobState.inProgress,
                                            child: Text(
                                              '${translate("Speed")} ${readableFileSize(item.speed)}/s',
                                              style: TextStyle(
                                                fontSize: 12,
                                                color: MyTheme.darkGray,
                                              ),
                                            ),
                                          ),
                                        Offstage(
                                          offstage: item.isTransfer()
                                              ? item.state ==
                                                  JobState.inProgress
                                              : item.state != JobState.error,
                                          child: Text(
                                            item.display(),
                                            style: TextStyle(
                                              fontSize: 12,
                                              color: MyTheme.darkGray,
                                            ),
                                          ),
                                        ),
                                        if (item.totalSize > 0 && !item.listGoesOn)
                                          Offstage(
                                            offstage: item.state !=
                                                JobState.inProgress,
                                            child: LinearPercentIndicator(
                                              padding:
                                                  EdgeInsets.only(right: 15),
                                              animateFromLastPercent: true,
                                              center: Text(
                                                '${(item.finishedSize / item.totalSize * 100).toStringAsFixed(0)}%',
                                              ),
                                              barRadius: Radius.circular(15),
                                              percent: item.finishedSize /
                                                  item.totalSize,
                                              progressColor: MyTheme.accent,
                                              backgroundColor:
                                                  Theme.of(context).hoverColor,
                                              lineHeight:
                                                  kDesktopFileTransferRowHeight,
                                            ).paddingSymmetric(vertical: 15),
                                          ),
                                      ],
                                    ),
                                  ),
                                  Row(
                                    mainAxisAlignment: MainAxisAlignment.end,
                                    children: [],
                                  ),
                                ],
                              ),
                            ],
                          ).paddingSymmetric(vertical: 10),
                        ),
                      );
                    },
                    itemCount: jobTable.length,
                  );

              return jobTable.isEmpty
                  ? generateCard(
                      Center(
                        child: Column(
                          mainAxisAlignment: MainAxisAlignment.center,
                          children: [
                            SvgPicture.asset(
                              "assets/transfer.svg",
                              colorFilter: svgColor(
                                  Theme.of(context).tabBarTheme.labelColor),
                              height: 40,
                            ).paddingOnly(bottom: 10),
                            Text(
                              translate("No transfers in progress"),
                              textAlign: TextAlign.center,
                              textScaler: TextScaler.linear(1.20),
                              style: TextStyle(
                                  color:
                                      Theme.of(context).tabBarTheme.labelColor),
                            ),
                          ],
                        ),
                      ),
                    )
                  : statusListView(jobTable);
            },
          )),
    );
  }
}
