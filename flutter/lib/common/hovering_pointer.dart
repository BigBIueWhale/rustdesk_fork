import 'dart:ui';

/// GTK takes an absolute pointer whose name it does not know for a touch screen, for example the
/// virtio tablet that QEMU gives to a virtual machine. Without this it would click like a finger,
/// and moving it or its right button would do nothing. A finger cannot hover, so a "finger" that
/// does is a mouse.
void treatHoveringTouchAsMouse(PlatformDispatcher dispatcher) {
  final deliver = dispatcher.onPointerDataPacket;
  if (deliver == null) return;
  final mice = <int>{};
  dispatcher.onPointerDataPacket = (packet) => deliver(PointerDataPacket(
      data: [for (final data in packet.data) correctPointer(data, mice)]));
}

/// [mice] are the devices that have hovered so far.
PointerData correctPointer(PointerData data, Set<int> mice) {
  if (data.kind != PointerDeviceKind.touch) return data;
  if (data.change == PointerChange.hover) mice.add(data.device);
  if (!mice.contains(data.device)) return data;
  return PointerData(
    viewId: data.viewId,
    embedderId: data.embedderId,
    timeStamp: data.timeStamp,
    change: data.change,
    kind: PointerDeviceKind.mouse,
    signalKind: data.signalKind,
    device: data.device,
    pointerIdentifier: data.pointerIdentifier,
    physicalX: data.physicalX,
    physicalY: data.physicalY,
    physicalDeltaX: data.physicalDeltaX,
    physicalDeltaY: data.physicalDeltaY,
    buttons: data.buttons,
    obscured: data.obscured,
    synthesized: data.synthesized,
    pressure: data.pressure,
    pressureMin: data.pressureMin,
    pressureMax: data.pressureMax,
    distance: data.distance,
    distanceMax: data.distanceMax,
    size: data.size,
    radiusMajor: data.radiusMajor,
    radiusMinor: data.radiusMinor,
    radiusMin: data.radiusMin,
    radiusMax: data.radiusMax,
    orientation: data.orientation,
    tilt: data.tilt,
    platformData: data.platformData,
    scrollDeltaX: data.scrollDeltaX,
    scrollDeltaY: data.scrollDeltaY,
    panX: data.panX,
    panY: data.panY,
    panDeltaX: data.panDeltaX,
    panDeltaY: data.panDeltaY,
    scale: data.scale,
    rotation: data.rotation,
  );
}
