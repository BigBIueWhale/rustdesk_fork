#!/usr/bin/env python3
import argparse
import dataclasses
import pathlib
import re
import subprocess
import sys


PACKAGE = "com.carriez.flutter_hbb"
LAUNCH_ACTIVITY = f"{PACKAGE}.LaunchActivity"
MAIN_ACTIVITY = f"{PACKAGE}.MainActivity"
LAUNCH_PROCESS = ":launch"
LAUNCH_MODE_SINGLE_TASK = 2
MIN_SDK_VERSION = 30
TARGET_SDK_VERSION = 33

EXPECTED_COMPONENTS = {
    (f"{PACKAGE}.BootReceiver", "receiver"): False,
    (f"{PACKAGE}.InputService", "service"): False,
    (LAUNCH_ACTIVITY, "activity"): True,
    (MAIN_ACTIVITY, "activity"): False,
    (f"{PACKAGE}.PermissionRequestTransparentActivity", "activity"): False,
    (f"{PACKAGE}.PinPadActivity", "activity"): False,
    (f"{PACKAGE}.MainService", "service"): False,
}

ALLOWED_COMPONENTS = EXPECTED_COMPONENTS.keys() | {
    ("io.flutter.plugins.urllauncher.WebViewActivity", "activity"),
    ("androidx.startup.InitializationProvider", "provider"),
}

ALLOWED_USES_PERMISSIONS = {
    "android.permission.MANAGE_EXTERNAL_STORAGE",
    "android.permission.POST_NOTIFICATIONS",
    "android.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS",
    "android.permission.INTERNET",
    "android.permission.ACCESS_NETWORK_STATE",
    "android.permission.FOREGROUND_SERVICE",
    "android.permission.RECORD_AUDIO",
    "android.permission.WAKE_LOCK",
    "android.permission.RECEIVE_BOOT_COMPLETED",
    "android.permission.HIDE_OVERLAY_WINDOWS",
    f"{PACKAGE}.DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION",
}

FORBIDDEN_USES_PERMISSIONS = {
    "android.permission.READ_EXTERNAL_STORAGE",
    "android.permission.WRITE_EXTERNAL_STORAGE",
    "android.permission.SYSTEM_ALERT_WINDOW",
}

FORBIDDEN_COMPONENTS = {
    "androidx.profileinstaller.ProfileInstallReceiver",
}

# What Android may start before anybody has unlocked the phone (BeforeUnlock.kt).
BEFORE_UNLOCK = {
    (f"{PACKAGE}.BootReceiver", "receiver"),
    (f"{PACKAGE}.InputService", "service"),
    (f"{PACKAGE}.MainService", "service"),
    (f"{PACKAGE}.PinPadActivity", "activity"),
}

BOOT_ACTIONS = {
    "android.intent.action.LOCKED_BOOT_COMPLETED",
    "android.intent.action.BOOT_COMPLETED",
    "android.intent.action.MY_PACKAGE_REPLACED",
}

# These let another app or the network into the process. Absent means false.
FORBIDDEN_APPLICATION_FLAGS = ("debuggable", "testOnly", "usesCleartextTraffic")


COMPONENT_TAGS = {"activity", "activity-alias", "service", "receiver", "provider"}

# The only ways into the app from outside: (actions, categories, data attributes) per filter.
LAUNCH_FILTERS = [
    ({"android.intent.action.MAIN"}, {"android.intent.category.LAUNCHER"}, []),
    ({"android.intent.action.VIEW"},
     {"android.intent.category.DEFAULT", "android.intent.category.BROWSABLE"},
     [{"scheme": "rustdesk"}]),
]


@dataclasses.dataclass
class Node:
    tag: str
    attrs: dict
    children: list
    line: int | None = None


def run_aapt2(aapt2, apk, xml_file="AndroidManifest.xml"):
    cmd = [str(aapt2), "dump", "xmltree", str(apk), "--file", xml_file]
    return subprocess.run(cmd, check=False, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)


def parse_attr(line):
    match = re.match(r"\s*A:\s+([^=(]+)(?:\([^)]*\))?=(.*)$", line)
    if not match:
        return None
    name, value = match.groups()
    name = name.strip().rsplit(":", 1)[-1]
    return name, parse_value(value.strip())


def parse_value(value):
    if value == "true":
        return True
    if value == "false":
        return False
    if value.startswith('"'):
        match = re.match(r'"((?:[^"\\]|\\.)*)"', value)
        if match:
            return match.group(1)
    hex_match = re.search(r"0x[0-9a-fA-F]+$", value)
    if hex_match:
        number = int(hex_match.group(0), 16)
        if "(type 0x12)" in value:
            return number != 0
        return number
    if re.fullmatch(r"-?\d+", value):
        return int(value, 10)
    return value


def parse_xmltree(text):
    root = Node("root", {}, [])
    stack = [(-1, root)]
    for raw_line in text.splitlines():
        stripped = raw_line.lstrip()
        indent = len(raw_line) - len(stripped)
        if stripped.startswith("E: "):
            match = re.match(r"E:\s+([^\s(]+)(?:\s+\(line=(\d+)\))?", stripped)
            if not match:
                continue
            tag, line = match.groups()
            node = Node(tag, {}, [], int(line) if line else None)
            while stack and indent <= stack[-1][0]:
                stack.pop()
            stack[-1][1].children.append(node)
            stack.append((indent, node))
        elif stripped.startswith("A: "):
            parsed = parse_attr(raw_line)
            if parsed:
                stack[-1][1].attrs[parsed[0]] = parsed[1]
    return root


def walk(node):
    yield node
    for child in node.children:
        yield from walk(child)


def first_child(node, tag):
    for child in node.children:
        if child.tag == tag:
            return child
    return None


def children(node, tag):
    return [child for child in node.children if child.tag == tag]


def normalize_component_name(name):
    if not isinstance(name, str) or not name:
        return name
    if name.startswith("."):
        return f"{PACKAGE}{name}"
    if "." not in name:
        return f"{PACKAGE}.{name}"
    return name


def attr_bool(errors, where, attrs, name):
    value = attrs.get(name)
    if isinstance(value, bool):
        return value
    errors.append(f"{where}: missing or non-boolean android:{name}")
    return None


def action_names(component):
    names = set()
    for intent in children(component, "intent-filter"):
        for action in children(intent, "action"):
            name = action.attrs.get("name")
            if isinstance(name, str):
                names.add(name)
    return names


def filter_shape(intent):
    return (
        {node.attrs.get("name") for node in children(intent, "action")},
        {node.attrs.get("name") for node in children(intent, "category")},
        [node.attrs for node in children(intent, "data")],
    )


def validate_permissions(errors, manifest):
    declared = {child.attrs.get("name") for child in children(manifest, "uses-permission")}
    declared = {name for name in declared if isinstance(name, str)}

    forbidden = sorted(declared & FORBIDDEN_USES_PERMISSIONS)
    if forbidden:
        errors.append("forbidden uses-permission present in final APK: " + ", ".join(forbidden))

    unknown = sorted(declared - ALLOWED_USES_PERMISSIONS - FORBIDDEN_USES_PERMISSIONS)
    if unknown:
        errors.append("unexpected uses-permission present in final APK: " + ", ".join(unknown))

    dynamic = f"{PACKAGE}.DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION"
    custom = [
        node for node in children(manifest, "permission")
        if node.attrs.get("name") == dynamic
    ]
    if custom:
        protection = custom[0].attrs.get("protectionLevel")
        if protection != 2:
            errors.append(f"{dynamic}: protectionLevel must be signature")


def validate_components(errors, app):
    seen = set()
    app_children = [child for child in app.children if child.tag in COMPONENT_TAGS]
    for component in app_children:
        raw_name = component.attrs.get("name")
        name = normalize_component_name(raw_name)
        where = f"{component.tag}:{name or '<missing-name>'}"
        if not isinstance(name, str) or not name:
            errors.append(f"{where}: missing android:name")
            continue
        seen.add((name, component.tag))

        if (name, component.tag) not in ALLOWED_COMPONENTS:
            errors.append(f"{where}: unexpected component present in final APK")

        if name in FORBIDDEN_COMPONENTS:
            errors.append(f"{where}: forbidden component present in final APK")

        exported = attr_bool(errors, where, component.attrs, "exported")
        if exported is True and name != LAUNCH_ACTIVITY:
            errors.append(f"{where}: only {LAUNCH_ACTIVITY} may be exported")
        affinity = PACKAGE if name == MAIN_ACTIVITY else None
        if component.attrs.get("taskAffinity") != affinity:
            errors.append(f"{where}: taskAffinity must be {affinity or 'inherited from the application'}")
        process = LAUNCH_PROCESS if name == LAUNCH_ACTIVITY else None
        if component.attrs.get("process") != process:
            errors.append(f"{where}: process must be {process or 'inherited from the application'}")
        before_unlock = component.attrs.get("directBootAware", False)
        if before_unlock is not ((name, component.tag) in BEFORE_UNLOCK):
            errors.append(f"{where}: directBootAware must be {str((name, component.tag) in BEFORE_UNLOCK).lower()}")
        if component.tag in {"service", "receiver", "provider"} and exported is True:
            errors.append(f"{where}: services, receivers, and providers must not be exported")

    for key, expected_exported in EXPECTED_COMPONENTS.items():
        if key not in seen:
            errors.append(f"{key[1]}:{key[0]}: expected component missing from final APK")
            continue
        for component in app_children:
            name = normalize_component_name(component.attrs.get("name"))
            if (name, component.tag) == key and component.attrs.get("exported") != expected_exported:
                errors.append(f"{component.tag}:{name}: exported must be {str(expected_exported).lower()}")

    check_component_shape(errors, app_children)


def check_component_shape(errors, components):
    by_name = {
        (normalize_component_name(component.attrs.get("name")), component.tag): component
        for component in components
    }

    boot = by_name.get((f"{PACKAGE}.BootReceiver", "receiver"))
    if boot:
        actions = action_names(boot)
        if actions != BOOT_ACTIONS:
            errors.append("receiver:BootReceiver: boot actions must be exactly " + ", ".join(sorted(BOOT_ACTIONS)))

    input_service = by_name.get((f"{PACKAGE}.InputService", "service"))
    if input_service:
        if input_service.attrs.get("permission") != "android.permission.BIND_ACCESSIBILITY_SERVICE":
            errors.append("service:InputService: must require BIND_ACCESSIBILITY_SERVICE")

    launch_activity = by_name.get((LAUNCH_ACTIVITY, "activity"))
    if launch_activity:
        filters = [filter_shape(intent) for intent in children(launch_activity, "intent-filter")]
        if len(filters) != len(LAUNCH_FILTERS) or any(shape not in filters for shape in LAUNCH_FILTERS):
            errors.append("activity:LaunchActivity: must have exactly the launcher and rustdesk link filters")

    main_activity = by_name.get((MAIN_ACTIVITY, "activity"))
    if main_activity:
        if children(main_activity, "intent-filter"):
            errors.append("activity:MainActivity: must not have intent filters")
        if main_activity.attrs.get("launchMode") != LAUNCH_MODE_SINGLE_TASK:
            errors.append("activity:MainActivity: launchMode must be singleTask")
        deep_linking = [node.attrs.get("value") for node in children(main_activity, "meta-data")
                        if node.attrs.get("name") == "flutter_deeplinking_enabled"]
        if deep_linking != [False]:
            errors.append("activity:MainActivity: flutter_deeplinking_enabled must be false")

    permission_activity = by_name.get((f"{PACKAGE}.PermissionRequestTransparentActivity", "activity"))
    if permission_activity and children(permission_activity, "intent-filter"):
        errors.append("activity:PermissionRequestTransparentActivity: must not have intent filters")

    main_service = by_name.get((f"{PACKAGE}.MainService", "service"))
    if main_service and children(main_service, "intent-filter"):
        errors.append("service:MainService: must not have intent filters")


def validate_manifest(tree):
    errors = []
    manifests = [node for node in walk(tree) if node.tag == "manifest"]
    if len(manifests) != 1:
        errors.append(f"expected one manifest node, found {len(manifests)}")
        return errors
    manifest = manifests[0]
    package = manifest.attrs.get("package")
    if package != PACKAGE:
        errors.append(f"manifest package must be {PACKAGE}, got {package!r}")
    if "sharedUserId" in manifest.attrs:
        errors.append("manifest: a shared user ID would share the data and permissions of this app")

    uses_sdk = first_child(manifest, "uses-sdk")
    if uses_sdk is None:
        errors.append("manifest missing uses-sdk")
    else:
        if uses_sdk.attrs.get("minSdkVersion") != MIN_SDK_VERSION:
            errors.append(f"uses-sdk: minSdkVersion must be {MIN_SDK_VERSION}")
        if uses_sdk.attrs.get("targetSdkVersion") != TARGET_SDK_VERSION:
            errors.append(f"uses-sdk: targetSdkVersion must be {TARGET_SDK_VERSION}")

    validate_permissions(errors, manifest)

    app = first_child(manifest, "application")
    if app is None:
        errors.append("manifest missing application")
        return errors
    if attr_bool(errors, "application", app.attrs, "allowBackup") is not False:
        errors.append("application: allowBackup must be false")
    if attr_bool(errors, "application", app.attrs, "fullBackupContent") is not False:
        errors.append("application: fullBackupContent must be false")
    if type(app.attrs.get("dataExtractionRules")) is not int:
        errors.append("application: dataExtractionRules must reference the backup exclusion resource")
    for name in FORBIDDEN_APPLICATION_FLAGS:
        if app.attrs.get(name, False) is not False:
            errors.append(f"application: {name} must be false")
    if type(app.attrs.get("networkSecurityConfig")) is not int:
        errors.append("application: networkSecurityConfig must reference the cleartext denial")
    if app.attrs.get("taskAffinity") != "":
        errors.append("application: taskAffinity must be empty")
    if [node.attrs.get("value") for node in children(app, "meta-data")
            if node.attrs.get("name") == "io.flutter.embedding.android.EnableImpeller"] != [False]:
        errors.append("application: io.flutter.embedding.android.EnableImpeller must be false")
    if "process" in app.attrs:
        errors.append("application: must use the default process")
    if "backupAgent" in app.attrs:
        errors.append("application: custom backup agents are not permitted")

    validate_components(errors, app)
    return errors


def validate_backup_rules(tree):
    errors = []
    if len(tree.children) != 1 or tree.children[0].tag != "data-extraction-rules":
        return ["backup rules: expected one data-extraction-rules root"]
    rules = tree.children[0]
    if rules.attrs or sorted(node.tag for node in rules.children) != ["cloud-backup", "device-transfer"]:
        return ["backup rules: expected only cloud-backup and device-transfer policies"]
    domains = {
        "root", "file", "database", "sharedpref", "external",
        "device_root", "device_file", "device_database", "device_sharedpref",
    }
    for policy in rules.children:
        excluded = set()
        for node in policy.children:
            domain = node.attrs.get("domain")
            if (node.tag != "exclude" or node.children or domain not in domains
                    or node.attrs != {"domain": domain, "path": "."} or domain in excluded):
                errors.append(f"backup rules: {policy.tag} must exclude each complete storage domain exactly once")
                break
            excluded.add(domain)
        if policy.attrs or excluded != domains:
            errors.append(f"backup rules: {policy.tag} has incomplete or conditional exclusions")
    return errors


def validate_network_config(tree):
    # One base policy without exceptions, and without the trust in user certificates or the debug
    # overrides that its children could add.
    roots = tree.children
    if len(roots) == 1 and roots[0].tag == "network-security-config" and not roots[0].attrs:
        policies = roots[0].children
        if (len(policies) == 1 and policies[0].tag == "base-config" and not policies[0].children
                and policies[0].attrs in ({"cleartextTrafficPermitted": "false"},
                                          {"cleartextTrafficPermitted": False})):
            return []
    return ["network security: expected only a base-config that denies cleartext"]


def validate_apk_backup(aapt2, apk, manifest_tree):
    return validate_apk_xml(aapt2, apk, manifest_tree, "dataExtractionRules",
                            "backup rules", validate_backup_rules)


def validate_apk_network(aapt2, apk, manifest_tree):
    return validate_apk_xml(aapt2, apk, manifest_tree, "networkSecurityConfig",
                            "network security", validate_network_config)


def validate_apk_xml(aapt2, apk, manifest_tree, attribute, what, validate):
    app = next(node for node in walk(manifest_tree) if node.tag == "application")
    resource_id = app.attrs[attribute]
    proc = subprocess.run([str(aapt2), "dump", "resources", str(apk)],
                          check=False, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if proc.returncode != 0:
        return [f"{what}: cannot decode APK resource table: " + proc.stderr]
    # Resolve the manifest's resource ID, including its complete configuration set.
    # Checking a file by name alone would also accept an unreferenced policy.
    entries = []
    selected = None
    for line in proc.stdout.splitlines():
        text = line.strip()
        indent = len(line) - len(line.lstrip())
        if selected is not None and text and indent <= selected:
            selected = None
        match = re.match(r"resource (0x[0-9a-fA-F]+) (\S+)(?:\s|$)", text)
        if match and int(match.group(1), 16) == resource_id:
            entries.append((match.group(2), []))
            selected = indent
        elif selected is not None and text:
            entries[-1][1].append(text)
    if len(entries) != 1 or not entries[0][0].startswith("xml/") or len(entries[0][1]) != 1:
        return [f"{what}: manifest must select one unqualified XML resource"]
    # AAPT2 optimization may collapse names and shorten APK member paths. The
    # manifest ID and resource table, not the source filename, select the policy.
    match = re.fullmatch(r"\(\) \(file\) (res/\S+\.xml) type=XML", entries[0][1][0])
    if match is None:
        return [f"{what}: selected resource must be an unconditional XML file"]
    xml_file = match.group(1)
    if any(part in {"", ".", ".."} for part in xml_file.split("/")):
        return [f"{what}: invalid compiled XML member path"]
    proc = run_aapt2(aapt2, apk, xml_file)
    if proc.returncode != 0:
        return [f"{what}: cannot decode the compiled XML resource: " + proc.stderr]
    return validate(parse_xmltree(proc.stdout))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--apk", required=True, type=pathlib.Path)
    parser.add_argument("--aapt2", required=True, type=pathlib.Path)
    args = parser.parse_args()

    if not args.apk.is_file():
        print(f"APK not found: {args.apk}", file=sys.stderr)
        return 1
    if not args.aapt2.is_file():
        print(f"aapt2 not found: {args.aapt2}", file=sys.stderr)
        return 1

    proc = run_aapt2(args.aapt2, args.apk)
    if proc.returncode != 0:
        if proc.stderr:
            print(proc.stderr, file=sys.stderr, end="")
        return proc.returncode

    tree = parse_xmltree(proc.stdout)
    errors = validate_manifest(tree)
    if not errors:
        errors.extend(validate_apk_backup(args.aapt2, args.apk, tree))
        errors.extend(validate_apk_network(args.aapt2, args.apk, tree))
    if errors:
        for error in errors:
            print(error, file=sys.stderr)
        return 1

    print(f"ok Android APK manifest authority: {args.apk}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
