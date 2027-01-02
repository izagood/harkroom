/// 에이전트가 도는 기기 — 스레드의 기기(`/exec/agents/{id}/device`)와 기다리는 줄의 기기(`/device-lines/{글}`).
///
/// 기기 이름은 그 에이전트의 주인에게만 온다. 글의 `meta` 에는 이름이 없다.
library;

String _s(Object? v) => v is String ? v : '';

/// 고를 수 있는(또는 없는) 기기 하나.
class AgentDevice {
  const AgentDevice({required this.id, required this.name, required this.live, this.usable = true, this.why, this.picked = false, this.order});

  final String id;
  final String name;
  final bool live;

  /// 이 에이전트가 이 기기에서 돌 수 있나. 칸이 없으면 돌 수 있다고 읽는다.
  final bool usable;

  /// 돌 수 없는 까닭의 코드.
  final String? why;

  /// 이 줄이 기다리는(옮겨 갈) 기기.
  final bool picked;
  final int? order;

  static List<AgentDevice> listFrom(Object? raw) => [
        if (raw is List)
          for (final d in raw)
            if (d is Map && _s(d['id']).isNotEmpty)
              AgentDevice(
                id: _s(d['id']),
                name: _s(d['name']),
                live: d['live'] == true,
                usable: d['usable'] != false,
                why: d['why'] is String ? d['why'] as String : null,
                picked: d['picked'] == true,
                order: d['order'] is int ? d['order'] as int : null,
              ),
      ];
}

/// 정해 둔 기기 하나.
class DevicePref {
  const DevicePref({required this.deviceId, required this.only});
  final String deviceId;

  /// 「여기서만」 — 꺼져 있으면 다른 기기로 가지 않고 기다린다.
  final bool only;

  static DevicePref? read(Object? raw) =>
      raw is Map && _s(raw['deviceId']).isNotEmpty ? DevicePref(deviceId: _s(raw['deviceId']), only: raw['only'] == true) : null;
}

/// 한 스레드에서 에이전트가 도는 기기.
class DeviceChoice {
  const DeviceChoice({required this.devices, this.agent, this.thread});
  final List<AgentDevice> devices;
  final DevicePref? agent;
  final DevicePref? thread;

  static DeviceChoice fromJson(Map<String, Object?> j) => DeviceChoice(
        devices: AgentDevice.listFrom(j['devices']),
        agent: DevicePref.read(j['agentDevice']),
        thread: DevicePref.read(j['threadDevice']),
      );
}

/// 기다리는 줄·옮기는 예약의 기기.
class DeviceLine {
  const DeviceLine({required this.devices, required this.canMove});
  final List<AgentDevice> devices;
  final bool canMove;

  /// 고른 차례대로.
  List<AgentDevice> get picked =>
      [for (final d in devices) if (d.picked) d]..sort((a, b) => (a.order ?? 99).compareTo(b.order ?? 99));

  static DeviceLine fromJson(Map<String, Object?> j) =>
      DeviceLine(devices: AgentDevice.listFrom(j['devices']), canMove: j['canMove'] == true);
}
