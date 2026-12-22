import 'dart:io';

import 'package:flutter/foundation.dart';

/// Tests set this to see the program as it is on another system.
@visibleForTesting
String operatingSystem = Platform.operatingSystem;

bool get isAndroid_ => operatingSystem == 'android';
bool get isIOS_ => operatingSystem == 'ios';
bool get isWindows_ => operatingSystem == 'windows';
bool get isMacOS_ => operatingSystem == 'macos';
bool get isLinux_ => operatingSystem == 'linux';
final isWeb_ = false;
final isWebDesktop_ = false;

bool get isDesktop_ => isWindows_ || isMacOS_ || isLinux_;

String get screenInfo_ => '';

final isWebOnWindows_ = false;
final isWebOnLinux_ = false;
final isWebOnMacOS_ = false;
