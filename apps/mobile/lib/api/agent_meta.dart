/// 에이전트가 남기는 **결과 발화가 아닌 말**들 — 진행·대기·보고·실패.
///
/// ## 왜 이것들을 그려야 하나
///
/// 안 그리면 **오래 도는 스레드가 조용해 보인다.** 에이전트는 `progress` 로 자기가 무엇을
/// 하는 중인지 남기고 `wake` 로 언제 다시 볼지 예약하는데, 그것을 화면이 버리면 사람은
/// "부른 게 먹혔나" 를 알 방법이 없다 — 모바일에서 특히 그렇다(터미널이 없다).
///
/// ## 모르는 모양은 평문으로 흘린다
///
/// 모든 파서가 형식을 못 갖추면 `null` 을 낸다. 데스크탑의 규약이고, 사본인 이쪽이
/// 어기면 모르는 `meta` 가 화면에서 사라진다.
library;

/// 완료 보고. `checks` 만 필수다 — 바꾼 파일이 없는 작업도 있지만
/// **무엇을 확인했는지 없는 보고는 보고가 아니다.** 비면 카드를 그리지 않고 본문만 낸다
/// (빈 상자는 "여기 뭔가 있다"는 거짓 신호다).
class ReportMeta {
  const ReportMeta({
    required this.checks,
    this.files = const [],
    this.remaining = const [],
    this.duration,
    this.next = const [],
  });

  final List<String> checks;
  final List<String> files;

  /// 이 보고가 **닫지 못한 것**. 있으면 그대로 보여 준다 — 숨기면 끝난 것처럼 보인다.
  final List<String> remaining;
  final Duration? duration;

  /// "다음으로 이걸 할까?" — 누르면 새 부탁이 된다.
  final List<ReportNext> next;

  static ReportMeta? read(Map<String, Object?> meta) {
    if (meta['kind'] != 'report') return null;
    final report = meta['report'];
    if (report is! Map) return null;
    final checks = _strings(report['checks']);
    if (checks.isEmpty) return null;
    final ms = report['durationMs'];
    return ReportMeta(
      checks: checks,
      files: _strings(report['files']),
      remaining: _strings(report['remaining']),
      duration: ms is num ? Duration(milliseconds: ms.toInt()) : null,
      next: _next(report['next']),
    );
  }
}

class ReportNext {
  const ReportNext({required this.id, required this.label});
  final String id;
  final String label;
}

/// 실패. **`retryable` 이 사람이 할 일을 가른다** — 다시 해 보면 되는 것과 손이 필요한 것.
class FailureMeta {
  const FailureMeta({this.what, this.reason, required this.retryable, this.stopped = false});

  final String? what;
  final String? reason;
  final bool retryable;

  /// 사람이 그 턴을 멈췄다(`code: canceled`) — 고장이 아니다.
  final bool stopped;

  static FailureMeta? read(Map<String, Object?> meta) {
    if (meta['kind'] != 'failure') return null;
    final failure = meta['failure'];
    if (failure is! Map) return null;
    return FailureMeta(
      what: failure['what'] as String?,
      reason: failure['reason'] as String?,
      // 모르면 **다시 해 볼 수 있다고 말하지 않는다** — 헛된 재시도를 권하는 쪽이
      // 손이 필요하다고 말하는 쪽보다 나쁘다.
      retryable: failure['retryable'] == true,
      stopped: failure['code'] == 'canceled',
    );
  }
}

/// 예약 줄의 상태. 위에 있는 것이 먼저다 — ✅가 가장 구체적인 사실이다.
enum WakeState {
  /// 깨어난 턴이 새 글 없이 끝났다(`checkedAt` 또는 줄 주인의 ✅).
  checked,

  /// 접혔거나 대체됐다(`canceledAt`).
  canceled,

  /// 깨어났다(`firedAt`).
  fired,

  /// 값이 없고 남은 1분 미만 ~ 지난 지 2분 안. 깨우기는 주기적으로 돌아 몇십 초 늦을 수 있다.
  soon,

  /// 값이 없고 1분 넘게 남았다.
  waiting,

  /// 값이 없고 지난 지 2분이 넘었다 — 서버가 시각을 적기 전에 닫힌 옛 줄이다.
  passed;

  /// 끝난 줄인가. 아니면 아직 기다리는 줄이다.
  bool get isPast => this != soon && this != waiting;
}

/// 대기 줄 — 에이전트가 걸어 둔 예약의 **시각**.
class WakeMeta {
  const WakeMeta({required this.wakeAt, this.reason, this.firedAt, this.canceledAt, this.checkedAt, this.loop, this.deviceWait, this.deviceMove = false, this.notLinkedReason});

  final DateTime wakeAt;
  final String? reason;
  final DateTime? firedAt;
  final DateTime? canceledAt;
  final DateTime? checkedAt;

  /// 목적 확인 줄의 회차 칸(`wake.loop`) — 서버가 목적을 다시 알리려고 세운 줄에만 있다. 모양이 틀리면 `null` 이고
  /// 그때는 보통 대기 줄로 그린다.
  final WakeLoop? loop;

  /// 꺼진 기기를 기다리는 줄(`wake.deviceWait`). 이 줄의 [wakeAt] 은 시작하는 날이 아니라 다음에 묻는 날이다.
  final DeviceWaitMark? deviceWait;

  /// 기기를 옮기는 예약(`wake.deviceMove`) — 시각이 아니라 지금 턴이 끝나면 울린다.
  final bool deviceMove;

  /// 맡은 일을 다음 턴에 잇지 못한 예약의 원래 사유(`wake.notLinked.reason`). [reason] 에는 옛 앱용 머리말이 붙어 있다.
  final String? notLinkedReason;

  /// [ownerChecked] 는 줄 주인이 이 줄에 ✅를 달았는가다. 남이 단 ✅는 확인이 아니다.
  WakeState stateAt(DateTime now, {bool ownerChecked = false}) {
    if (checkedAt != null || ownerChecked) return WakeState.checked;
    if (canceledAt != null) return WakeState.canceled;
    if (firedAt != null) return WakeState.fired;
    if (deviceWait?.ended != null) return WakeState.canceled;
    if (deviceWait != null || deviceMove) return WakeState.waiting;
    final left = wakeAt.difference(now);
    if (left >= const Duration(minutes: 1)) return WakeState.waiting;
    return left > const Duration(minutes: -2) ? WakeState.soon : WakeState.passed;
  }

  static WakeMeta? read(Map<String, Object?> meta) {
    if (meta['kind'] != 'wake') return null;
    final wake = meta['wake'];
    if (wake is! Map) return null;
    final at = DateTime.tryParse(wake['wakeAt'] as String? ?? '');
    if (at == null) return null;
    return WakeMeta(
      wakeAt: at.toUtc(),
      reason: wake['reason'] as String?,
      firedAt: _time(wake['firedAt']),
      canceledAt: _time(wake['canceledAt']),
      checkedAt: _time(wake['checkedAt']),
      loop: WakeLoop.read(wake['loop']),
      deviceWait: DeviceWaitMark.read(wake['deviceWait']),
      deviceMove: wake['deviceMove'] is Map,
      notLinkedReason: switch (wake['notLinked']) { {'reason': final String r} => r, _ => null },
    );
  }
}

/// 꺼진 기기를 기다리는 줄의 표지(`meta.wake.deviceWait`). 기기 이름은 없다.
class DeviceWaitMark {
  const DeviceWaitMark({this.callId, this.moved = false, this.ended});

  final String? callId;

  /// 주인이 다른 기기로 옮겨 시작했다.
  final bool moved;

  /// 시작하지 않고 닫힌 까닭의 코드.
  final String? ended;

  static DeviceWaitMark? read(Object? raw) => raw is! Map
      ? null
      : DeviceWaitMark(
          callId: raw['callId'] is String ? raw['callId'] as String : null,
          moved: raw['moved'] == true,
          ended: raw['ended'] is String ? raw['ended'] as String : null,
        );
}

/// 목적 루프 대기 줄의 회차 칸(`meta.wake.loop`). 원본은 shared `readWakeLoop` 이다.
class WakeLoop {
  const WakeLoop({required this.workId, required this.round, required this.max, required this.changed});

  final String workId;
  final int round;
  final int max;

  /// 지난 회차 뒤 바뀐 것이 있었는가.
  final bool changed;

  static const int _cap = 1000;
  static bool _count(Object? v) => v is int && v >= 1 && v <= _cap;

  /// 하나라도 모양이 틀리면 `null`.
  static WakeLoop? read(Object? raw) {
    if (raw is! Map) return null;
    final workId = raw['workId'];
    final round = raw['round'];
    final max = raw['max'];
    final changed = raw['changed'];
    if (workId is! String || workId.isEmpty || !_count(round) || !_count(max) || changed is! bool) return null;
    if ((round as int) > (max as int)) return null;
    return WakeLoop(workId: workId, round: round, max: max, changed: changed);
  }
}

/// 맡긴 일이 30분 막히면 서버가 세우는 카드의 표지(`meta.stuckCard`). 서버만 싣는다. 원본은 shared `readStuckCard` 다.
class StuckCard {
  const StuckCard({
    required this.stage,
    required this.minutes,
    this.why,
    this.again = false,
    this.quota = false,
    this.quotaUntil,
    this.repo,
    this.number,
    this.threadId,
    this.hidden = false,
    this.ended,
  });

  static const Set<String> _stages = {'checks', 'conflict', 'queue', 'review', 'merge', 'agent'};
  static final RegExp _uuid = RegExp(r'^[0-9a-fA-F-]{36}$');

  /// 막힌 분·PR 번호 — 회차가 아니라 천을 쉽게 넘는다([WakeLoop._count] 의 상한을 쓰지 않는다).
  static bool _positive(Object? v) => v is int && v >= 1;

  /// 막힌 곳 — [_stages] 가운데 하나.
  final String stage;

  /// 담당이 멈춘 까닭(`silent`·`failed`·`quota`) — [stage] 가 `agent` 일 때만 뜻이 있다.
  final String? why;

  /// 카드를 세울 때까지 막힌 분.
  final int minutes;

  /// 같은 막힘으로 다시 묻는 카드다.
  final bool again;

  /// 카드의 에이전트가 사용 한도에 걸려 있다. [quotaUntil] 은 풀리는 때.
  final bool quota;
  final DateTime? quotaUntil;

  /// 막힌 PR. 둘 다 있거나 둘 다 없다.
  final String? repo;
  final int? number;

  /// 작업 스레드의 머리 글.
  final String? threadId;

  /// 작업 채널을 못 보는 사람이 있을 수 있어 PR·작업 스레드를 뺐다.
  final bool hidden;

  /// 답하기 전에 서버가 닫았다 — `resolved` 막힌 곳이 풀림 · `over` 일이나 PR 이 끝남.
  final String? ended;

  /// 모양이 틀리면 `null` — 그때 화면은 서버 글자 그대로 그린다.
  static StuckCard? read(Map<String, Object?> meta) {
    final s = meta['stuckCard'];
    if (s is! Map) return null;
    final stage = s['stage'];
    final minutes = s['minutes'];
    if (stage is! String || !_stages.contains(stage) || !_positive(minutes)) return null;
    final why = s['why'];
    final until = s['quotaUntil'];
    final pr = s['pr'];
    final hasPr = pr is Map && pr['repo'] is String && _positive(pr['number']);
    final thread = s['threadId'];
    final ended = s['ended'];
    return StuckCard(
      stage: stage,
      minutes: minutes as int,
      why: why == 'silent' || why == 'failed' || why == 'quota' ? why as String : null,
      again: s['again'] == true,
      quota: s['quota'] == true,
      quotaUntil: until is String ? DateTime.tryParse(until) : null,
      repo: hasPr ? pr['repo'] as String : null,
      number: hasPr ? pr['number'] as int : null,
      threadId: thread is String && _uuid.hasMatch(thread) ? thread : null,
      hidden: s['hidden'] == true,
      ended: ended == 'resolved' || ended == 'over' ? ended as String : null,
    );
  }
}

/// 목적 확인 멈춤 카드의 표지(`meta.loopStall`). 서버만 싣는다. 원본은 shared `readLoopStall` 이다.
class LoopStall {
  const LoopStall({required this.workId, required this.round, required this.idle, this.cap = false});

  final String workId;
  final int round;
  final int idle;

  /// 회차 상한(FX2c) 카드 — 진전이 있었어도 사람의 새 글 없이 상한까지 불러 멈춘 것이다(shared `LoopStall.cap`).
  final bool cap;

  /// 목적 루프의 회차 상한 — 서버 `objective_loop.rs` 의 `ROUND_MAX`(shared `LOOP_ROUND_MAX`). 표지에 상한이 없어 이 값을 쓴다.
  static const int roundMax = 20;

  static LoopStall? read(Map<String, Object?> meta) {
    final s = meta['loopStall'];
    if (s is! Map) return null;
    final workId = s['workId'];
    final round = s['round'];
    final idle = s['idle'];
    if (workId is! String || !WakeLoop._count(round) || !WakeLoop._count(idle)) return null;
    return LoopStall(workId: workId, round: round as int, idle: idle as int, cap: s['cap'] == true);
  }
}

DateTime? _time(Object? v) => v is String ? DateTime.tryParse(v)?.toUtc() : null;

List<String> _strings(Object? v) =>
    v is List ? v.whereType<String>().where((e) => e.trim().isNotEmpty).toList(growable: false) : const [];

List<ReportNext> _next(Object? v) {
  if (v is! List) return const [];
  final out = <ReportNext>[];
  for (final raw in v) {
    if (raw is! Map) continue;
    final id = raw['id'];
    final label = raw['label'];
    if (id is String && label is String && id.isNotEmpty && label.isNotEmpty) {
      out.add(ReportNext(id: id, label: label));
    }
  }
  return out;
}
