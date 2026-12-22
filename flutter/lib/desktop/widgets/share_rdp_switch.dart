import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/desktop/pages/administrator_window.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_hbb/models/share_rdp_change_lifecycle.dart';

/// Whether an installed Windows also shares the sessions of its Remote Desktop.
class ShareRdpSwitch extends StatefulWidget {
  const ShareRdpSwitch({super.key});

  @override
  State<ShareRdpSwitch> createState() => _ShareRdpSwitchState();
}

class _ShareRdpSwitchState extends State<ShareRdpSwitch> {
  final _change = ShareRdpChangeLifecycle();

  Future<void> _set(bool enabled) async {
    if (await askForAdministratorWindow() || !mounted) {
      return;
    }
    await _change.request(
      enabled: enabled,
      apply: (enabled) => bind.mainSetShareRdp(enable: enabled),
      isMounted: () => mounted,
      notifyChanged: () => setState(() {}),
      onError: (error, stackTrace) =>
          showToast("${translate('Failed')}: $error"),
    );
  }

  @override
  Widget build(BuildContext context) {
    if (!(isWindows && bind.mainIsInstalled())) {
      return const Offstage();
    }
    final value = bind.mainIsShareRdp();
    return FutureBuilder<bool>(
      future: bind.mainCanRequestShareRdpChange(),
      builder: (context, data) {
        final enabled = data.data == true && !_change.pending;
        return GestureDetector(
          onTap: enabled ? () => _set(!value) : null,
          child: Row(
            children: [
              Checkbox(
                value: value,
                onChanged: enabled ? (_) => _set(!value) : null,
              ),
              const SizedBox(width: 5),
              Expanded(
                child: Text(
                  translate('Enable RDP session sharing'),
                  style: TextStyle(color: disabledTextColor(context, enabled)),
                ),
              ),
            ],
          ),
        );
      },
    );
  }
}
