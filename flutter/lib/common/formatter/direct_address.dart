import 'package:flutter/material.dart';

enum _InitialAddressRestoreState { available, pending, retired }

/// Text controller for the direct address used by the viewer connection UI.
///
/// Only surrounding whitespace is presentation noise. Interior whitespace is
/// preserved so validation rejects the malformed address instead of silently
/// changing it into a different target.
class DirectAddressTextEditingController extends TextEditingController {
  DirectAddressTextEditingController({String? text}) : super(text: text);

  var _initialRestoreState = _InitialAddressRestoreState.available;

  String get address => normalizeDirectAddress(value.text);

  set address(String newAddress) {
    _initialRestoreState = _InitialAddressRestoreState.retired;
    text = normalizeDirectAddress(newAddress);
  }

  @override
  set value(TextEditingValue newValue) {
    if (newValue.text != value.text) {
      _initialRestoreState = _InitialAddressRestoreState.retired;
    }
    super.value = newValue;
  }

  @override
  void clear() {
    _initialRestoreState = _InitialAddressRestoreState.retired;
    super.clear();
  }

  /// Restore once, until an address write, text edit, clear, or disposal.
  Future<bool> restoreInitialAddress(
      Future<String> Function() loadAddress) async {
    if (_initialRestoreState != _InitialAddressRestoreState.available ||
        text.isNotEmpty) {
      return false;
    }
    _initialRestoreState = _InitialAddressRestoreState.pending;
    try {
      final savedAddress = await loadAddress();
      if (_initialRestoreState != _InitialAddressRestoreState.pending) {
        return false;
      }
      _initialRestoreState = _InitialAddressRestoreState.retired;
      final normalized = normalizeDirectAddress(savedAddress);
      if (normalized == address) return false;
      address = normalized;
      return true;
    } finally {
      _initialRestoreState = _InitialAddressRestoreState.retired;
    }
  }

  @override
  void dispose() {
    _initialRestoreState = _InitialAddressRestoreState.retired;
    super.dispose();
  }
}

String normalizeDirectAddress(String address) => address.trim();

/// R-SV4/R-X6/R-G6: the inherited relay route suffix (`/r` or `/r@server`) is not
/// a direct address modifier in this fork. It must be rejected, never stripped.
bool hasRelayRouteSyntax(String address) {
  final normalized = normalizeDirectAddress(address);
  return normalized.endsWith(r'\r') ||
      normalized.endsWith('/r') ||
      normalized.contains('/r@');
}

/// An IPv4 or IPv6 address or a host name, each with or without a port. `DirectAddress::parse` in
/// Rust accepts the same, and both are tested with the same examples.
bool isDirectAddress(String address) {
  final normalized = normalizeDirectAddress(address);
  if (normalized.length > 260) return false;
  if (normalized.startsWith('[')) {
    final end = normalized.indexOf(']');
    if (end < 0 || !_isIpv6Host(normalized.substring(1, end))) return false;
    final rest = normalized.substring(end + 1);
    return rest.isEmpty ||
        (rest.startsWith(':') && _isDirectPort(rest.substring(1)));
  }
  final parts = normalized.split(':');
  // Without brackets, the last group is a part of the address.
  if (parts.length > 2) return _isIpv6Host(normalized);
  if (parts.length == 2 && !_isDirectPort(parts[1])) return false;
  return _isIpv4Host(parts[0]) || _isHostName(parts[0]);
}

/// The address in a link, which writes some characters as codes, or null.
String? addressFromLink(String link) {
  try {
    return Uri.decodeComponent(link);
  } on ArgumentError {
    return null;
  } on FormatException {
    return null;
  }
}

/// In a link, a `%` begins such a code, so the one before a zone is `%25`.
String addressToLink(String address) => address.replaceAll('%', '%25');

bool _isAsciiDigit(int value) => value >= 48 && value <= 57;

bool _isDirectPort(String port) {
  if (port.isEmpty || port.length > 5 || !port.codeUnits.every(_isAsciiDigit)) {
    return false;
  }
  final value = int.tryParse(port);
  return value != null && value >= 1 && value <= 65535;
}

bool _isIpv4Host(String host) {
  final octets = host.split('.');
  return octets.length == 4 &&
      octets.every((octet) =>
          octet.isNotEmpty &&
          octet.length <= 3 &&
          (octet.length == 1 || !octet.startsWith('0')) &&
          octet.codeUnits.every(_isAsciiDigit) &&
          int.parse(octet) <= 255);
}

/// With or without a zone, which is a number or the name of a network interface.
bool _isIpv6Host(String host) {
  final parts = host.split('%');
  if (parts.length > 2) return false;
  try {
    Uri.parseIPv6Address(parts[0]);
  } on FormatException {
    return false;
  }
  return parts.length == 1 || RegExp(r'^[A-Za-z0-9._-]{1,15}$').hasMatch(parts[1]);
}

/// The system would read a name whose last part is a number, like `127.1` or `0x7f000001`, as an
/// IPv4 address.
bool _isHostName(String host) {
  final name = host.endsWith('.') ? host.substring(0, host.length - 1) : host;
  final labels = name.split('.');
  return name.length <= 253 &&
      labels.every(RegExp(r'^(?!-)[A-Za-z0-9_-]{1,63}(?<!-)$').hasMatch) &&
      !RegExp(r'^([0-9_-]+|0[xX][0-9a-fA-F]*)$').hasMatch(labels.last);
}
