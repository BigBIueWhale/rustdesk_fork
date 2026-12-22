import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/desktop/pages/desktop_home_page.dart';
import 'package:flutter_hbb/mobile/widgets/dialog.dart';
import 'package:flutter_hbb/models/chat_model.dart';
import 'package:get/get.dart';
import 'package:provider/provider.dart';

import '../../common.dart';
import '../../common/widgets/dialog.dart';
import '../../consts.dart';
import '../../models/platform_model.dart';
import '../../models/server_model.dart';
import 'home_page.dart';

// R-D7a / R-S9 / R-G1: ServerModel samples the native bound-TcpListener state in its retained
// status refresh turn and notifies on changes. Service-lifecycle callbacks alone can precede a
// listener bind, so a build-time FFI read without a matching notifier can leave this card stale.
bool _permanentPasswordSet() =>
    bind.mainGetCommonSync(key: 'permanent-password-set') == 'true';

class ServerPage extends StatefulWidget implements PageShape {
  @override
  final title = translate("Share screen");

  @override
  final icon = const Icon(Icons.mobile_screen_share);

  @override
  final appBarActions = (!bind.isDisableSettings() &&
          bind.mainGetBuildinOption(key: kOptionHideSecuritySetting) != 'Y')
      ? [_DropDownAction()]
      : [];

  ServerPage({Key? key}) : super(key: key);

  @override
  State<StatefulWidget> createState() => _ServerPageState();
}

class _DropDownAction extends StatelessWidget {
  _DropDownAction();

  // should only have one action
  final actions = [
    PopupMenuButton<String>(
        tooltip: "",
        icon: const Icon(Icons.more_vert),
        itemBuilder: (context) {
          // R-G4/R-S9/R-X7: approve-mode (pinned "password"), verification-method (pinned
          // "use-permanent-password") and the one-time-password path (R-X7) are all dead — the
          // accept-mode / OTP / verification-method menu items are removed. Change-ID is removed
          // too (R-G4/R-SV5: the numeric ID is dead under the direct-IP model). Only "Set permanent
          // password" remains (the permanent password is the fork's sole credential).
          return [
            if (!isChangePermanentPasswordDisabled())
              PopupMenuItem(
                value: "setPermanentPassword",
                child: Text(translate("Set permanent password")),
              ),
          ];
        },
        onSelected: (value) async {
          if (value == "setPermanentPassword") {
            await setPasswordDialog();
            // The page gives the missing password as a reason, and asks for it only when it is built.
            gFFI.serverModel.permanentPasswordMayHaveChanged();
          }
        })
  ];

  @override
  Widget build(BuildContext context) {
    return actions[0];
  }
}

class _ServerPageState extends State<ServerPage> with WidgetsBindingObserver {
  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    gFFI.serverModel.checkAndroidPermission();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    // The person can grant or withdraw a permission in the system settings at any time.
    if (state == AppLifecycleState.resumed) {
      gFFI.serverModel.checkAndroidPermission();
    }
  }

  @override
  Widget build(BuildContext context) {
    checkService();
    return ChangeNotifierProvider.value(
        value: gFFI.serverModel,
        child: Consumer<ServerModel>(
            builder: (context, serverModel, child) => SingleChildScrollView(
                  controller: gFFI.serverModel.controller,
                  child: Center(
                    child: Column(
                      mainAxisAlignment: MainAxisAlignment.start,
                      children: [
                        // MainService may stay alive for listener ownership while
                        // MediaProjection is absent. This card describes capture,
                        // so only the observed capture state selects it.
                        serverModel.mediaOk
                            ? ServerInfo()
                            : ServiceNotRunningNotification(),
                        const ConnectionManager(),
                        const PermissionChecker(),
                        SizedBox.fromSize(size: const Size(0, 15.0)),
                      ],
                    ),
                  ),
                )));
  }
}

void checkService() {
  gFFI.invokeMethod("check_service");
}

class ServiceNotRunningNotification extends StatelessWidget {
  ServiceNotRunningNotification({Key? key}) : super(key: key);

  @override
  Widget build(BuildContext context) {
    final serverModel = Provider.of<ServerModel>(context);

    // BR-15 (§19): "service" mislabels the CAPTURE toggle as the listener. This card controls
    // SCREEN SHARING (MediaProjection capture), distinct from the direct listener. Report the REAL
    // state of the socket and the real cause while it is closed (R-D7a), not what should be true.
    final attention = serverModel.serviceNeedsAttention;
    final open = serverModel.portOpen && !attention;
    return PaddingCard(
        title: translate("Screen sharing is off"),
        titleIcon:
            const Icon(Icons.warning_amber_sharp, color: Colors.redAccent),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(translate("android_start_service_tip"),
                    style:
                        const TextStyle(fontSize: 12, color: MyTheme.darkGray))
                .marginOnly(bottom: 8),
            Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
              Icon(
                      attention
                          ? Icons.warning_amber_sharp
                          : open
                              ? Icons.check
                              : Icons.info_outline,
                      color: attention
                          ? Colors.redAccent
                          : open
                              ? Colors.green
                              : MyTheme.darkGray,
                      size: 18)
                  .marginOnly(right: 8),
              Expanded(
                  child: Text(
                      serverModel.portStatus(
                          passwordSet: _permanentPasswordSet()),
                      style: const TextStyle(
                          fontSize: 12, color: MyTheme.darkGray))),
            ]).marginOnly(bottom: 8),
            if (open)
              Text(
                      translate(serverModel.inputOk
                          ? 'Input Control shows this screen until then, slower and without sound.'
                          : 'Nobody sees this screen until then.'),
                      style: const TextStyle(
                          fontSize: 12, color: MyTheme.darkGray))
                  .marginOnly(bottom: 8),
            ElevatedButton.icon(
                icon: const Icon(Icons.play_arrow),
                // R-X7a/§19: the scam-warning social-engineering dialog is excised (it fired on
                // every start because accounts are excised -> userName is always empty); start
                // screen sharing directly.
                onPressed: () {
                  serverModel.toggleService();
                },
                label: Text(translate("Start screen sharing")))
          ],
        ));
  }
}

class ServerInfo extends StatelessWidget {
  final emptyController = TextEditingController(text: "-");

  ServerInfo({Key? key}) : super(key: key);

  @override
  Widget build(BuildContext context) {
    final serverModel = Provider.of<ServerModel>(context);

    const Color colorPositive = Colors.green;
    const Color colorNegative = Colors.red;
    const double iconMarginRight = 15;
    const double iconSize = 24;
    const TextStyle textStyleValue =
        TextStyle(fontSize: 25.0, fontWeight: FontWeight.bold);

    Widget ConnectionStateNotification() {
      // R-G2/R-G7/R-S9 (BR-4 mobile analog, verify-ground-truth): direct-IP — the controlled side
      // listens on the pinned direct port (config::DIRECT_PORT = 21118); no rendezvous
      // "connecting"/"not ready" state. Report TWO distinct, honest facts instead of one static
      // green check:
      //  1. REACHABLE — driven by ServerModel's refresh of the REAL state of the socket in
      //     Rust (`direct-listener-state`), which also names the cause while it is closed.
      //  2. Screen capture only actually flows once MediaProjection consent is in hand (mediaOk,
      //     re-synced from native MainService.isReady by the check_service poll) — so the card
      //     must not imply capture is ready before that consent, or after it is lost.
      final reachable = serverModel.portOpen;
      return Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        Row(children: [
          Icon(reachable ? Icons.check : Icons.warning_amber_sharp,
                  color: reachable ? colorPositive : colorNegative,
                  size: iconSize)
              .marginOnly(right: iconMarginRight),
          Expanded(
              child: Text(reachable
                  ? translate('Reachable on :21118')
                  : serverModel.portStatus(
                      passwordSet: _permanentPasswordSet())))
        ]),
        const SizedBox(height: 8),
        Row(children: [
          Icon(serverModel.mediaOk ? Icons.check : Icons.warning_amber_sharp,
                  color: serverModel.mediaOk ? colorPositive : colorNegative,
                  size: iconSize)
              .marginOnly(right: iconMarginRight),
          Expanded(
              child: Text(translate(serverModel.mediaOk
                  ? 'Screen capture ready'
                  : 'Screen capture not ready — grant screen capture below')))
        ]),
        if (serverModel.mediaOk && androidVersion >= 35)
          Text(translate(serverModel.inputOk
                  ? 'Android ends screen sharing when the screen is locked. Input Control then shows it, slower and without sound.'
                  : 'Android ends screen sharing when the screen is locked. Turn on Input Control, and others can still see and unlock it.'))
              .marginOnly(top: 8),
      ]);
    }

    return PaddingCard(
        title: translate('Your Device'),
        child: Column(
          children: [
            // R-G4/R-X7/R-G1: the rotating OTP display/refresh row is removed — that credential is
            // excised (R-X7), so under the pinned use-permanent-password policy (R-S16) this row
            // showed only a dead "-"; the permanent password (the fork's sole credential) is set via
            // the "Set permanent password" menu above, so the card needs no redundant password row.
            ConnectionStateNotification()
          ],
        ));
  }
}

class PermissionChecker extends StatefulWidget {
  const PermissionChecker({Key? key}) : super(key: key);

  @override
  State<PermissionChecker> createState() => _PermissionCheckerState();
}

class _PermissionCheckerState extends State<PermissionChecker> {
  @override
  Widget build(BuildContext context) {
    final serverModel = Provider.of<ServerModel>(context);
    final hideStopService = isAndroid &&
        bind.mainGetBuildinOption(key: kOptionHideStopService) == 'Y';
    // M1 / R-G1 / R-G7 (§19): the controlled-side "Permissions" surface is split into its TWO honest,
    // decoupled halves. The inherited rows conflated them — each toggle wrote a policy-pinned enable-*
    // key the funnel REJECTS (is_option_can_save), so the switch flipped then SNAPPED BACK, the R-G1
    // misleading-control footgun the operator hit on Android. The split:
    //   (1) POLICY — the peer capabilities are policy-pinned Y (R-S16 PINNED_SETTINGS: full control
    //       for the CPace-authenticated owner). Shown READ-ONLY ("Set by policy"), parity with the
    //       desktop _PinnedPolicyToggle list; a static indicator with NO actuating control, so the UI
    //       cannot even attempt the rejected write (no snap-back). The inert enable-* writes are
    //       excised from server_model (checkAndroidPermission / the toggles / the startup write).
    //   (2) DEVICE PERMISSIONS — the Android runtime permissions each capability needs on THIS box to
    //       actually function (MediaProjection / Accessibility / storage / microphone), preserved as
    //       OS-onboarding grant affordances (R-G7), decoupled from the pinned policy. Screen Capture
    //       stays exactly as-is (the per-session MediaProjection consent + FGS lifecycle, R-S14/R-D7a).
    return PaddingCard(
        title: translate("Permissions"),
        child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          // (1) POLICY — read-only, granted-by-policy (R-G1 / R-S16). No actuating control.
          Text(
                  translate(
                      "Granted to the connected owner by policy (full control)"),
                  style: const TextStyle(fontSize: 12, color: MyTheme.darkGray))
              .marginOnly(bottom: 4),
          _pinnedPolicyRow(
              context, "Enable keyboard/mouse", kOptionEnableKeyboard),
          _pinnedPolicyRow(context, "Enable clipboard", kOptionEnableClipboard),
          _pinnedPolicyRow(
              context, "Enable file transfer", kOptionEnableFileTransfer),
          _pinnedPolicyRow(context, "Enable audio", kOptionEnableAudio),
          const Divider(),
          // (2) DEVICE PERMISSIONS — OS-onboarding grants for this box (R-G7).
          Text(
                  translate(
                      "Grant the permissions each capability needs on this device"),
                  style: const TextStyle(fontSize: 12, color: MyTheme.darkGray))
              .marginOnly(bottom: 4),
          // Screen Capture = the MediaProjection consent + FGS-owned capture (R-S14 / R-D7a). KEEP
          // AS-IS: per-session capture consent + service lifecycle, NOT an enable-* write.
          // The service also runs without capture: after a boot, or after Android ended it. A
          // listener without a running service is a failed cleanup, which Stop repeats.
          serverModel.canStopService && !hideStopService
              ? ElevatedButton.icon(
                      style: ButtonStyle(
                          backgroundColor:
                              MaterialStateProperty.all(Colors.red)),
                      icon: const Icon(Icons.stop),
                      onPressed: serverModel.confirmStopService,
                      label: Text(translate(serverModel.mediaOk
                          ? "Stop screen sharing"
                          : "Stop service")))
                  .marginOnly(bottom: 8)
              : SizedBox.shrink(),
          if (!hideStopService || !serverModel.mediaOk)
            PermissionRow(
                translate("Screen Capture"),
                serverModel.mediaOk,
                // R-X7a/§19: scam-warning dialog excised — toggle screen capture directly.
                serverModel.toggleService),
          // Input Control = the Android AccessibilityService (BIND_ACCESSIBILITY_SERVICE) that injects
          // remote input. Genuinely two-way in-app (grant -> Accessibility settings; revoke ->
          // InputService.disableSelf via "stop_input"), so it stays a live toggle — an OS-permission
          // control, NOT the excised enable-keyboard policy write (M1/M2).
          PermissionRow(
            translate("Input Control"),
            serverModel.inputOk,
            serverModel.toggleInput,
          ),
          // Transfer file = MANAGE_EXTERNAL_STORAGE. The OS grant is one-way from the app (revoke is a
          // system-settings action), so it is an actionable "Grant" when ungranted and READ-ONLY once
          // held; no enable-file-transfer write (M1).
          _deviceGrantRow(context, translate("Transfer file"),
              translate("Storage access"), serverModel.fileOk,
              serverModel.requestFilePermission),
          // Audio Capture = RECORD_AUDIO.
          _deviceGrantRow(context, translate("Audio Capture"),
              translate("Microphone access"), serverModel.audioOk,
              serverModel.requestAudioPermission),
          _deviceGrantRow(
              context,
              translate("Run in the background"),
              translate(
                  "Without battery saving. Otherwise Android does not start RustDesk again after it ended."),
              serverModel.backgroundOk,
              () => serverModel
                  .requestSystemSetting(kRequestIgnoreBatteryOptimizations)),
          // With Input Control on, Android makes this exception itself.
          if (!serverModel.inputOk)
            _deviceGrantRow(
                context,
                translate("Stay ready when unused"),
                translate(
                    "Otherwise Android turns RustDesk off when nobody has opened it on this device for some months."),
                serverModel.unusedOk,
                () => serverModel.requestSystemSetting(kKeepWhenUnused)),
          Text(
                  translate(
                      "Some makers end apps on their own. If the settings of this device have a list for autostart or protected apps, add RustDesk to it."),
                  style: const TextStyle(fontSize: 12, color: MyTheme.darkGray))
              .marginOnly(top: 4),
          Text(
                  translate(
                      "Take the password that RustDesk suggests, and use it nowhere else. A thief who has this device can try a thousand passwords every second, and only a random one withstands that. So that you can reach the device after a restart, before anybody has unlocked it, a value made from the password is stored where the screen lock does not protect it."),
                  style: const TextStyle(fontSize: 12, color: MyTheme.darkGray))
              .marginOnly(top: 8),
        ]));
  }
}

// M1 / R-G1 / R-S16 (§19): a controlled-side POLICY-PINNED capability rendered READ-ONLY — the mobile
// twin of desktop_setting_page.dart's _PinnedPolicyToggle. A static Icon + Text + "Set by policy" tag
// with NO Switch / onChanged / onTap, so the widget structurally cannot attempt the write
// is_option_can_save rejects (R-S16(c)); it can never flip-then-revert (the R-G1 footgun the inherited
// enable-* toggles exhibited). The value is read live through the Config::get_option funnel
// (mainGetBoolOptionSync), so it always reflects the enforced policy rather than a hard-coded guess.
Widget _pinnedPolicyRow(BuildContext context, String label, String optionKey) {
  final on = mainGetBoolOptionSync(optionKey);
  return Padding(
    padding: const EdgeInsets.symmetric(vertical: 6),
    child: Row(children: [
      Icon(on ? Icons.check : Icons.remove,
              size: 18, color: on ? Colors.green : MyTheme.darkGray)
          .marginOnly(right: 8),
      Expanded(
          child: Text(translate(label),
              style: const TextStyle(color: MyTheme.darkGray))),
      Text(translate('Set by policy'),
          style: const TextStyle(color: MyTheme.darkGray, fontSize: 12)),
    ]),
  );
}

// M1 / R-G7 (§19): an on-device OS-runtime-permission grant affordance (storage, microphone),
// DECOUPLED from the pinned policy above. The OS grant is one-way from the app (revoke is a
// system-settings action), so: ungranted -> an actionable "Grant" that runs the OS request;
// granted -> a READ-ONLY "granted" indicator (never a toggle-off that would do nothing / revert,
// the R-G1 footgun). No enable-* config write anywhere in this path (M1) — the policy is pinned and
// shown read-only separately.
Widget _deviceGrantRow(BuildContext context, String name, String osHint,
    bool granted, VoidCallback onGrant) {
  if (granted) {
    return ListTile(
      contentPadding: EdgeInsets.zero,
      visualDensity: VisualDensity.compact,
      leading: const Icon(Icons.check, color: Colors.green),
      title: Text(name),
      subtitle: Text(translate('Permission granted'),
          style: const TextStyle(fontSize: 12, color: MyTheme.darkGray)),
    );
  }
  return ListTile(
    contentPadding: EdgeInsets.zero,
    visualDensity: VisualDensity.compact,
    leading: const Icon(Icons.warning_amber_sharp, color: Colors.orange),
    title: Text(name),
    subtitle:
        Text(osHint, style: const TextStyle(fontSize: 12, color: MyTheme.darkGray)),
    trailing: TextButton(onPressed: onGrant, child: Text(translate('Grant'))),
    onTap: onGrant,
  );
}

class PermissionRow extends StatelessWidget {
  const PermissionRow(this.name, this.isOk, this.onPressed,
      {Key? key, this.enabled = true})
      : super(key: key);

  final String name;
  final bool isOk;
  final VoidCallback onPressed;
  final bool enabled;

  @override
  Widget build(BuildContext context) {
    return SwitchListTile(
        visualDensity: VisualDensity.compact,
        contentPadding: EdgeInsets.all(0),
        title: Text(name),
        value: isOk,
        onChanged: enabled
            ? (bool value) {
                onPressed();
              }
            : null);
  }
}

class ConnectionManager extends StatelessWidget {
  const ConnectionManager({Key? key}) : super(key: key);

  @override
  Widget build(BuildContext context) {
    final serverModel = Provider.of<ServerModel>(context);
    return Column(
        children: serverModel.clients
            .map((client) => PaddingCard(
                title: translate(
                    client.isFileTransfer ? "Transfer file" : "Share screen"),
                titleIcon: client.isFileTransfer
                    ? Icon(Icons.folder_outlined)
                    : Icon(Icons.mobile_screen_share),
                child: Column(children: [
                  Row(
                    mainAxisAlignment: MainAxisAlignment.spaceBetween,
                    children: [
                      Expanded(child: ClientInfo(client)),
                      Expanded(
                          flex: -1,
                          child: client.isFileTransfer
                              ? const SizedBox.shrink()
                              : IconButton(
                                  onPressed: () {
                                    gFFI.chatModel.changeCurrentKey(
                                        MessageKey(client.peerId, client.id));
                                    final bar = navigationBarKey.currentWidget;
                                    if (bar != null) {
                                      bar as BottomNavigationBar;
                                      bar.onTap!(1);
                                    }
                                  },
                                  icon: unreadTopRightBuilder(
                                      client.unreadChatMessageCount)))
                    ],
                  ),
                  if (client.type_() == ClientType.remote &&
                      serverModel.inputOk)
                    Text(
                        translate(
                            "Ending the capture in Android's own menu is not enough: with Input Control on, this device still sees the screen. Press Disconnect or Stop, or turn off Input Control."),
                        style: const TextStyle(
                            fontSize: 12, color: MyTheme.darkGray)),
                  // R-A2/R-G7: clients arrive authorized (approve-mode pinned "password"), so the
                  // "new connection" accept hint is gone — only the disconnect control remains.
                  _buildDisconnectButton(client),
                  if (client.incomingVoiceCall && !client.inVoiceCall)
                    ..._buildNewVoiceCallHint(context, serverModel, client),
                ])))
            .toList());
  }

  Widget _buildDisconnectButton(Client client) {
    final voiceOwner = CmVoiceCallOwner(client);
    final disconnectButton = ElevatedButton.icon(
      style: ButtonStyle(backgroundColor: MaterialStatePropertyAll(Colors.red)),
      icon: const Icon(Icons.close),
      onPressed: () async {
        try {
          if (!await bind.cmCloseConnection(
              connId: client.id, registryGeneration: client.registryGeneration)) {
            showToast(translate('Failed'));
          }
        } catch (error) {
          debugPrint('CM disconnect request failed: ${error.runtimeType}');
          showToast(translate('Failed'));
        }
      },
      label: Text(translate("Disconnect")),
    );
    final buttons = [disconnectButton];
    if (client.inVoiceCall) {
      buttons.insert(
        0,
        ElevatedButton.icon(
          style: ButtonStyle(
              backgroundColor: MaterialStatePropertyAll(Colors.red)),
          icon: const Icon(Icons.phone),
          label: Text(translate("Stop")),
          onPressed: () async {
            try {
              if (!await bind.cmCloseVoiceCall(
                  id: voiceOwner.id,
                  registryGeneration: voiceOwner.registryGeneration,
                  callId: voiceOwner.callId)) {
                showToast(translate('Failed'));
              }
            } catch (error) {
              debugPrint('CM voice close request failed: ${error.runtimeType}');
              showToast(translate('Failed'));
            }
          },
        ),
      );
    }

    if (buttons.length == 1) {
      return Container(
        alignment: Alignment.centerRight,
        child: disconnectButton,
      );
    } else {
      return Wrap(
        children: buttons,
        alignment: WrapAlignment.spaceBetween,
        spacing: 8,
      );
    }
  }

  List<Widget> _buildNewVoiceCallHint(
      BuildContext context, ServerModel serverModel, Client client) {
    final voiceOwner = CmVoiceCallOwner(client);
    return [
      Text(
        translate("android_new_voice_call_tip"),
        style: Theme.of(context).textTheme.bodyMedium,
      ).marginOnly(bottom: 5),
      Row(mainAxisAlignment: MainAxisAlignment.end, children: [
        TextButton(
            child: Text(translate("Dismiss")),
            onPressed: () {
              serverModel.handleVoiceCall(voiceOwner, false);
            }).marginOnly(right: 15),
        TextButton(
            child: Text(translate("Accept")),
            onPressed: () {
              serverModel.handleVoiceCall(voiceOwner, true);
            }),
      ])
    ];
  }
}

class PaddingCard extends StatelessWidget {
  const PaddingCard({Key? key, required this.child, this.title, this.titleIcon})
      : super(key: key);

  final String? title;
  final Icon? titleIcon;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final children = [child];
    if (title != null) {
      children.insert(
          0,
          Padding(
              padding: const EdgeInsets.fromLTRB(0, 5, 0, 8),
              child: Row(
                children: [
                  titleIcon?.marginOnly(right: 10) ?? const SizedBox.shrink(),
                  Expanded(
                    child: Text(title!,
                        style: Theme.of(context)
                            .textTheme
                            .titleLarge
                            ?.merge(TextStyle(fontWeight: FontWeight.bold))),
                  )
                ],
              )));
    }
    return SizedBox(
        width: double.maxFinite,
        child: Card(
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(13),
          ),
          margin: const EdgeInsets.fromLTRB(12.0, 10.0, 12.0, 0),
          child: Padding(
            padding:
                const EdgeInsets.symmetric(vertical: 15.0, horizontal: 20.0),
            child: Column(
              children: children,
            ),
          ),
        ));
  }
}

class ClientInfo extends StatelessWidget {
  final Client client;
  ClientInfo(this.client);

  @override
  Widget build(BuildContext context) {
    return Padding(
        padding: const EdgeInsets.symmetric(vertical: 8),
        child: Column(children: [
          Row(
            children: [
              Expanded(
                  flex: -1,
                  child: Padding(
                      padding: const EdgeInsets.only(right: 12),
                      child: _buildAvatar(context))),
              Expanded(
                  child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                    Text(client.name, style: const TextStyle(fontSize: 18)),
                    const SizedBox(width: 8),
                    Text(client.peerId, style: const TextStyle(fontSize: 10))
                  ]))
            ],
          ),
        ]));
  }

  Widget _buildAvatar(BuildContext context) {
    return CircleAvatar(
      backgroundColor: str2color(client.name,
          Theme.of(context).brightness == Brightness.light ? 255 : 150),
      child: Text(client.name.isNotEmpty ? client.name[0] : '?'),
    );
  }
}

void androidChannelInit() {
  gFFI.setMethodCallHandler((method, arguments) {
    debugPrint("flutter got android msg,$method,$arguments");
    try {
      switch (method) {
        case "on_state_changed":
          {
            var name = arguments["name"] as String;
            var value = arguments["value"] as String == "true";
            debugPrint("from jvm:on_state_changed,$name:$value");
            gFFI.serverModel.changeStatue(name, value);
            break;
          }
        case "on_android_permission_result":
          {
            var type = arguments["type"] as String;
            var id = arguments["id"] as String;
            var result = arguments["result"] as bool;
            AndroidPermissionManager.complete(type, id, result);
            break;
          }
        case "msgbox":
          {
            var type = arguments["type"] as String;
            var title = arguments["title"] as String;
            var text = arguments["text"] as String;
            var link = (arguments["link"] ?? '') as String;
            msgBox(gFFI.sessionId, type, title, text, link, gFFI.dialogManager);
            break;
          }
      }
    } catch (e) {
      debugPrintStack(label: "MethodCallHandler err:$e");
    }
    return "";
  });
}
