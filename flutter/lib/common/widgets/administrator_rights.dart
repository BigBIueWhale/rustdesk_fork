import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/models/model.dart';
import 'package:flutter_hbb/models/platform_model.dart';

/// Whether the files, or the terminal, of a Windows computer get the administrator rights of the user who is
/// logged on there. The viewer keeps that for each computer.
enum AdministratorRights {
  ofFiles('files-as-administrator'),
  ofTerminal('terminal-as-administrator');

  const AdministratorRights(this.option);
  final String option;

  static const label = 'Administrator rights';

  Future<bool> areChosen(FFI ffi) async =>
      await bind.sessionGetPeerOption(
          sessionId: ffi.sessionId, name: option) ==
      'Y';

  /// The computer decides about the rights at the login, so the session connects again.
  Future<void> choose(FFI ffi, bool wanted) async {
    final sessionId = ffi.sessionId;
    await bind.sessionPeerOption(
        sessionId: sessionId, name: option, value: wanted ? 'Y' : '');
    ffi.ffiModel.connectAgain(sessionId);
  }
}

/// Shows that this session can change everything there.
class AdministratorSign extends StatelessWidget {
  const AdministratorSign(this.model, {super.key});
  final FfiModel model;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
      listenable: model,
      builder: (context, _) => model.pi.features.isAdministrator
          ? Tooltip(
              message: translate(AdministratorRights.label),
              child: const Icon(Icons.shield_outlined, size: 18))
          : const SizedBox.shrink());
}
