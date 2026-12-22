import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/common/widgets/public_port_setting.dart';
import 'package:flutter_hbb/desktop/pages/administrator_window.dart';
import 'package:flutter_hbb/models/platform_model.dart';

/// The port of this computer, in the settings and in the window for administrators.
class PublicPortOfThisComputer extends StatelessWidget {
  const PublicPortOfThisComputer({super.key});

  @override
  Widget build(BuildContext context) => PublicPortSetting(
        load: () async =>
            PublicPort.decode(await bind.mainGetCommon(key: 'public-port')),
        save: (port) async => await askForAdministratorWindow()
            ? null
            : await bind.mainSetPublicPort(port: port),
        translate: translate,
        howToBecomeAdministrator: isMacOS
            ? translate('In a terminal, "sudo rustdesk --port NUMBER" does it.')
            : '',
      );
}
