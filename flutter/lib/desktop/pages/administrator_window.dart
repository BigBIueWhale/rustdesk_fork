import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/common/widgets/permanent_password_dialog.dart';
import 'package:flutter_hbb/desktop/widgets/public_port.dart';
import 'package:flutter_hbb/desktop/widgets/share_rdp_switch.dart';
import 'package:flutter_hbb/models/platform_model.dart';

/// On Windows only an administrator may change the password of the service. Unless this program is one already,
/// Windows asks for these rights now, and a window of its own opens with them. Returns whether it did ask.
///
/// The password is typed into that window and not into this one: every other program of the user can read here, and
/// could have its own password set.
Future<bool> askForAdministratorWindow() async {
  if (!isWindows || !await bind.mainNeedsAdministratorWindow()) {
    return false;
  }
  try {
    if (!await bind.mainOpenAdministratorWindow()) {
      showToast(translate('Administrator rights are needed for this.'));
    }
  } catch (error) {
    showToast('${translate('Failed')}: $error');
  }
  return true;
}

/// What only administrators may change. `rustdesk --administrator-window` shows nothing else.
class AdministratorWindow extends StatelessWidget {
  AdministratorWindow({super.key});

  final _mutationCoordinator = PermanentPasswordMutationCoordinator();

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      body: Column(
        children: [
          Expanded(
            child: isChangePermanentPasswordDisabled()
                ? const SizedBox.shrink()
                : PermanentPasswordDialog(
                    passwordSet: bind.mainGetCommonSync(
                            key: 'permanent-password-set') ==
                        'true',
                    maxLength: bind.mainMaxEncryptLen(),
                    writePassword: (password) =>
                        bind.mainSetPermanentPasswordWithResult(
                            password: password),
                    mutationCoordinator: _mutationCoordinator,
                    close: () => exit(0),
                    weakness: (password) =>
                        bind.mainPasswordWeakness(password: password),
                    suggestPassword: bind.mainSuggestPassword,
                  ),
          ),
          const Padding(
            padding: EdgeInsets.all(16),
            child: ShareRdpSwitch(),
          ),
          const Padding(
            padding: EdgeInsets.fromLTRB(16, 0, 16, 16),
            child: PublicPortOfThisComputer(),
          ),
        ],
      ),
    );
  }
}
